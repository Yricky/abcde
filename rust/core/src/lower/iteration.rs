//! Contract verified iterator regions into native source constructs.
use super::{ACC, End, LoweredBlock};
use crate::{
    abc::Code,
    cfg::Graph,
    ir::{Expr, Statement, Stmt},
    iteration::{Exit, Iterations},
};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

impl Iterations {
    /// Each entry block may include a prefix which computes the iterable.
    /// All other protocol blocks are isolated. Preserve original block PCs
    /// separately so the fallback switch still dispatches to bytecode offsets.
    pub(super) fn contract(
        &self,
        code: &Code,
        graph: &Graph,
        blocks: &mut Vec<LoweredBlock>,
        owner: u32,
        origins: &mut Vec<crate::exception::ExceptionOrigin>,
        mut scoped: BTreeMap<u32, Vec<Statement>>,
    ) -> Result<Vec<u32>> {
        let mut removed = vec![false; blocks.len()];
        let find = |position: usize| {
            graph
                .blocks
                .partition_point(|b| b.instructions.end <= position)
        };
        for p in &self.patterns {
            let start = find(p.head);
            let end = find(p.end);
            ensure!(
                start < end && end < blocks.len() && graph.blocks[end].instructions.start == p.end,
                "array pattern CFG boundary mismatch"
            );
            let targets = p
                .targets
                .iter()
                .enumerate()
                .map(|(n, r)| {
                    if let Some(r) = r {
                        super::reg(code, *r)
                    } else {
                        Ok(Expr::name(format!("__abc_unpack_{}_{}", p.offsets[0], n)))
                    }
                })
                .collect::<Result<Vec<_>>>()?;
            blocks[start].statements.push(Statement {
                owner_method: Some(owner),
                offsets: p.offsets.clone(),
                kind: Stmt::Destructure {
                    targets,
                    iterable: Expr::name(ACC),
                },
            });
            blocks[start].end = End::Goto(end);
            removed[start + 1..end].fill(true);
        }
        for info in &self.loops {
            let start = find(info.head);
            let first = find(info.body);
            let end = find(info.back);
            let exit = find(info.exit);
            ensure!(
                start < first
                    && first < end
                    && end < blocks.len()
                    && (exit < start || end < exit)
                    && exit < blocks.len()
                    && graph.blocks[first].instructions.start == info.body
                    && graph.blocks[end].instructions.start == info.back
                    && graph.blocks[exit].instructions.start == info.exit,
                "iterator CFG boundary mismatch"
            );
            let binding = format!("__abc_item_{}", info.offsets[0]);
            // A fresh let for each iteration. Closures created in this body
            // share storage, including a deferred-initialization flag.
            let mut body = scoped.remove(&info.offsets[0]).unwrap_or_default();
            body.push(Statement::at(
                info.value_pc,
                Stmt::Assign {
                    target: Expr::name(ACC),
                    value: Expr::name(&binding),
                },
            ));
            if let Some((item, pc)) = info.item_store {
                body.push(Statement::at(
                    pc,
                    Stmt::Assign {
                        target: Expr::name(format!("__abc_v{item}")),
                        value: Expr::name(&binding),
                    },
                ));
            }
            let test = find(info.test);
            // Pure, local initializer copies execute once, including on the
            // empty path. No surrounding handler can observe the acquisition.
            for i in start + 1..test {
                if !blocks[i].statements.is_empty() {
                    ensure!(
                        graph.blocks[i]
                            .instructions
                            .clone()
                            .any(|p| info.setup.contains(&p)),
                        "unexpected iterator setup operation"
                    );
                    let copies = std::mem::take(&mut blocks[i].statements);
                    blocks[start].statements.extend(copies);
                }
            }
            let broke =
                (info.exit != info.break_exit).then(|| format!("__abc_break_{}", info.offsets[0]));
            if let Some(name) = &broke {
                blocks[start]
                    .statements
                    .push(Statement::synthetic(Stmt::Let {
                        name: name.clone(),
                        value: Some(Expr::Bool(false)),
                    }));
            }
            let updates = info.latches.iter().map(|&p| find(p)).collect::<Vec<_>>();
            let back_target = match blocks[end].end {
                End::Goto(to) if updates.contains(&to) => to,
                _ => test,
            };
            // An inline completion may sit between two user arms. Keep
            // the first block (which may have a user prefix) and remap
            // all ordinary edges around the proven private instructions.
            let mut arms = BTreeMap::new();
            let mut skip = BTreeSet::new();
            for c in &info.completions {
                let head = find(c.start);
                let after = find(c.end);
                ensure!(
                    head < after && graph.blocks[after].instructions.start == c.end,
                    "inline close CFG boundary mismatch"
                );
                arms.insert(head, c);
                skip.extend(head + 1..after);
            }
            let kept: Vec<_> = (first..end)
                .filter(|i| !removed[*i] && !skip.contains(i))
                .collect();
            let latch = find(info.end - 1);
            let detached = latch > end && matches!(blocks[latch].end, End::Goto(to) if to == test);
            // When the last handler starts on the original backedge, its
            // exception origin must retain that PC. Keep a separate jump
            // to the selected copy block instead of conflating it with the
            // first update in bytecode order.
            let stop = graph.blocks[end].offset;
            let keep_back =
                !updates.is_empty() && info.protected.regions.iter().any(|r| r.handler == stop);
            let update_base = kept.len() + usize::from(keep_back);
            let done = update_base + updates.len();
            let compact = |target: usize| -> Result<usize> {
                if target == end && keep_back {
                    return Ok(kept.len());
                }
                let target = if target == end { back_target } else { target };
                if target == test || (detached && target == latch) {
                    return Ok(done);
                }
                if let Some(i) = updates.iter().position(|&block| block == target) {
                    return Ok(update_base + i);
                }
                kept.binary_search(&target)
                    .ok()
                    .context("external iterator body successor")
            };
            let mut region = Vec::new();
            for &i in &kept {
                let block = &mut blocks[i];
                let end = if let Some(c) = arms.get(&i) {
                    match c.exit {
                        Exit::Return(value) => {
                            End::Return(value.map(|r| super::reg(code, r)).transpose()?)
                        }
                        Exit::Break => {
                            for copy in &c.copies {
                                block.statements.push(Statement::at(
                                    copy.pc,
                                    Stmt::Assign {
                                        target: super::reg(code, copy.dest)?,
                                        value: super::reg(code, copy.source)?,
                                    },
                                ));
                            }
                            if let Some(name) = &broke {
                                block.statements.push(Statement::synthetic(Stmt::Assign {
                                    target: Expr::name(name),
                                    value: Expr::Bool(true),
                                }));
                            }
                            block
                                .statements
                                .push(Statement::at(block.offset, Stmt::Break));
                            End::Done
                        }
                    }
                } else {
                    match &block.end {
                        End::Goto(to) if compact(*to)? == done => End::Done,
                        End::Goto(to) => End::Goto(compact(*to)?),
                        End::Branch(c, a, b) => End::Branch(c.clone(), compact(*a)?, compact(*b)?),
                        End::Throw(value) => End::Throw(value.clone()),
                        _ => anyhow::bail!("abrupt iterator body exit"),
                    }
                };
                region.push(LoweredBlock {
                    statements: std::mem::take(&mut block.statements),
                    end,
                    offset: block.offset,
                });
            }
            if keep_back {
                region.push(LoweredBlock {
                    statements: vec![],
                    end: End::Goto(compact(back_target)?),
                    offset: stop,
                });
            }
            for &id in &updates {
                let block = &mut blocks[id];
                ensure!(
                    matches!(block.end, End::Goto(to) if to == test),
                    "invalid iterator update block"
                );
                region.push(LoweredBlock {
                    statements: std::mem::take(&mut block.statements),
                    end: End::Done,
                    offset: block.offset,
                });
            }
            if info.protected.regions.is_empty() {
                body.extend(
                    super::region::structure(&region).context("unstructured iterator body")?,
                );
            } else {
                // Project only user handlers. Propagation out of this
                // subgraph is closed by the enclosing native for-of.
                let exit_id = region.len();
                for b in &mut region {
                    if matches!(b.end, End::Done) {
                        b.end = End::Goto(exit_id);
                    }
                }
                region.push(LoweredBlock {
                    statements: vec![],
                    end: End::Done,
                    offset: stop,
                });
                // Latch blocks come from before step.value, but run after
                // their own body path. They contain only local copies and
                // jumps. Give them ordered projection keys outside all
                // protected intervals, retaining the actual statement PCs.
                let mut pcs = kept
                    .iter()
                    .map(|&id| graph.blocks[id].offset)
                    .collect::<Vec<_>>();
                for n in 0..=updates.len() + usize::from(keep_back) {
                    pcs.push(
                        stop.checked_add(u32::try_from(n)?)
                            .context("iterator projection overflow")?,
                    );
                }
                let sites = &graph.throw_sites;
                let first_site = sites.partition_point(|site| site.origin_pc < pcs[0]);
                let after = sites.partition_point(|site| site.origin_pc < stop);
                let (statements, evidence) = super::exception::structure(
                    &region,
                    &pcs,
                    &sites[first_site..after],
                    &info.protected,
                    owner,
                    &[], // completion ranges cannot overlap a verified loop
                )?;
                body.extend(statements);
                origins.extend(evidence);
            }
            let mut statement = Statement::synthetic(Stmt::ForOf {
                binding,
                iterable: Expr::name(ACC),
                body,
            });
            statement.offsets.clone_from(&info.offsets);
            blocks[start].statements.push(statement);
            // Natural completion observes done=true. Break edges have
            // already proved the old ACC dead at this continuation.
            blocks[start].statements.push(Statement::at(
                info.condition_pc,
                Stmt::Assign {
                    target: Expr::name(ACC),
                    value: Expr::Bool(true),
                },
            ));
            blocks[start].end = if let Some(name) = broke {
                let target = find(info.break_exit);
                ensure!(
                    target < blocks.len()
                        && graph.blocks[target].instructions.start == info.break_exit,
                    "iterator break CFG boundary mismatch"
                );
                End::Branch(Expr::name(name), target, exit)
            } else {
                End::Goto(exit)
            };
            removed[start + 1..find(info.end)].fill(true);
        }
        ensure!(scoped.is_empty(), "unowned iteration declarations");
        compact(graph, blocks, &removed)
    }
}

pub(super) fn compact(
    graph: &Graph,
    blocks: &mut Vec<LoweredBlock>,
    removed: &[bool],
) -> Result<Vec<u32>> {
    let mut ids = vec![None; blocks.len()];
    let mut pcs = Vec::new();
    for (n, block) in graph.blocks.iter().enumerate() {
        if !removed[n] {
            ids[n] = Some(pcs.len());
            pcs.push(block.offset);
        }
    }
    let target = |old: usize| ids[old].context("iterator region has external entry");
    let mut index = 0;
    blocks.retain(|_| {
        index += 1;
        !removed[index - 1]
    });
    for block in blocks {
        match &mut block.end {
            End::Goto(next) => *next = target(*next)?,
            End::Branch(_, a, b) => {
                *a = target(*a)?;
                *b = target(*b)?;
            }
            _ => {}
        }
    }
    Ok(pcs)
}
