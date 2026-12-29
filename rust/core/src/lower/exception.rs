//! Contract protected regions using serialized first-match dispatch.
//! Handler code sizes are not trusted as continuation or ownership proofs.
use super::{ACC, End, Expr, LoweredBlock, Statement, Stmt, region, uses_acc};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeSet;

/// The instruction CFG intentionally splits after every potential throw.
/// For source structuring, adjacent fallthrough blocks with no additional
/// entry and identical protection can form one straight-line block. Keep
/// each statement and throw site at its real PC for the dispatch proof.
fn coalesce(
    original: &[LoweredBlock],
    pcs: &[u32],
    layout: &crate::exception::ExceptionLayout,
) -> Result<(Vec<LoweredBlock>, Vec<u32>)> {
    let n = original.len();
    ensure!(
        n != 0 && n == pcs.len() && n <= 4096 && pcs.windows(2).all(|p| p[0] < p[1]),
        "unsupported_exception_region: invalid coalescing input"
    );
    let mut leaders = vec![false; n];
    leaders[0] = true;
    for r in &layout.regions {
        for pc in [r.start, r.end, r.handler] {
            let to = pcs.partition_point(|&x| x < pc);
            if to < n {
                leaders[to] = true;
            }
        }
    }
    for (k, block) in original.iter().enumerate() {
        let mut mark = |to: usize| -> Result<()> {
            *leaders
                .get_mut(to)
                .context("unsupported_exception_region: invalid coalescing successor")? = true;
            Ok(())
        };
        match block.end {
            End::Goto(to) if to == k + 1 && to < n => continue,
            End::Goto(to) => mark(to)?,
            End::Branch(_, a, b) => {
                mark(a)?;
                mark(b)?;
            }
            _ => {}
        }
        if k + 1 < n {
            leaders[k + 1] = true;
        }
    }
    let mut keys = Vec::new();
    let mut ids = Vec::with_capacity(n);
    let mut blocks: Vec<LoweredBlock> = Vec::new();
    for (i, b) in original.iter().enumerate() {
        if leaders[i] {
            keys.push(pcs[i]);
            blocks.push(b.clone());
        } else {
            let last = blocks.last_mut().unwrap();
            last.statements.extend_from_slice(&b.statements);
            last.end = b.end.clone();
            last.offset = b.offset;
        }
        ids.push(blocks.len() - 1);
    }
    for b in &mut blocks {
        match &mut b.end {
            End::Goto(to) => *to = ids[*to],
            End::Branch(_, a, b) => {
                *a = ids[*a];
                *b = ids[*b];
            }
            _ => {}
        }
    }
    Ok((blocks, keys))
}

// Contract only regions whose normal and exceptional entries, dispatch and
// continuation can all be proved. No exception state-machine fallback exists.
/// The lowered blocks already own their normal edges. Use only original
/// PCs and throw sites for the projected dispatch, never stale CFG successors.
pub(super) fn structure(
    original: &[LoweredBlock],
    pcs: &[u32],
    throw_sites: &[crate::cfg::ThrowSite],
    layout: &crate::exception::ExceptionLayout,
    owner: u32,
    cleanups: &[std::ops::Range<u32>],
) -> Result<(Vec<Statement>, Vec<crate::exception::ExceptionOrigin>)> {
    // Prefer one common continuation. If a catch explicitly skips
    // the successful suffix of an iteration it can have its own exit.
    contract(original, pcs, throw_sites, layout, owner, cleanups, false).or_else(|err| {
        contract(original, pcs, throw_sites, layout, owner, cleanups, true).map_err(|_| err)
    })
}

