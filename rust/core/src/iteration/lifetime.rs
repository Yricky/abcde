//! Verify use of iterator registers through catch edges and loop updates.
//! The bytecode allocator can spill a private binding, reuse its original
//! slot for ordinary locals, then restore it before the next test.
use super::{
    Completion, Dispatch, ExceptionLayout, Exit, Instruction, is_exit, is_jump, jump_target,
};
use crate::flow::{WorkList, reads_register, writes_register};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Spill {
    pub slot: i64,
    pub copies: BTreeSet<usize>,
    latches: BTreeSet<u32>,
}

impl Spill {
    /// Identify an isolated save/restore pair. The main body verifier rejects
    /// any unrelated read or write of the slot, including implicit call ranges.
    pub fn find(
        ins: &[Instruction],
        body: std::ops::Range<usize>,
        latches: &[usize],
        register: i64,
    ) -> Result<Option<Self>> {
        let mut copies = BTreeSet::new();
        let mut saved = BTreeSet::new();
        let mut restores = BTreeSet::new();
        let mut updates = BTreeSet::new();
        for pos in body.clone() {
            let i = &ins[pos];
            if i.name == "mov" && i.operand(1)? == register {
                saved.insert(i.operand(0)?);
            }
        }
        if saved.is_empty() {
            return Ok(None);
        }
        for &start in latches.iter().chain([&body.start]) {
            let update = start < body.start;
            for pos in start..body.end {
                let i = &ins[pos];
                if update && i.name == "jmp" {
                    break;
                }
                if i.name == "mov" && i.operand(0)? == register && saved.contains(&i.operand(1)?) {
                    restores.insert(i.operand(1)?);
                    copies.insert(pos);
                    if update {
                        updates.insert(ins[start].offset);
                    }
                }
            }
        }
        let Some(&slot) = restores.first() else {
            return Ok(None);
        };
        ensure!(restores.len() == 1, "ambiguous iterator state restores");
        for pos in body {
            let i = &ins[pos];
            if i.name == "mov" && i.operand(1)? == register && i.operand(0)? == slot {
                copies.insert(pos);
            }
        }
        Ok(Some(Self {
            slot,
            copies,
            latches: updates,
        }))
    }
}

pub(super) struct Body<'a> {
    pub ins: &'a [Instruction],
    pub protected: &'a ExceptionLayout,
    pub continues: &'a BTreeSet<u32>,
    /// Original backedge PC and its target, which can itself be an update.
    pub back: Option<(u32, u32)>,
    pub completions: &'a BTreeMap<u32, &'a Completion>,
    pub limit: i64,
}

// Union of possible register kinds; UNSAVED records the existence of a
// path without a valid spill. Each bit can enter a program point only once.
const PRIVATE: u8 = 1;
const LOCAL: u8 = 2;
const UNSAVED: u8 = 4;

impl Body<'_> {
    pub fn verify(
        &self,
        register: i64,
        snapshot: Option<i64>,
        spill: Option<&Spill>,
    ) -> Result<()> {
        let body = self.ins;
        let mut incoming = vec![0; body.len()];
        incoming[0] = PRIVATE | UNSAVED;
        let mut work = WorkList::new(body.len(), 3 * body.len(), "iterator register");
        work.push(0);
        while let Some(pos) = work.pop()? {
            let i = &body[pos];
            let mut state = incoming[pos];
            if let Some(c) = self.completions.get(&i.offset) {
                ensure!(
                    state & PRIVATE == 0
                        || (c.exit != Exit::Return(Some(register))
                            && !c.copies.iter().any(|copy| copy.source == register)),
                    "unproven private register at completion"
                );
                continue;
            }
            let mut send = |pc: u32, value: u8| -> Result<()> {
                let target = self
                    .back
                    .filter(|&(back, _)| back == pc)
                    .map_or(pc, |(_, to)| to);
                if self.continues.contains(&target) {
                    if spill.is_some_and(|s| s.latches.contains(&target)) {
                        ensure!(
                            value & UNSAVED == 0,
                            "uninitialized iterator state restore on backedge"
                        );
                    } else {
                        ensure!(
                            value & LOCAL == 0,
                            "overwritten iterator register on backedge"
                        );
                    }
                } else {
                    let to = body
                        .binary_search_by_key(&pc, |j| j.offset)
                        .ok()
                        .context("iterator branch boundary")?;
                    if incoming[to] & value != value {
                        incoming[to] |= value;
                        work.push(to);
                    }
                }
                Ok(())
            };
            // A catch sees the prestate of its throwing operation.
            if crate::effects::effect(i) != crate::effects::Effect::Pure
                && let Dispatch::Handler(pc) = self.protected.dispatch(i.offset)
            {
                send(pc, state)?;
            }
            if reads_register(i, register, self.limit)? {
                if i.name == "mov" && snapshot == Some(i.operand(0)?) {
                    ensure!(state & LOCAL == 0, "iterator snapshot after local reuse");
                } else if i.name == "mov"
                    && spill.is_some_and(|s| i.operand(0).ok() == Some(s.slot))
                {
                    ensure!(state & LOCAL == 0, "iterator spill after local reuse");
                    state &= !UNSAVED;
                } else {
                    ensure!(state & PRIVATE == 0, "iterator state escapes loop body");
                }
            }
            if writes_register(i, register) {
                if i.name == "mov" && spill.is_some_and(|s| i.operand(1).ok() == Some(s.slot)) {
                    ensure!(state & UNSAVED == 0, "uninitialized iterator state restore");
                    state = PRIVATE;
                } else {
                    state = LOCAL | (state & UNSAVED);
                }
            }
            if is_jump(&i.name) {
                send(jump_target(i)?, state)?;
            }
            if i.name != "jmp" && !is_exit(&i.name) {
                send(i.offset + i.size, state)?;
            }
        }
        Ok(())
    }
}
