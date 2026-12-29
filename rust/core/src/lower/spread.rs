//! Native spread into an unexposed destination with a proven dense prefix.
//! The old array identity must be unobservable, even on an exception.
use super::{ACC, reg_in_role};
use crate::{
    abc::{Abc, Method},
    cfg::{is_exit, is_jump, jump_target},
    classes::Role,
    exception::{Dispatch, ExceptionLayout},
    flow::{dead_before_read, reads_register, writes_register},
    ir::{Expr, Statement, Stmt},
    isa::{AccEffect, Instruction, OperandKind},
};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Recovery {
    pub overrides: BTreeMap<u32, Vec<Statement>>,
    pub uses_apply: bool,
    pub uses_append: bool,
    pub verified_sites: BTreeSet<u32>,
}

pub(super) fn recover(
    abc: &Abc,
    method: &Method,
    ins: &[Instruction],
    layout: &ExceptionLayout,
    role: Role,
    bindings: &crate::bindings::Recovery,
) -> Result<Recovery> {
    let mut result = Recovery::default();
    if !ins.iter().any(|i| i.name == "starrayspread") {
        return Ok(result);
    }
    let code = method.code.as_ref().context("spread without code")?;
    let limit = i64::from(code.num_vregs) + i64::from(code.num_args);
    let reg = |r| reg_in_role(code, r, role);
    let mut entries = layout
        .regions
        .iter()
        .map(|r| r.handler)
        .collect::<BTreeSet<_>>();
    for i in ins.iter().filter(|i| is_jump(&i.name)) {
        entries.insert(jump_target(i)?);
    }
    let mut proof_budget = 1_000_000usize;
    let mut expanded = BTreeMap::new();
    for (at, spread) in ins
        .iter()
        .enumerate()
        .filter(|(_, i)| i.name == "starrayspread")
    {
        let error = || {
            format!(
                "unsupported_instruction: starrayspread at 0x{:x}",
                spread.offset
            )
        };
        let array = spread.operand(0)?;
        let index = spread.operand(1)?;
        ensure!(
            array != index
                && [array, index]
                    .iter()
                    .all(|&r| (0..i64::from(code.num_vregs)).contains(&r)),
            "{}: unverified destination or index",
            error()
        );
        let previous = |r| {
            let mut found = None;
            for pos in (at.saturating_sub(128)..at).rev() {
                let op = &ins[pos];
                if is_jump(&op.name) || is_exit(&op.name) || entries.contains(&op.offset) {
                    break;
                }
                if writes_register(op, r) {
                    if op.name == "sta" && pos > 0 {
                        found = Some(pos);
                    }
                    break;
                }
            }
            found
        };
        let append = if let Some(&prior) = expanded.get(&array) {
            appends_at_length(&ins[prior..=at], &entries, array, index, limit)?
        } else {
            false
        };
        let value = if append {
            result.uses_append = true;
            Expr::AppendSpread {
                array: Box::new(reg(array)?),
                iterable: Box::new(Expr::name(ACC)),
            }
        } else {
            let prefix = dense_prefix(ins, layout, at, array, limit, bindings, &mut proof_budget)
                .with_context(error)?;
            // The index can be hoisted over unrelated calls, conditionals and
            // loops. On the fast path the adjacent store dominates this use.
            let constant = if !entries.contains(&spread.offset)
                && let Some(p) = previous(index)
                && ins[p - 1].name == "ldai"
            {
                Some(ins[p - 1].operand(0)?)
            } else {
                proof_budget = proof_budget
                    .checked_sub(ins.len())
                    .context("spread index proof budget")?;
                crate::flow::integer_at(ins, layout, spread.offset, index)?
            };
            ensure!(
                constant == Some(prefix as i64),
                "{}: index differs from private array length",
                error()
            );
            if prefix == 0 {
                Expr::SpreadArray(Box::new(Expr::name(ACC)))
            } else {
                let object = reg(array)?;
                Expr::ArrayWithSpread {
                    prefix: (0..prefix)
                        .map(|n| Expr::property(object.clone(), Expr::Number(n as f64)))
                        .collect(),
                    iterable: Box::new(Expr::name(ACC)),
                }
            }
        };
        expanded.insert(array, at);
        if let Dispatch::Handler(handler) = layout.dispatch(spread.offset) {
            ensure!(
                dead_before_read(ins, layout, handler, array, None, limit)?,
                "{}: handler may observe a partially initialized array",
                error()
            );
        }
        let [load, length, tail @ ..] = &ins[at + 1..] else {
            anyhow::bail!("{}: missing length read", error())
        };
        let key = length
            .operands
            .iter()
            .find(|o| o.kind == OperandKind::StringId);
        ensure!(
            load.name == "lda"
                && load.operand(0)? == array
                && length.name == "ldobjbyname"
                && abc.string(
                    abc.resolve_id(method, u32::try_from(key.context("length key")?.value)?)?
                )? == "length"
                && !entries.contains(&load.offset)
                && !entries.contains(&length.offset),
            "{}: spread result must be overwritten by destination length",
            error()
        );
        result.verified_sites.insert(spread.offset);
        result.overrides.insert(
            spread.offset,
            vec![Statement::at(
                spread.offset,
                Stmt::Assign {
                    target: reg(array)?,
                    value,
                },
            )],
        );

        // Apply consumes an array-like argument list. Never use fn(...list)
        // here: it would observe a second, possibly modified array iterator.
        let (tail, reloaded) = if let [store, reload, rest @ ..] = tail
            && store.name == "sta"
            && store.operand(0)? != array
            && reload.name == "lda"
            && reload.operand(0)? == array
            && !entries.contains(&store.offset)
            && !entries.contains(&reload.offset)
        {
            (rest, true)
        } else {
            (tail, false)
        };
        let Some(first) = tail.first() else { continue };
        let (call, expr) = match tail {
            [callee, apply, ..]
                if callee.name == "lda" && apply.name == "apply" && apply.operand(2)? == array =>
            {
                (
                    apply,
                    Expr::Apply {
                        callee: Box::new(Expr::name(ACC)),
                        receiver: Box::new(reg(apply.operand(1)?)?),
                        arguments: Box::new(reg(array)?),
                    },
                )
            }
            [load, construct, ..]
                if load.name == "lda"
                    && load.operand(0)? == array
                    && construct.name == "newobjapply" =>
            {
                (
                    construct,
                    Expr::ConstructWithArray {
                        callee: Box::new(reg(construct.operand(1)?)?),
                        arguments: Box::new(Expr::name(ACC)),
                    },
                )
            }
            [construct, ..] if construct.name == "newobjapply" && reloaded => (
                construct,
                Expr::ConstructWithArray {
                    callee: Box::new(reg(construct.operand(1)?)?),
                    arguments: Box::new(Expr::name(ACC)),
                },
            ),
            _ => continue,
        };
        ensure!(
            !entries.contains(&first.offset) && !entries.contains(&call.offset),
            "{}: call has another predecessor",
            error()
        );
        result.uses_apply = true;
        result.overrides.insert(
            call.offset,
            vec![Statement::at(
                call.offset,
                Stmt::Assign {
                    target: Expr::name(ACC),
                    value: expr,
                },
            )],
        );
    }
    Ok(result)
}

