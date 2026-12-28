//! Native array spread only for an empty, unexposed destination and index 0.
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
}

pub(super) fn recover(
    abc: &Abc,
    method: &Method,
    ins: &[Instruction],
    layout: &ExceptionLayout,
    role: Role,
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
                    .all(|&r| (0..i64::from(code.num_vregs)).contains(&r))
                && !entries.contains(&spread.offset),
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
        let save = previous(array)
            .filter(|&p| ins[p - 1].name == "createemptyarray")
            .with_context(|| format!("{}: expected fresh empty array", error()))?;
        // A zero can be hoisted over unrelated calls, conditionals and
        // loops. On the fast path the adjacent store dominates this use.
        let constant = if let Some(p) = previous(index)
            && ins[p - 1].name == "ldai"
        {
            Some(ins[p - 1].operand(0)?)
        } else {
            proof_budget = proof_budget
                .checked_sub(ins.len())
                .context("spread index proof budget")?;
            crate::flow::integer_at(ins, layout, spread.offset, index)?
        };
        ensure!(constant == Some(0), "{}: expected index zero", error());
        let mut in_acc = true;
        for op in &ins[save + 1..at] {
            ensure!(
                !reads_register(op, array, limit)?
                    && (!in_acc || !matches!(op.acc, AccEffect::Read | AccEffect::ReadWrite)),
                "{}: destination alias or escape",
                error()
            );
            if matches!(op.acc, AccEffect::Write | AccEffect::ReadWrite) {
                in_acc = false;
            }
        }
        ensure!(!in_acc, "{}: destination is also iterable", error());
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
        result.overrides.insert(
            spread.offset,
            vec![Statement::at(
                spread.offset,
                Stmt::Assign {
                    target: reg(array)?,
                    value: Expr::SpreadArray(Box::new(Expr::name(ACC))),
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