fn contract(
    original: &[LoweredBlock],
    pcs: &[u32],
    throw_sites: &[crate::cfg::ThrowSite],
    layout: &crate::exception::ExceptionLayout,
    owner: u32,
    cleanups: &[std::ops::Range<u32>],
    split: bool,
) -> Result<(Vec<Statement>, Vec<crate::exception::ExceptionOrigin>)> {
    use crate::exception::{Dispatch, ExceptionOrigin};
    use std::collections::BTreeMap;
    let compact;
    let (original, pcs) = if original.len() > 512 {
        compact = coalesce(original, pcs, layout)?;
        (compact.0.as_slice(), compact.1.as_slice())
    } else {
        (original, pcs)
    };
    let n = original.len();
    ensure!(
        n <= 512,
        "unsupported_exception_region: analysis block budget"
    );
    fn successors(b: &LoweredBlock) -> Vec<usize> {
        match b.end {
            End::Goto(a) => vec![a],
            End::Branch(_, a, c) => vec![a, c],
            _ => vec![],
        }
    }
    let cyclic = original
        .iter()
        .enumerate()
        .any(|(i, b)| successors(b).iter().any(|&s| s <= i));
    ensure!(
        pcs.len() == n && pcs.windows(2).all(|p| p[0] < p[1]),
        "unsupported_exception_region: inconsistent block projection"
    );
    let index: BTreeMap<_, _> = pcs.iter().enumerate().map(|(i, &pc)| (pc, i)).collect();
    for r in &layout.regions {
        ensure!(
            index.contains_key(&r.start) && index.contains_key(&r.handler),
            "unsupported_exception_region: contracted external entry"
        );
        let handler = index[&r.handler];
        // An empty catch may share a continuation with normal execution.
        // Keep the exceptional ACC assignment inside catch. The shared
        // continuation must discard the incoming value on both paths.
        let shared = discards_accumulator(original, handler);
        ensure!(
            handler != 0 && (shared || original.iter().all(|b| !successors(b).contains(&handler))),
            "unsupported_exception_region: handler has ordinary entry"
        );
    }
    let mut blocks = original.to_vec();
    let mut removed = BTreeSet::new();
    let mut pending = vec![Vec::new(); n];
    for site in throw_sites {
        let block = pcs
            .partition_point(|&pc| pc <= site.origin_pc)
            .checked_sub(1)
            .context("unsupported_exception_region: unowned throw site")?;
        pending[block].push(crate::cfg::ThrowSite {
            origin_pc: site.origin_pc,
            target: layout.dispatch(site.origin_pc),
        });
    }
    fn reachable(
        blocks: &[LoweredBlock],
        entry: usize,
        stop: usize,
        alternate: Option<usize>,
        removed: &BTreeSet<usize>,
    ) -> Result<BTreeSet<usize>> {
        let mut todo = vec![entry];
        let mut seen = BTreeSet::new();
        while let Some(i) = todo.pop() {
            if i == stop || Some(i) == alternate {
                continue;
            }
            ensure!(
                !removed.contains(&i),
                "unsupported_exception_region: edge enters contracted region"
            );
            if seen.insert(i) {
                todo.extend(successors(&blocks[i]));
            }
        }
        Ok(seen)
    }
    fn emit_region(
        blocks: &[LoweredBlock],
        nodes: &BTreeSet<usize>,
        entry: usize,
        stop: usize,
        alternate: Option<(usize, &str)>,
    ) -> Result<Vec<Statement>> {
        if entry == stop && nodes.is_empty() {
            return Ok(vec![]);
        }
        ensure!(
            nodes.first().copied() == Some(entry),
            "unsupported_exception_region: nonforward region entry"
        );
        let map: BTreeMap<_, _> = nodes.iter().enumerate().map(|(i, &old)| (old, i)).collect();
        let mut compact = Vec::new();
        let target = |old: usize| -> Result<usize> {
            if old == stop {
                Ok(nodes.len() + usize::from(alternate.is_some()))
            } else if alternate.is_some_and(|(exit, _)| old == exit) {
                Ok(nodes.len())
            } else {
                map.get(&old)
                    .copied()
                    .context("unsupported_exception_region: region is not closed")
            }
        };
        for &old in nodes {
            let mut block = blocks[old].clone();
            block.end = match block.end {
                End::Goto(next) if next == stop => End::Done,
                End::Goto(next) => End::Goto(target(next)?),
                End::Branch(c, a, b) => End::Branch(c, target(a)?, target(b)?),
                end => end,
            };
            compact.push(block);
        }
        // An explicit private edge block keeps the branch choice
        // separate from ACC, even when the chosen path throws null.
        if let Some((exit, name)) = alternate {
            compact.push(LoweredBlock {
                offset: blocks[exit].offset,
                statements: vec![Statement::synthetic(Stmt::Assign {
                    target: Expr::name(name),
                    value: Expr::Bool(true),
                })],
                end: End::Done,
            });
        }
        region::structure(&compact).with_context(|| {
            if compact
                .iter()
                .enumerate()
                .any(|(i, b)| successors(b).iter().any(|&s| s <= i))
            {
                "unsupported_exception_region: cyclic/backward normal control flow"
            } else {
                "unsupported_exception_region: region cannot be structured"
            }
        })
    }
    // Sorting is solely a structural contraction order. Runtime dispatch above
    // remains the original first-match table order, including reversed nesting.
    let mut regions: Vec<_> = layout
        .regions
        .iter()
        .filter(|r| {
            pending.iter().flatten().any(|s| {
                r.start <= s.origin_pc
                    && s.origin_pc < r.end
                    && s.target == Dispatch::Handler(r.handler)
            })
        })
        .collect();
    // A handler may itself contain a disjoint try (often larger than
    // its caller). Process later starts before earlier ones, and use the
    // shortest range first for a shared start. This is inner-first for
    // every laminar table, including nested tries inside forward handlers.
    regions.sort_by_key(|r| (std::cmp::Reverse(r.start), r.end));
    ensure!(
        n.saturating_mul(n).saturating_mul(regions.len()) <= 4_000_000,
        "unsupported_exception_region: region analysis budget"
    );
    let mut live = BTreeSet::new();
    let mut todo = vec![0];
    while let Some(i) = todo.pop() {
        if live.insert(i) {
            todo.extend(successors(&blocks[i]));
            for site in &pending[i] {
                if let Dispatch::Handler(pc) = site.target {
                    todo.push(index[&pc]);
                }
            }
        }
    }
    // An early return may inline the entire finally in both try
    // and catch. Exclude a nested protected interval only inside a
    // previously verified, wholly unreachable pending-exception path.
    let dead_cleanups: Vec<_> = cleanups
        .iter()
        .filter_map(|range| {
            let start = *index.get(&range.start)?;
            let end = pcs.partition_point(|&pc| pc < range.end);
            (start < end && live.range(start..end).next().is_none()).then_some(range)
        })
        .collect();
    let mut origins = Vec::new();
    for r in regions {
        if !live.contains(&index[&r.start]) {
            ensure!(
                dead_cleanups.iter().any(|dead| dead.contains(&r.start)
                    && r.end <= dead.end
                    && dead.contains(&r.handler)),
                "unsupported_exception_region: unreachable protected region"
            );
            continue;
        }
        let entry = index[&r.start];
        let handler = index[&r.handler];
        ensure!(
            !removed.contains(&entry) && !removed.contains(&handler),
            "unsupported_exception_region: incompatible region nesting"
        );
        // Find exits from the protected normal path, without assuming that
        // handler.code_size identifies either the handler body or its exit.
        let mut inside = BTreeSet::new();
        let mut exits = BTreeSet::new();
        let mut todo = vec![entry];
        while let Some(i) = todo.pop() {
            ensure!(
                !removed.contains(&i),
                "unsupported_exception_region: overlapping region ownership"
            );
            if pcs[i] < r.start || pcs[i] >= r.end {
                // es2abc may end the interval immediately before a pure
                // backedge. It can remain in the body only when it jumps
                // directly back into the same protected range.
                let latch = matches!(blocks[i].end, End::Goto(to)
                    if to < i && (r.start..r.end).contains(&pcs[to]))
                    && blocks[i].statements.is_empty()
                    && pending[i].is_empty();
                if !latch {
                    exits.insert(i);
                    continue;
                }
            }
            if inside.insert(i) {
                todo.extend(successors(&blocks[i]));
            }
        }
        ensure!(
            !inside.contains(&handler),
            "unsupported_exception_region: normal flow enters catch"
        );
        // A pure success epilogue can live past the serialized protected end.
        // Join it with the catch path, but never move a potentially throwing
        // operation under a different handler (checked via pending below).
        // A path that reaches the protected entry again has started a new
        // iteration. Its later nodes cannot justify this iteration's join.
        let boundary = if cyclic { entry } else { n };
        let handler_reach = reachable(&blocks, handler, boundary, None, &removed)?;
        let mut common = handler_reach;
        let mut normal_common: Option<BTreeSet<usize>> = None;
        for &exit in &exits {
            let exit_reach = reachable(&blocks, exit, boundary, None, &removed)?;
            common = common.intersection(&exit_reach).copied().collect();
            normal_common = Some(normal_common.map_or_else(
                || exit_reach.clone(),
                |previous| previous.intersection(&exit_reach).copied().collect(),
            ));
        }
        // A continuation inside a loop may reach a lower PC on the next
        // iteration. Pick the first common block before reentering the try,
        // never a smaller PC reached only after the next iteration starts.
        let join = |candidates: &BTreeSet<usize>| {
            if !cyclic {
                return candidates.first().copied();
            }
            let mut queue = std::collections::VecDeque::from_iter(exits.iter().copied());
            let mut visited = BTreeSet::new();
            while let Some(pc) = queue.pop_front() {
                if inside.contains(&pc) || !visited.insert(pc) {
                    continue;
                }
                if candidates.contains(&pc) {
                    return Some(pc);
                }
                queue.extend(successors(&blocks[pc]));
            }
            None
        };
        let mut alternate = None;
        let stop = if exits.is_empty() {
            // The try returns or throws on every path. Its handler can
            // nevertheless rejoin a sibling arm or a loop test. Follow
            // all live paths that bypass this try, including exceptional
            // edges from earlier code. The first intersection must have
            // one unambiguous entry, otherwise keep the rejection.
            let mut outside = BTreeSet::new();
            let mut todo = vec![0];
            // If the catch itself throws, an enclosing handler can join
            // the success path of the catch (for example, a shared finally
            // epilogue). That path also bypasses the normal catch entry.
            // Include only live, still pending exceptional transfers.
            for &node in &common {
                for site in &pending[node] {
                    if let Dispatch::Handler(pc) = site.target
                        && pc != r.handler
                    {
                        todo.push(index[&pc]);
                    }
                }
            }
            while let Some(i) = todo.pop() {
                if inside.contains(&i) || !outside.insert(i) {
                    continue;
                }
                ensure!(
                    !removed.contains(&i),
                    "unsupported_exception_region: bypass enters contracted region"
                );
                todo.extend(successors(&blocks[i]));
                for site in &pending[i] {
                    if let Dispatch::Handler(pc) = site.target {
                        todo.push(index[&pc]);
                    }
                }
            }
            let mut todo = vec![handler];
            let mut seen = BTreeSet::new();
            let mut joins = BTreeSet::new();
            while let Some(i) = todo.pop() {
                if !seen.insert(i) {
                    continue;
                }
                if outside.contains(&i) {
                    joins.insert(i);
                } else if i != entry {
                    todo.extend(successors(&blocks[i]));
                }
            }
            if split && cyclic && joins.len() == 2 && !joins.contains(&handler) {
                alternate = joins.pop_first();
            }
            ensure!(
                joins.len() <= 1,
                "unsupported_exception_region: multiple handler continuations"
            );
            joins.first().copied().unwrap_or(n)
        } else if let Some(join) = join(&common) {
            join
        } else if let Some(join) = normal_common.as_ref().and_then(join) {
            // A catch may return/throw instead of reaching the normal join.
            // Keep the same ownership, closed-region and dispatch checks below.
            join
        } else {
            bail!("unsupported_exception_region: ambiguous continuation");
        };
        // O2 jumps across the handler on success. Protected branches
        // and the catch may instead go to a single enclosing loop
        // update/test or iterator exit. Require all other normal exits
        // to agree, and never pull the successful suffix under this try.
        let split_exit = || -> Option<(usize, usize)> {
            if !split || exits.is_empty() {
                return None;
            }
            let skip = *index.get(&r.end)?;
            if !exits.contains(&skip) {
                return None;
            }
            let End::Goto(success) = blocks[skip].end else {
                return None;
            };
            if !(entry < skip && skip < handler && handler < success && success < n)
                || !blocks[skip].statements.is_empty()
                || !pending[skip].is_empty()
            {
                return None;
            }
            let mut todo = vec![handler];
            let mut seen = BTreeSet::new();
            let mut outgoing = exits.clone();
            outgoing.remove(&skip);
            while let Some(i) = todo.pop() {
                if !(handler..success).contains(&i) {
                    outgoing.insert(i);
                    continue;
                }
                if removed.contains(&i) || matches!(blocks[i].end, End::Done) {
                    return None;
                }
                if seen.insert(i) {
                    todo.extend(successors(&blocks[i]));
                }
            }
            outgoing.remove(&success);
            let target = *outgoing.first()?;
            if outgoing.len() != 1
                || target >= n
                || (entry..success).contains(&target)
                || (!cyclic
                    && !matches!(blocks[target].end, End::Done)
                    && !layout
                        .regions
                        .iter()
                        .any(|outer| outer.start <= r.start && r.handler < outer.end))
            {
                return None;
            }
            Some((success, target))
        }();
        let stop = if let Some((success, target)) = split_exit {
            alternate = Some(target);
            success
        } else {
            stop
        };
        let body_nodes = reachable(&blocks, entry, stop, alternate, &removed)?;
        let catch_nodes = reachable(&blocks, handler, stop, alternate, &removed)?;
        ensure!(
            body_nodes.is_disjoint(&catch_nodes),
            "unsupported_exception_region: try and catch overlap before continuation"
        );
        ensure!(
            inside.is_subset(&body_nodes),
            "unsupported_exception_region: continuation inside protected body"
        );
        let owned: BTreeSet<_> = body_nodes.union(&catch_nodes).copied().collect();
        for (i, b) in blocks
            .iter()
            .enumerate()
            // The whole method was decoded and validated. A dead compiler
            // branch after a return is not an external entry into a live
            // handler or continuation.
            .filter(|(i, _)| live.contains(i) && !removed.contains(i))
        {
            for successor in successors(b) {
                ensure!(
                    !owned.contains(&successor) || owned.contains(&i) || successor == entry,
                    "unsupported_exception_region: multiple region entries"
                );
            }
        }
        let mut throws = Vec::new();
        for &i in &body_nodes {
            for site in &pending[i] {
                ensure!(
                    site.target == Dispatch::Handler(r.handler),
                    "unsupported_exception_region: source nesting changes dispatch at 0x{:x}",
                    site.origin_pc
                );
                throws.push(site.origin_pc);
            }
        }
        let mut statements = Vec::new();
        let name = format!("__abc_exit_{:x}", r.start);
        let end = if let Some(other) = alternate {
            ensure!(
                !removed.contains(&other)
                    && !removed.contains(&stop)
                    && !owned.contains(&other)
                    && !owned.contains(&stop),
                "unsupported_exception_region: invalid continuation"
            );
            statements.push(Statement::synthetic(Stmt::Let {
                name: name.clone(),
                value: Some(Expr::Bool(false)),
            }));
            End::Branch(Expr::name(&name), other, stop)
        } else if stop == n {
            End::Done
        } else {
            End::Goto(stop)
        };
        let alternate = alternate.map(|other| (other, name.as_str()));
        let body = emit_region(&blocks, &body_nodes, entry, stop, alternate)?;
        let mut catch_body = emit_region(&blocks, &catch_nodes, handler, stop, alternate)?;
        let binding = format!("__abc_exception_{:x}", r.handler);
        catch_body.insert(
            0,
            Statement::at(
                r.handler,
                Stmt::Assign {
                    target: Expr::name(ACC),
                    value: Expr::name(&binding),
                },
            ),
        );
        let remaining: Vec<_> = catch_nodes
            .iter()
            .flat_map(|&i| pending[i].clone())
            .collect();
        statements.push(Statement::at(
            r.start,
            Stmt::Try {
                body,
                catch: Some(crate::ir::CatchClause {
                    binding,
                    body: catch_body,
                }),
                finally: vec![],
            },
        ));
        blocks[entry] = LoweredBlock {
            statements,
            end,
            offset: r.start,
        };
        for &i in &owned {
            pending[i].clear();
            if i != entry {
                removed.insert(i);
            }
        }
        pending[entry] = remaining;
        let shape = if alternate.is_some() {
            "closed-regions-with-split-catch-exit"
        } else if cyclic {
            "closed-regions-with-verified-loops"
        } else {
            "closed-forward-regions"
        };
        origins.push(ExceptionOrigin { owner_method: owner, start:r.start, end:r.end, handler:r.handler,
            throw_offsets: throws, proof: format!("serialized-first-match; instruction-prestate; single-entry; {shape}; proved-continuation") });
    }
    let nodes = reachable(&blocks, 0, n, None, &removed)?;
    ensure!(
        nodes
            .iter()
            .all(|&i| pending[i].iter().all(|s| s.target == Dispatch::Propagate)),
        "unsupported_exception_region: unstructured exceptional edge"
    );
    let body = emit_region(&blocks, &nodes, 0, n, None)?;
    Ok((body, origins))
}

/// A compiler copy can precede the first overwrite. Only permit scalar
/// assignments that do not consume the incoming accumulator. A later throw
/// replaces ACC with the new exception on the exceptional edge.
fn discards_accumulator(blocks: &[LoweredBlock], mut at: usize) -> bool {
    while let Some(block) = blocks.get(at) {
        for statement in &block.statements {
            match &statement.kind {
                Stmt::Assign {
                    target: Expr::Name(name),
                    value,
                } if !uses_acc(value) => {
                    if name == ACC {
                        return true;
                    }
                }
                _ => return false,
            }
        }
        // A synthetic done block at the end of a projected loop body
        // continues at the next test, which overwrites ACC before any read.
        match block.end {
            End::Return(None) | End::Done => return true,
            End::Goto(to) if to > at => at = to,
            _ => return false,
        }
    }
    false
}