/// Prove one allocation and the same dense own-data prefix along *every*
/// path reaching the spread. A path can leave the region, but cannot
/// enter past the allocation or expose a second reference to the array.
fn dense_prefix(
    ins: &[Instruction],
    layout: &ExceptionLayout,
    at: usize,
    array: i64,
    limit: i64,
    bindings: &crate::bindings::Recovery,
    budget: &mut usize,
) -> Result<usize> {
    let save = (at.saturating_sub(512)..at)
        .rev()
        .find(|&p| writes_register(&ins[p], array))
        .filter(|&p| p > 0 && ins[p].name == "sta")
        .context("missing private array store")?;
    let create = &ins[save - 1];
    let len = match create.name.as_str() {
        "createemptyarray" => 0,
        "createarraywithbuffer" => {
            let [
                Statement {
                    kind:
                        Stmt::Assign {
                            value: Expr::Array(values),
                            ..
                        },
                    ..
                },
            ] = bindings
                .overrides
                .get(&create.offset)
                .context("unknown array buffer")?
                .as_slice()
            else {
                anyhow::bail!("unverified array buffer")
            };
            values.len()
        }
        _ => anyhow::bail!("expected private array allocation"),
    };
    *budget = budget
        .checked_sub(ins.len())
        .context("spread array proof budget")?;
    let region = ins[save].offset..=ins[at].offset;
    ensure!(
        !layout.regions.iter().any(|r| region.contains(&r.handler)),
        "handler enters array initialization"
    );
    for i in ins
        .iter()
        .filter(|i| is_jump(&i.name) && !region.contains(&i.offset))
    {
        ensure!(
            !region.contains(&jump_target(i)?),
            "side entry into array initialization"
        );
    }
    // Every successful path to the next instruction has the same number
    // of initialized own indexes. The allocation in ACC is still private
    // only until the first overwrite.
    let first = save + 1;
    let mut entry = vec![None; at - first + 1];
    entry[0] = Some((len, true));
    for p in first..at {
        let Some((mut count, mut in_acc)) = entry[p - first] else {
            continue;
        };
        let op = &ins[p];
        ensure!(
            !in_acc || !matches!(op.acc, AccEffect::Read | AccEffect::ReadWrite),
            "array still in accumulator"
        );
        if reads_register(op, array, limit)? {
            let key = op.operands.last().context("array index")?;
            ensure!(
                matches!(op.name.as_str(), "stownbyindex" | "wide.stownbyindex")
                    && key.kind == OperandKind::Unsigned
                    && key.value == count as i64,
                "destination alias, sparse index or escape"
            );
            count += 1;
        }
        if matches!(op.acc, AccEffect::Write | AccEffect::ReadWrite) {
            in_acc = false;
        }
        let mut send = |dest: usize| -> Result<()> {
            ensure!(dest > p && dest <= at, "cycle in array initialization");
            let incoming = entry[dest - first].get_or_insert((count, in_acc));
            ensure!(
                incoming.0 == count,
                "different prefix lengths on incoming edges"
            );
            incoming.1 |= in_acc;
            Ok(())
        };
        if is_jump(&op.name) {
            let target = jump_target(op)?;
            if region.contains(&target) {
                send(
                    ins.binary_search_by_key(&target, |i| i.offset)
                        .ok()
                        .context("array branch target")?,
                )?;
            }
        }
        if op.name != "jmp" && !is_exit(&op.name) {
            send(p + 1)?;
        }
    }
    let Some((n, false)) = entry[at - first] else {
        anyhow::bail!("destination is also iterable or unreachable")
    };
    ensure!(n <= 128, "array prefix budget");
    Ok(n)
}

/// The prior spread already proved an adjacent load of this array.length.
/// Only a straight-line, unaliased path may reuse that snapshot as index.
fn appends_at_length(
    span: &[Instruction],
    entries: &BTreeSet<u32>,
    array: i64,
    index: i64,
    limit: i64,
) -> Result<bool> {
    let [_, _, _, save, middle @ .., last] = span else {
        return Ok(false);
    };
    if save.name != "sta"
        || save.operand(0)? != index
        || entries.contains(&save.offset)
        || entries.contains(&last.offset)
        || middle.len() > 512
    {
        return Ok(false);
    }
    for i in middle {
        if is_jump(&i.name)
            || is_exit(&i.name)
            || entries.contains(&i.offset)
            || writes_register(i, array)
            || writes_register(i, index)
            || reads_register(i, array, limit)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}
