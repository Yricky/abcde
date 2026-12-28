//! Verify the compiler's synchronous iterator protocol before contracting it.
//! Keep the real CFG and exception table for register, import and capture proofs.
use super::{ACC, End, LoweredBlock};
use crate::{
    abc::{Abc, Code, Method},
    cfg::{Graph, is_exit, is_jump, jump_target},
    exception::{Dispatch, ExceptionLayout},
    flow::{dead_before_read, reads_register, writes_register},
    ir::{Expr, Statement, Stmt},
    isa::{Instruction, OperandKind},
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Iterations {
    loops: Vec<Loop>,
    protocol: BTreeSet<u32>,
}

struct Loop {
    head: usize,
    body: usize,
    back: usize,
    exit: usize,
    test: usize,
    close: usize,
    item: i64,
    condition_pc: u32,
    value_pc: u32,
    store_pc: u32,
    offsets: Vec<u32>,
}

impl Iterations {
    pub(super) fn contains(&self, pc: u32) -> bool {
        self.protocol.contains(&pc)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.loops.is_empty()
    }

    pub(super) fn verify(
        abc: &Abc,
        method: &Method,
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
    ) -> Result<Self> {
        let mut result = Self::default();
        for (at, i) in ins
            .iter()
            .enumerate()
            .filter(|(_, i)| i.name == "getiterator")
        {
            let core = || format!("unsupported_instruction: getiterator at 0x{:x}", i.offset);
            ensure!(
                result.loops.len() < 128
                    && (result.loops.len() + 1).saturating_mul(ins.len()) <= 1_000_000,
                "{}: iterator analysis budget",
                core()
            );
            let info = verify_loop(abc, method, code, ins, layout, at).with_context(core)?;
            ensure!(
                result
                    .loops
                    .last()
                    .is_none_or(|previous| previous.exit <= at),
                "{}: overlapping loops",
                core()
            );
            result.protocol.extend(info.offsets.iter().copied());
            result.loops.push(info);
        }
        if !result.is_empty() {
            // The source expression is often protected by an independent
            // catch-all that rethrows its input. An enclosing catch could
            // observe a different PC or register, so require disjoint regions.
            for r in &layout.regions {
                let outer = layout
                    .regions
                    .iter()
                    .any(|p| !std::ptr::eq(p, r) && r.start < p.end && p.start < r.end);
                ensure!(
                    !outer,
                    "unsupported_exception_region: overlapping iterator region"
                );
                if result
                    .loops
                    .iter()
                    .any(|l| r.start == ins[l.body].offset || r.start == ins[l.close].offset)
                {
                    continue;
                }
                let isolated = code.tries.iter().any(|t| {
                    t.start == r.start
                        && t.length == r.end - r.start
                        && t.catches.first().is_some_and(|c| c.handler_pc == r.handler)
                        && crate::exception::isolated_rethrow(code, ins, t)
                            .is_some_and(|pc| layout.dispatch(pc) == Dispatch::Propagate)
                });
                let clear = result
                    .loops
                    .iter()
                    .all(|l| r.end <= ins[l.head].offset || r.start >= ins[l.exit].offset);
                ensure!(
                    isolated && clear,
                    "unsupported_exception_region: iterator mixed with other protected regions"
                );
            }
        }
        Ok(result)
    }

    /// Each entry block may include a prefix which computes the iterable.
    /// All other protocol blocks are isolated. Preserve original block PCs
    /// separately so the fallback switch still dispatches to bytecode offsets.
    pub(super) fn contract(
        &self,
        graph: &Graph,
        blocks: &mut Vec<LoweredBlock>,
    ) -> Result<Vec<u32>> {
        let mut removed = vec![false; blocks.len()];
        for info in &self.loops {
            let find = |position: usize| {
                graph
                    .blocks
                    .partition_point(|b| b.instructions.end <= position)
            };
            let start = find(info.head);
            let first = find(info.body);
            let end = find(info.back);
            let exit = find(info.exit);
            ensure!(
                start < first
                    && first < end
                    && end < exit
                    && exit < blocks.len()
                    && graph.blocks[first].instructions.start == info.body
                    && graph.blocks[end].instructions.start == info.back
                    && graph.blocks[exit].instructions.start == info.exit,
                "iterator CFG boundary mismatch"
            );
            let binding = format!("__abc_item_{}", info.offsets[0]);
            let mut body = vec![
                Statement::at(
                    info.value_pc,
                    Stmt::Assign {
                        target: Expr::name(ACC),
                        value: Expr::name(&binding),
                    },
                ),
                Statement::at(
                    info.store_pc,
                    Stmt::Assign {
                        target: Expr::name(format!("__abc_v{}", info.item)),
                        value: Expr::name(&binding),
                    },
                ),
            ];
            let test = find(info.test);
            let compact = |target: usize| -> Result<usize> {
                if target == end || target == test {
                    return Ok(end - first);
                }
                ensure!(
                    (first..end).contains(&target),
                    "external iterator body successor"
                );
                Ok(target - first)
            };
            let mut region = Vec::new();
            for block in &mut blocks[first..end] {
                let end = match &block.end {
                    End::Goto(to) if *to == end || *to == test => End::Done,
                    End::Goto(to) => End::Goto(compact(*to)?),
                    End::Branch(c, a, b) => End::Branch(c.clone(), compact(*a)?, compact(*b)?),
                    _ => anyhow::bail!("abrupt iterator body exit"),
                };
                region.push(LoweredBlock {
                    statements: std::mem::take(&mut block.statements),
                    end,
                    offset: block.offset,
                });
            }
            body.extend(super::region::structure(&region).context("unstructured iterator body")?);
            let mut statement = Statement::synthetic(Stmt::ForOf {
                binding,
                iterable: Expr::name(ACC),
                body,
            });
            statement.offsets.clone_from(&info.offsets);
            blocks[start].statements.push(statement);
            // The only normal exit is jnez after ToBoolean(step.done).
            blocks[start].statements.push(Statement::at(
                info.condition_pc,
                Stmt::Assign {
                    target: Expr::name(ACC),
                    value: Expr::Bool(true),
                },
            ));
            blocks[start].end = End::Goto(exit);
            removed[start + 1..exit].fill(true);
        }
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
}

fn verify_loop(
    abc: &Abc,
    method: &Method,
    code: &Code,
    ins: &[Instruction],
    layout: &ExceptionLayout,
    at: usize,
) -> Result<Loop> {
    const HEAD: [&str; 16] = [
        "getiterator",
        "sta",
        "ldobjbyname",
        "sta",
        "ldfalse",
        "sta",
        "lda",
        "callthis0",
        "sta",
        "throw.ifnotobject",
        "ldobjbyname",
        "callruntime.istrue",
        "jnez",
        "lda",
        "ldobjbyname",
        "sta",
    ];
    const CLOSE: [&str; 18] = [
        "jmp",
        "sta",
        "lda",
        "callruntime.istrue",
        "jnez",
        "lda",
        "ldobjbyname",
        "sta",
        "ldundefined",
        "eq",
        "jnez",
        "lda",
        "callthis0",
        "jmp",
        "lda",
        "throw",
        "lda",
        "throw",
    ];
    // O0 reloads the two object references and keeps the completion record
    // (including dead checks after rethrow). Project only after validating
    // every additional operation and its exact destination.
    let debug = ins.get(at + 2).is_some_and(|i| i.name == "lda");
    let head_indices = if debug {
        [0, 1, 3, 4, 5, 6, 7, 8, 9, 10, 12, 13, 14, 15, 16, 17]
    } else {
        std::array::from_fn(|i| i)
    };
    let close_indices = if debug {
        [
            0, 1, 2, 3, 4, 11, 12, 13, 15, 16, 17, 18, 19, 21, 23, 24, 27, 28,
        ]
    } else {
        std::array::from_fn(|i| i)
    };
    let body = at + if debug { 18 } else { HEAD.len() };
    let header = ins
        .get(at..body)
        .context("truncated iterator acquisition")?;
    let h = head_indices.map(|i| &header[i]);
    ensure!(
        h.iter().map(|i| i.name.as_str()).eq(HEAD),
        "unverified iterator header"
    );
    let exit_pc = jump_target(h[12])?;
    let exit = ins
        .binary_search_by_key(&exit_pc, |i| i.offset)
        .ok()
        .context("invalid loop exit")?;
    let back = exit
        .checked_sub(if debug { 30 } else { CLOSE.len() })
        .filter(|&index| index > body)
        .context("invalid loop length")?;
    let footer = &ins[back..exit];
    let f = close_indices.map(|i| &footer[i]);
    ensure!(
        f.iter().map(|i| i.name.as_str()).eq(CLOSE),
        "unverified IteratorClose"
    );
    let key = |i: &Instruction| -> Result<String> {
        let operand = i
            .operands
            .iter()
            .find(|o| o.kind == OperandKind::StringId)
            .context("iterator property")?;
        abc.string(abc.resolve_id(method, u32::try_from(operand.value)?)?)
    };
    ensure!(
        key(h[2])? == "next"
            && key(h[10])? == "done"
            && key(h[14])? == "value"
            && key(f[6])? == "return",
        "unexpected iterator property"
    );
    let iterator = h[1].operand(0)?;
    let next = h[3].operand(0)?;
    let done = h[5].operand(0)?;
    let step = h[8].operand(0)?;
    let item = h[15].operand(0)?;
    let error = f[1].operand(0)?;
    let close = f[7].operand(0)?;
    let scratch = [iterator, next, done, step];
    let local = |r: i64| (0..i64::from(code.num_vregs)).contains(&r);
    ensure!(
        scratch.into_iter().all(local)
            && local(item)
            && ![iterator, next, done].contains(&item)
            && local(error)
            && local(close)
            && BTreeSet::from(scratch).len() == 4
            && error != iterator
            && error != done
            && error != close
            && close != iterator,
        "invalid iterator scratch alias"
    );
    ensure!(
        h[6].operand(0)? == next
            && h[7].operand(1)? == iterator
            && h[9].operand(0)? == step
            && h[13].operand(0)? == step
            && (debug || item == step)
            && f[2].operand(0)? == done
            && f[5].operand(0)? == iterator
            && (debug || f[9].operand(1)? == close)
            && f[11].operand(0)? == close
            && f[12].operand(1)? == iterator
            && f[14].operand(0)? == error
            && f[16].operand(0)? == error,
        "iterator register mismatch"
    );
    let (backedge, close_handler) = if debug {
        for (index, op) in [
            (5, "ldtrue"),
            (6, "sta"),
            (7, "ldundefined"),
            (8, "sta"),
            (9, "ldhole"),
            (10, "sta"),
            (14, "sta"),
            (20, "sta"),
            (22, "sta"),
            (25, "lda"),
            (26, "throw.ifnotobject"),
            (29, "jmp"),
        ] {
            ensure!(
                footer[index].name == op,
                "unexpected IteratorClose completion"
            );
        }
        let result = footer[8].operand(0)?;
        let caught = footer[10].operand(0)?;
        let alias = footer[14].operand(0)?;
        ensure!(
            header[2].name == "lda"
                && header[2].operand(0)? == iterator
                && header[11].name == "lda"
                && header[11].operand(0)? == step
                && footer[6].operand(0)? == done
                && [result, caught, alias]
                    .into_iter()
                    .all(|r| local(r) && r != iterator && r != error)
                && footer[20].operand(0)? == result
                && footer[22].operand(0)? == caught
                && footer[25].operand(0)? == result
                && footer[26].operand(0)? == result
                && f[9].operand(1)? == alias
                && jump_target(f[0])? == footer[29].offset,
            "unverified iterator completion record"
        );
        (&footer[29], &footer[22])
    } else {
        (f[0], f[14])
    };
    ensure!(
        jump_target(backedge)? == h[6].offset
            && jump_target(f[4])? == f[16].offset
            && jump_target(f[10])? == f[16].offset
            && jump_target(f[13])? == f[14].offset,
        "invalid iterator backedge or rethrow"
    );
    let exact = |start: u32, end: u32, handler: u32| {
        layout
            .regions
            .iter()
            .any(|r| r.start == start && r.end == end && r.handler == handler)
    };
    ensure!(
        exact(ins[body].offset, f[0].offset, f[1].offset)
            && exact(f[5].offset, f[13].offset, close_handler.offset),
        "IteratorClose requires separate body and close handlers"
    );
    let limit = i64::from(code.num_vregs) + i64::from(code.num_args);
    for (index, i) in ins.iter().enumerate() {
        if (body..back).contains(&index) {
            ensure!(
                !is_exit(&i.name) && layout.dispatch(i.offset) == Dispatch::Handler(f[1].offset),
                "abrupt or protected loop body"
            );
            if is_jump(&i.name) {
                let target = jump_target(i)?;
                ensure!(
                    target == h[6].offset || (target > i.offset && target <= f[0].offset),
                    "iterator body may only branch forward or continue"
                );
            }
            for r in scratch.into_iter().filter(|&r| r != item) {
                ensure!(
                    !writes_register(i, r) && !reads_register(i, r, limit)?,
                    "iterator state escapes loop body"
                );
            }
        } else if !(at..exit).contains(&index) && is_jump(&i.name) {
            let target = jump_target(i)?;
            ensure!(
                target <= h[0].offset || target >= exit_pc,
                "external branch into iterator protocol"
            );
        }
    }
    // When .done is true, step is the final result object. Neither it nor
    // the compiler's iterator record is exposed by a native for-of statement.
    for r in scratch {
        ensure!(
            dead_before_read(ins, layout, exit_pc, r, None, limit)?,
            "observable iterator scratch on exit"
        );
    }
    Ok(Loop {
        head: at,
        body,
        back,
        exit,
        item,
        test: at + head_indices[6],
        close: back + close_indices[5],
        condition_pc: h[12].offset,
        value_pc: h[14].offset,
        store_pc: h[15].offset,
        offsets: header.iter().chain(footer).map(|i| i.offset).collect(),
    })
}
