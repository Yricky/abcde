//! Flow graph with distinct ordinary and instruction-origin exceptional edges.
pub(crate) mod copies;
mod integer;
pub use crate::cfg::{Graph as FlowGraph, ThrowSite};
pub(crate) use integer::integer_at;

use crate::{
    cfg::{is_exit, is_jump, jump_target},
    effects::{Effect, effect},
    exception::{Dispatch, ExceptionLayout},
    isa::{Instruction, OperandKind},
};
use anyhow::{Context, Result, ensure};
use std::collections::VecDeque;

/// Deduplicated work queue for finite data-flow problems. Each analysis
/// specifies its own budget. An exhausted budget never yields partial proofs.
pub(crate) struct WorkList {
    pending: VecDeque<usize>,
    deferred: VecDeque<usize>,
    queued: Vec<bool>,
    remaining: usize,
    label: &'static str,
}

impl WorkList {
    pub(crate) fn new(nodes: usize, budget: usize, label: &'static str) -> Self {
        Self {
            pending: VecDeque::new(),
            deferred: VecDeque::new(),
            queued: vec![false; nodes],
            remaining: budget,
            label,
        }
    }

    pub(crate) fn push(&mut self, node: usize) {
        if !self.queued[node] {
            self.queued[node] = true;
            self.pending.push_back(node);
        }
    }

    /// Queue a high fan-out transfer after all pending ordinary nodes.
    pub(crate) fn defer(&mut self, node: usize) {
        if !self.queued[node] {
            self.queued[node] = true;
            self.deferred.push_back(node);
        }
    }

    pub(crate) fn charge(&mut self, cost: usize) -> Result<()> {
        if self.remaining < cost {
            return Err(crate::budget::WorkBudgetExceeded { label: self.label }.into());
        }
        self.remaining -= cost;
        Ok(())
    }

    pub(crate) fn pop(&mut self) -> Result<Option<usize>> {
        let Some(node) = self
            .pending
            .pop_front()
            .or_else(|| self.deferred.pop_front())
        else {
            return Ok(None);
        };
        self.charge(1)?;
        self.queued[node] = false;
        Ok(Some(node))
    }
}

/// Register operands encode only the first element of a call range. The
/// receiver of callthisrange is an additional argument. Newobjrange already
/// includes its constructor. Reject unknown encodings and arithmetic overflow.
pub(crate) fn register_range(i: &Instruction, limit: i64) -> Result<Option<std::ops::Range<i64>>> {
    let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
    ensure!(
        name != "createobjectwithexcludedkeys",
        "pc 0x{:x}: unproven implicit register range in {name}",
        i.offset
    );
    if !name.contains("range") {
        return Ok(None);
    }
    ensure!(
        matches!(
            name,
            "callrange" | "callthisrange" | "newobjrange" | "supercallthisrange"
        ),
        "pc 0x{:x}: unknown implicit register range",
        i.offset
    );
    let start = i.operands.last().context("range base")?.value;
    let count = i.operand(usize::from(!i.name.starts_with("wide.")))?;
    let end = start
        .checked_add(count)
        .and_then(|v| v.checked_add(i64::from(name == "callthisrange")))
        .context("invalid register range overflow")?;
    ensure!(
        start >= 0 && count >= 0 && end <= limit,
        "register range out of bounds at 0x{:x}",
        i.offset
    );
    Ok(Some(start..end))
}

pub(crate) fn writes_register(i: &Instruction, register: i64) -> bool {
    matches!(i.name.as_str(), "sta" | "mov") && i.operand(0).ok() == Some(register)
}

pub(crate) fn reads_register(i: &Instruction, register: i64, limit: i64) -> Result<bool> {
    Ok(
        register_range(i, limit)?.is_some_and(|range| range.contains(&register))
            || i.operands.iter().enumerate().any(|(n, o)| {
                o.kind == OperandKind::Register
                    && o.value == register
                    && !(n == 0 && matches!(i.name.as_str(), "sta" | "mov"))
            }),
    )
}

/// Prove that no path from a given instruction can observe the old value of a
/// register. A throwing operation sends its prestate to the selected handler.
/// Only a previously certified async wrapper may supply a terminal reject PC
/// and permit its raw protocol opcodes before their separate validation.
pub(crate) fn dead_before_read(
    instructions: &[Instruction],
    layout: &ExceptionLayout,
    start: u32,
    register: i64,
    async_reject: Option<u32>,
    register_limit: i64,
) -> Result<bool> {
    let mut pending = vec![start];
    let mut seen = std::collections::BTreeSet::new();
    let limit = if async_reject.is_some() {
        instructions.len()
    } else {
        4096
    };
    while let Some(pc) = pending.pop() {
        if Some(pc) == async_reject || !seen.insert(pc) {
            continue;
        }
        if seen.len() > limit {
            return Ok(false);
        }
        let index = instructions
            .binary_search_by_key(&pc, |i| i.offset)
            .ok()
            .context("invalid register liveness boundary")?;
        let i = &instructions[index];
        let op_effect = effect(i);
        if (async_reject.is_none() && op_effect == Effect::Unproven)
            || reads_register(i, register, register_limit)?
        {
            return Ok(false);
        }
        if op_effect != Effect::Pure
            && let Dispatch::Handler(handler) = layout.dispatch(pc)
        {
            pending.push(handler);
        }
        if writes_register(i, register) {
            continue;
        }
        if is_jump(&i.name) {
            pending.push(jump_target(i)?);
        }
        if !is_exit(&i.name) && i.name != "jmp" {
            pending.push(
                instructions
                    .get(index + 1)
                    .context("register liveness fallthrough")?
                    .offset,
            );
        }
    }
    Ok(true)
}
