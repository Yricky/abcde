//! Verify the compiler's synchronous iterator protocol before contracting it.
//! Keep the real CFG and exception table for register, import and capture proofs.
mod completion;
mod pattern;
use crate::{
    abc::{Abc, Code, Method},
    cfg::{is_exit, is_jump, jump_target},
    exception::{Dispatch, ExceptionLayout},
    flow::{dead_before_read, reads_register, writes_register},
    isa::{Instruction, OperandKind},
};
use anyhow::{Context, Result, ensure};
pub(crate) use completion::Exit;
use completion::{Completion, Protocol};
use pattern::Pattern;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Iterations {
    pub(crate) loops: Vec<Loop>,
    pub(crate) patterns: Vec<Pattern>,
    pub(crate) outer: ExceptionLayout,
    protocol: BTreeSet<u32>,
}

/// A fresh lexical frame in the single-entry prefix of a verified body.
/// A block outside this interval must never inherit the active frame.
pub(crate) struct IterationScope {
    pub head: u32,
    pub body: std::ops::Range<u32>,
}

pub(crate) struct Loop {
    pub(crate) head: usize,
    pub(crate) body: usize,
    pub(crate) back: usize,
    pub(crate) exit: usize,
    pub(crate) end: usize,
    pub(crate) test: usize,
    pub(crate) setup: std::ops::Range<usize>,
    pub(crate) latches: Vec<usize>,
    close: usize,
    pub(crate) handler: usize,
    pub(crate) last_throw: usize,
    first_throw: usize,
    pub(crate) close_handler: u32,
    pub(crate) item: i64,
    pub(crate) condition_pc: u32,
    pub(crate) value_pc: u32,
    pub(crate) store_pc: u32,
    pub(crate) offsets: Vec<u32>,
    pub(crate) completions: Vec<Completion>,
    pub(crate) protected: ExceptionLayout,
}

impl Loop {
    fn owns(&self, r: &crate::exception::Region, ins: &[Instruction]) -> bool {
        (r.start == ins[self.body].offset && r.handler == ins[self.handler].offset)
            || (r.start == ins[self.close].offset && r.handler == self.close_handler)
            || self.completions.iter().any(|c| r.start == c.close_pc)
            || self
                .protected
                .regions
                .iter()
                .any(|p| p.start == r.start && p.end == r.end && p.handler == r.handler)
    }

    fn check_dispatch(
        &self,
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
        expected: Dispatch,
    ) -> Result<()> {
        for i in &ins[self.head..self.body] {
            ensure!(
                layout.dispatch(i.offset) == expected,
                "unsupported_exception_region: inconsistent iterator acquisition dispatch"
            );
        }
        ensure!(
            layout.dispatch(ins[self.last_throw].offset) == expected
                && layout.dispatch(ins[self.first_throw].offset) == expected,
            "unsupported_exception_region: iterator rethrow dispatch"
        );
        if let Dispatch::Handler(handler) = expected {
            // Nothing in an outer catch may observe the compiler's private
            // iterator, result, or close scratch registers. Retained user
            // body stores are represented by the original IR.
            let mut scratch = BTreeSet::new();
            for i in &ins[self.head..self.end] {
                if (self.offsets.binary_search(&i.offset).is_ok()
                    || (i.offset < ins[self.test].offset && i.name == "mov"))
                    && matches!(i.name.as_str(), "sta" | "mov")
                {
                    scratch.insert(i.operand(0)?);
                }
            }
            let limit = i64::from(code.num_vregs) + i64::from(code.num_args);
            ensure!(
                scratch.len() <= 128,
                "unsupported_exception_region: iterator scratch budget"
            );
            for reg in scratch {
                ensure!(
                    dead_before_read(ins, layout, handler, reg, None, limit)?,
                    "unsupported_exception_region: outer handler reads iterator state"
                );
            }
        }
        Ok(())
    }
}

impl Iterations {
    pub(crate) fn scopes(
        &self,
        ins: &[Instruction],
        layout: &ExceptionLayout,
    ) -> BTreeMap<u32, IterationScope> {
        let mut scopes = BTreeMap::new();
        for info in &self.loops {
            let Some(site) = ins[info.body..info.back]
                .iter()
                .find(|i| !matches!(i.name.as_str(), "mov" | "lda" | "sta" | "nop"))
            else {
                continue;
            };
            if !matches!(
                site.name.strip_prefix("wide.").unwrap_or(&site.name),
                "newlexenv" | "newlexenvwithname"
            ) {
                continue;
            }
            // Even after a pop, no ordinary or exceptional edge may start
            // another allocation in the same native iteration.
            let prefix = ins[info.body].offset..=site.offset;
            if ins
                .iter()
                .any(|i| is_jump(&i.name) && jump_target(i).is_ok_and(|pc| prefix.contains(&pc)))
                || layout.regions.iter().any(|r| prefix.contains(&r.handler))
            {
                continue;
            }
            scopes.insert(
                site.offset,
                IterationScope {
                    head: ins[info.head].offset,
                    body: ins[info.body].offset..ins[info.back].offset,
                },
            );
        }
        scopes
    }

    pub(crate) fn contains(&self, pc: u32) -> bool {
        self.protocol.contains(&pc)
    }

    /// A proven completion never exposes the VM-only marker. Keep its
    /// writes and CFG intact for shared-state checks, but model the private
    /// marker as a public value so lexical validation cannot mistake its
    /// internal comparison for a user operation.
    pub(crate) fn hide_completion_sentinels(&self, instructions: &mut [Instruction]) {
        for pattern in &self.patterns {
            for i in &mut instructions[pattern.head..pattern.end] {
                if i.name == "ldhole" {
                    i.name = "ldundefined".into();
                }
            }
        }
        for info in &self.loops {
            // The exceptional close may itself be unreachable when a user
            // catch handles every throw. Its O0 marker is equally private.
            for i in &mut instructions[info.handler..info.end] {
                if i.name == "ldhole" {
                    i.name = "ldundefined".into();
                }
            }
            for c in &info.completions {
                for i in &mut instructions[c.start..c.end] {
                    if i.name == "ldhole" {
                        i.name = "ldundefined".into();
                    }
                }
            }
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.loops.is_empty() && self.patterns.is_empty()
    }

    pub(crate) fn overlaps(&self, start: usize, end: usize) -> bool {
        self.loops.iter().any(|l| start < l.end && l.head < end)
            || self.patterns.iter().any(|p| start < p.end && p.head < end)
    }

    pub(crate) fn verify(
        abc: &Abc,
        method: &Method,
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
    ) -> Result<Self> {
        match Self::verify_protocol(abc, method, code, ins, layout) {
            Ok(iterations) => Ok(iterations),
            Err(original) => {
                // Keep every earlier result intact. Optimized nested catches
                // can introduce extra moves before almost every throw site.
                let receiver = crate::flow::copies::ordinary_receiver(method, ins);
                let Some(mut projected) = snapshots(code, ins, layout, receiver, None) else {
                    return Err(original);
                };
                let Ok(mut verified) = Self::verify_protocol(abc, method, code, &projected, layout)
                else {
                    return Err(original);
                };
                // With disjoint loops the first pass may have ignored a
                // refresh between them. Keep those instructions and redo
                // the entire liveness proof before committing any elision.
                let owned = |pos| verified.overlaps(pos, pos + 1);
                if ins
                    .iter()
                    .zip(&projected)
                    .enumerate()
                    .any(|(pos, (i, j))| i.name != j.name && !owned(pos))
                {
                    let Some(restricted) = snapshots(code, ins, layout, receiver, Some(&owned))
                    else {
                        return Err(original);
                    };
                    projected = restricted;
                    let Ok(checked) = Self::verify_protocol(abc, method, code, &projected, layout)
                    else {
                        return Err(original);
                    };
                    verified = checked;
                }
                for (pos, (old, new)) in ins.iter().zip(&projected).enumerate() {
                    if old.name == new.name || verified.protocol.contains(&old.offset) {
                        continue;
                    }
                    let Some(owner) = verified
                        .loops
                        .iter_mut()
                        .find(|l| (l.head..l.end).contains(&pos))
                    else {
                        return Err(original);
                    };
                    if verified.protocol.insert(old.offset) {
                        owner.offsets.push(old.offset);
                    }
                }
                for info in &mut verified.loops {
                    info.offsets.sort_unstable();
                }
                Ok(verified)
            }
        }
    }

    fn verify_protocol(
        abc: &Abc,
        method: &Method,
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
    ) -> Result<Self> {
        let mut result = Self::default();
        // Destructuring uses GETITERATOR too, but the steps are unrolled.
        // Retain the real layout for flow proofs and project only its verified
        // private handlers out of enclosing iterator and user regions.
        let mut projected = std::borrow::Cow::Borrowed(layout);
        let mut sites = Vec::new();
        for (at, i) in ins
            .iter()
            .enumerate()
            .filter(|(_, i)| i.name == "getiterator")
        {
            ensure!(
                sites.len() < 128 && (sites.len() + 1).saturating_mul(ins.len()) <= 1_000_000,
                "unsupported_instruction: getiterator at 0x{:x}: iterator analysis budget",
                i.offset
            );
            sites.push(at);
        }
        for &at in &sites {
            if !Pattern::candidate(ins, at) {
                continue;
            }
            let p = Pattern::verify(abc, method, code, ins, layout, at).with_context(|| {
                format!(
                    "unsupported_instruction: getiterator at 0x{:x}",
                    ins[at].offset
                )
            })?;
            result.protocol.extend(p.offsets.iter().copied());
            projected
                .to_mut()
                .regions
                .retain(|r| !(ins[p.head].offset..ins[p.end].offset).contains(&r.handler));
            result.patterns.push(p);
        }
        let layout = projected.as_ref();
        // Prove inner loops first. A verified child has one ordinary
        // continuation and an exceptional exit to its enclosing handler.
        for &at in sites.iter().rev() {
            if result.contains(ins[at].offset) {
                continue;
            }
            let core = || {
                format!(
                    "unsupported_instruction: getiterator at 0x{:x}",
                    ins[at].offset
                )
            };
            let info = verify_loop(
                abc,
                method,
                code,
                ins,
                layout,
                at,
                &result.loops,
                &result.patterns,
            )
            .with_context(core)?;
            result.protocol.extend(info.offsets.iter().copied());
            result.loops.push(info);
        }
        if !result.is_empty() {
            // Partition by identity, not merely a common start PC.
            // Real user handlers remain in serialized order after projecting
            // each verified protocol into one native iteration statement.
            let mut remaining = Vec::new();
            for r in &layout.regions {
                if result.loops.iter().any(|l| l.owns(r, ins)) {
                    continue;
                }
                for info in &result.loops {
                    let head = ins[info.head].offset;
                    let exit = ins[info.end].offset;
                    let disjoint = r.end <= head || r.start >= exit;
                    ensure!(
                        disjoint
                            || (r.start <= head
                                && r.end
                                    >= ins[info.last_throw].offset + ins[info.last_throw].size),
                        "unsupported_exception_region: partially protected iterator"
                    );
                    ensure!(
                        r.handler <= head || r.handler >= exit,
                        "unsupported_exception_region: handler enters iterator protocol"
                    );
                }
                remaining.push(r.clone());
            }
            let isolated = remaining.iter().all(|r| {
                code.tries.iter().any(|t| {
                    t.start == r.start
                        && t.length == r.end - r.start
                        && t.catches.first().is_some_and(|c| c.handler_pc == r.handler)
                        && crate::exception::isolated_rethrow(code, ins, t)
                            .is_some_and(|pc| layout.dispatch(pc) == Dispatch::Propagate)
                        && result
                            .loops
                            .iter()
                            .all(|l| r.end <= ins[l.head].offset || r.start >= ins[l.end].offset)
                })
            });
            if !isolated {
                result.outer.regions = remaining;
            }
            for info in &result.loops {
                let parent = result
                    .loops
                    .iter()
                    .find(|l| (l.body..l.back).contains(&info.head));
                let head = ins[info.head].offset;
                let expected = if let Some(parent) = parent {
                    let inherited = parent.protected.dispatch(head);
                    match inherited {
                        Dispatch::Propagate => Dispatch::Handler(ins[parent.handler].offset),
                        handler => handler,
                    }
                } else {
                    ensure!(info.exit >= info.end, "orphaned backward iterator exit");
                    result.outer.dispatch(head)
                };
                info.check_dispatch(code, ins, layout, expected)?;
            }
        }
        Ok(result)
    }
}

/// Project redundant refreshes and only the dead copies feeding them.
/// Keep the original bytecode for lexical, binding and import recovery.
/// A save that can still be read on any normal or exceptional path stays.
fn snapshots(
    code: &Code,
    ins: &[Instruction],
    layout: &ExceptionLayout,
    receiver: bool,
    owned: Option<&dyn Fn(usize) -> bool>,
) -> Option<Vec<Instruction>> {
    let first = ins.iter().position(|i| i.name == "getiterator")?;
    let last = ins.iter().rposition(|i| i.name == "throw")?;
    let locals = i64::from(code.num_vregs);
    let limit = locals + i64::from(code.num_args);
    let mut remove = crate::flow::copies::redundant(ins, layout, locals, limit, receiver).ok()?;
    remove.retain(|&p| (first..last).contains(&p) && owned.is_none_or(|owns| owns(p)));
    if remove.is_empty() || remove.len() > 2048 {
        return None;
    }
    let mut projected = ins.to_vec();
    let mut budget = 1_000_000usize;
    for _ in 0..4 {
        let mut sources = BTreeSet::new();
        for p in std::mem::take(&mut remove) {
            let i = &mut projected[p];
            sources.insert(i.operand(1).ok()?);
            i.name = "nop".into();
            i.operands.clear();
            i.acc = crate::isa::AccEffect::None;
        }
        for p in first..last {
            let i = &projected[p];
            if i.name != "mov" || owned.is_some_and(|owns| !owns(p)) {
                continue;
            }
            let dest = i.operand(0).ok()?;
            let src = i.operand(1).ok()?;
            if (0..locals).contains(&dest)
                && sources.contains(&dest)
                && ((0..locals).contains(&src)
                    || (locals + 3..limit).contains(&src)
                    || receiver && src == locals + 2)
            {
                budget = budget.checked_sub(ins.len().min(4096))?;
                if dead_before_read(&projected, layout, ins[p + 1].offset, dest, None, limit)
                    .ok()?
                {
                    remove.insert(p);
                }
            }
        }
        if remove.is_empty() {
            break;
        }
    }
    Some(projected)
}

fn physical_end(
    ins: &[Instruction],
    layout: &ExceptionLayout,
    body: usize,
    test: usize,
    debug: bool,
) -> Option<usize> {
    let start = ins.get(body)?.offset;
    layout
        .regions
        .iter()
        .filter(|r| r.start == start)
        .find_map(|r| {
            let mut at = ins.binary_search_by_key(&r.handler, |i| i.offset).ok()?;
            let mut consume = |name: &str| {
                while matches!(ins.get(at)?.name.as_str(), "nop" | "mov") {
                    at += 1;
                }
                let op = ins.get(at)?;
                at += 1;
                (op.name == name).then_some(op)
            };
            consume("sta")?;
            consume("lda")?;
            consume("callruntime.istrue")?;
            let last = jump_target(consume("jnez")?).ok()?;
            at = ins.binary_search_by_key(&last, |i| i.offset).ok()?;
            while matches!(ins.get(at)?.name.as_str(), "nop" | "mov") {
                at += 1;
            }
            if ins.get(at)?.name != "lda" || ins.get(at + 1)?.name != "throw" {
                return None;
            }
            at += 2;
            let latch = ins.get(at)?;
            if latch.name == "jmp" && jump_target(latch).ok() == Some(ins[test].offset) {
                at += 1;
            } else if debug {
                return None;
            }
            Some(at)
        })
}

#[allow(clippy::too_many_arguments)]
fn verify_loop(
    abc: &Abc,
    method: &Method,
    code: &Code,
    ins: &[Instruction],
    layout: &ExceptionLayout,
    at: usize,
    later: &[Loop],
    patterns: &[Pattern],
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
    // O2 can put loop-carried copies between acquisition and the
    // per-iteration test. It also schedules some update blocks between
    // the done branch and the load of step.value, bypassed by a jump.
    let mut idx = at;
    let mut setup = at..at;
    let mut latches = Vec::new();
    let mut head_indices = [0usize; HEAD.len()];
    let mut test = at;
    for (n, &op) in HEAD.iter().enumerate() {
        if debug && matches!(n, 2 | 10) {
            idx += 1;
        }
        if !debug && n == 6 {
            let start = idx;
            while ins.get(idx).is_some_and(|i| i.name == "mov") {
                idx += 1;
            }
            setup = start..idx;
        }
        if n == 6 {
            test = idx;
        }
        if !debug {
            while ins.get(idx).is_some_and(|i| i.name == "nop") {
                idx += 1;
            }
        }
        if !debug && n == 13 && ins.get(idx).is_some_and(|i| i.name == "jmp") {
            let pc = jump_target(&ins[idx])?;
            let limit = ins
                .binary_search_by_key(&pc, |i| i.offset)
                .ok()
                .context("iterator value boundary")?;
            ensure!(limit > idx + 1, "invalid update bypass");
            idx += 1;
            while idx < limit {
                let start = idx;
                while idx < limit && matches!(ins[idx].name.as_str(), "mov" | "nop") {
                    idx += 1;
                }
                ensure!(
                    idx > start
                        && idx < limit
                        && ins[idx].name == "jmp"
                        && jump_target(&ins[idx])? == ins[test].offset,
                    "invalid iterator update edge"
                );
                latches.push(start);
                idx += 1;
            }
            // The value block can start with a verified snapshot refresh.
            while ins.get(idx).is_some_and(|i| i.name == "nop") {
                idx += 1;
            }
        }
        ensure!(
            ins.get(idx).is_some_and(|i| i.name == op),
            "unverified iterator header"
        );
        head_indices[n] = idx - at;
        idx += 1;
    }
    let body = idx;
    let header = &ins[at..body];
    let h = head_indices.map(|i| &header[i]);
    let exit_pc = jump_target(h[12])?;
    let exit = ins
        .binary_search_by_key(&exit_pc, |i| i.offset)
        .ok()
        .context("invalid loop exit")?;
    // The done branch can skip a sibling arm after the footer, or it
    // can go directly to an outer test. Locate the two rethrows using
    // the body handler. The complete protocol is still verified below.
    let end = physical_end(ins, layout, body, test, debug).unwrap_or(exit);
    ensure!(
        end > body && end < ins.len(),
        "missing physical iterator end"
    );
    // Collect immediate children only. Grandchildren have already been
    // verified and contracted by their own parent.
    let mut children = Vec::new();
    let mut after = at;
    for child in later.iter().rev().take_while(|l| l.head < end) {
        if child.head >= after {
            ensure!(
                child.head >= body && child.end <= end,
                "overlapping iterator headers"
            );
            children.push(child);
            after = child.end;
        }
    }
    // Async normalization preserves PCs with nops. O2 may also spill
    // the pending exception into a second local around the close call.
    let detached_backedge = !debug
        && ins
            .get(end.wrapping_sub(1))
            .is_some_and(|i| i.name == "jmp" && jump_target(i).ok() == Some(ins[test].offset));
    let end_of_close = end - usize::from(detached_backedge);
    let (back, close_indices) = if debug {
        (
            end.checked_sub(30).context("invalid loop length")?,
            [
                0, 1, 2, 3, 4, 11, 12, 13, 15, 16, 17, 18, 19, 21, 23, 24, 27, 28,
            ],
        )
    } else {
        let mut pos = end_of_close;
        let mut positions = [0; CLOSE.len()];
        for slot in (1..positions.len()).rev() {
            // Some optimizers remove every store of the debug completion
            // record but retain its three constant loads. The next LDA
            // overwrites ACC before any read. No other opcode is skipped.
            if slot == 4
                && let Some(start) = pos.checked_sub(3)
                && ins[start..pos].iter().map(|i| i.name.as_str()).eq([
                    "ldtrue",
                    "ldundefined",
                    "ldhole",
                ])
            {
                pos = start;
            }
            loop {
                pos = pos.checked_sub(1).context("truncated IteratorClose")?;
                if slot == 12 && ins[pos].name == "jmp" && ins[positions[13]].name == "jmp" {
                    // A diamond of proven-dead exception snapshots. Both
                    // sides must arrive at the very same rethrow.
                    let skip = &ins[positions[13]];
                    ensure!(
                        jump_target(&ins[pos])? > skip.offset
                            && (skip.offset + skip.size..=ins[positions[14]].offset)
                                .contains(&jump_target(skip)?),
                        "invalid close snapshot join"
                    );
                    positions[13] = pos;
                    continue;
                }
                if !matches!(ins[pos].name.as_str(), "nop" | "mov") {
                    break;
                }
            }
            positions[slot] = pos;
        }
        let back = pos.checked_sub(1).context("truncated iterator body")?;
        for p in &mut positions[1..] {
            *p -= back;
        }
        (back, positions)
    };
    ensure!(back > body, "invalid loop length");
    let footer = &ins[back..end];
    let f = close_indices.map(|i| &footer[i]);
    ensure!(
        f[1..]
            .iter()
            .map(|i| i.name.as_str())
            .eq(CLOSE[1..].iter().copied())
            && (f[0].name == "jmp" || (!debug && is_exit(&f[0].name))),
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
    let saved_iterator = f[5].operand(0)?;
    let saved_done = f[2].operand(0)?;
    let aliases = (iterator, done) != (saved_iterator, saved_done);
    let scratch = [iterator, next, done, step];
    let local = |r: i64| (0..i64::from(code.num_vregs)).contains(&r);
    ensure!(
        scratch.into_iter().all(local)
            && local(item)
            && ![iterator, next, done].contains(&item)
            && local(error)
            && local(close)
            && BTreeSet::from(scratch).len() == 4
            && error != saved_iterator
            && error != saved_done
            && error != close
            && close != saved_iterator,
        "invalid iterator scratch alias"
    );
    ensure!(
        h[6].operand(0)? == next
            && h[7].operand(1)? == iterator
            && h[9].operand(0)? == step
            && h[13].operand(0)? == step
            && (!aliases || !debug)
            && (debug || f[9].operand(1)? == close)
            && f[11].operand(0)? == close
            && f[12].operand(1)? == saved_iterator
            && f[14].operand(0)? == error
            && f[16].operand(0)? == error,
        "iterator register mismatch"
    );
    let mut close_start = back + close_indices[5];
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
                && jump_target(f[0])? == footer[29].offset
                && jump_target(&footer[29])? == ins[test].offset,
            "unverified iterator completion record"
        );
        (&footer[29], &footer[22])
    } else {
        close_start = back + close_indices[4] + 1;
        if ins[close_start].name == "ldtrue" {
            close_start += 3;
        }
        let spill = verify_spills(footer, &close_indices, error, saved_iterator, close, code)?;
        let split = footer[close_indices[13] + 1..close_indices[14]]
            .iter()
            .filter(|i| i.name == "jmp")
            .count();
        ensure!(
            split <= 1 && (split == 0 || !spill),
            "unverified split close restore"
        );
        let error_path = if spill || split != 0 {
            close_indices[13] + 1
        } else {
            first_nop(footer, close_indices[14])
        };
        // A return at the end of the body can share the detached
        // continue target with earlier branches. Keep that terminal arm
        // inside the body so the inline completion is still mandatory.
        // Likewise a final break jumps to the exit, while an earlier
        // continue still uses the detached latch. Validate both edges
        // below; only a jump to the latch itself is a normal backedge.
        let latch =
            if detached_backedge && f[0].name == "jmp" && jump_target(f[0])? == ins[end - 1].offset
            {
                &ins[end - 1]
            } else {
                f[0]
            };
        (latch, &footer[error_path])
    };
    let mut continue_pcs = BTreeSet::from([ins[test].offset]);
    if detached_backedge || debug {
        continue_pcs.insert(ins[end - 1].offset);
    }
    continue_pcs.extend(latches.iter().map(|&pos| ins[pos].offset));
    let handler = back + 1;
    // Optimized nested loops can jump from inner done straight to
    // the outer test. The last jump before the outer handler then
    // belongs to the inner loop and is not another outer continue.
    let shared_latch = children.last().is_some_and(|c| {
        c.end == handler
            && c.exit == test
            && f[0].name == "jmp"
            && jump_target(f[0]).ok() == Some(ins[c.test].offset)
    });
    let normal_back =
        shared_latch || (backedge.name == "jmp" && continue_pcs.contains(&jump_target(backedge)?));
    let body_cycle = !debug
        && !normal_back
        && f[0].name == "jmp"
        && (ins[body].offset..f[0].offset).contains(&jump_target(f[0])?);
    let body_end = if normal_back && !shared_latch {
        back
    } else {
        handler
    };
    for child in &children {
        ensure!(
            child.end <= body_end
                && child.completions.iter().all(|c| c.exit == Exit::Break)
                && (continue_pcs.contains(&ins[child.exit].offset)
                    || (child.end..=body_end).contains(&child.exit) && child.exit != handler),
            "overlapping iterator or nonlocal nested exit"
        );
    }
    let child_owns = |r: &crate::exception::Region| {
        later
            .iter()
            .any(|l| (body..body_end).contains(&l.head) && l.owns(r, ins))
    };
    ensure!(
        (normal_back
            || body_cycle
            || (!debug && (is_exit(&f[0].name) || jump_target(f[0])? == exit_pc)))
            && jump_target(f[4])? == footer[first_nop(footer, close_indices[16])].offset
            && jump_target(f[10])? == footer[first_nop(footer, close_indices[16])].offset
            && (footer[first_nop(footer, close_indices[14])].offset..=f[14].offset)
                .contains(&jump_target(f[13])?),
        "invalid iterator backedge or rethrow"
    );
    let exact = |start: u32, end: u32, handler: u32| {
        layout
            .regions
            .iter()
            .any(|r| r.start == start && r.end == end && r.handler == handler)
    };
    ensure!(
        exact(
            ins[body].offset,
            if is_exit(&f[0].name) {
                f[1].offset
            } else {
                f[0].offset
            },
            f[1].offset
        ) && exact(ins[close_start].offset, f[13].offset, close_handler.offset),
        "IteratorClose requires separate body and close handlers"
    );
    ensure!(
        [f[6], f[12]]
            .iter()
            .all(|i| layout.dispatch(i.offset) == Dispatch::Handler(close_handler.offset)),
        "IteratorClose lookup or call bypasses its handler"
    );
    let limit = i64::from(code.num_vregs) + i64::from(code.num_args);
    let completions = Protocol {
        code,
        ins,
        layout,
        iterator,
        done,
        saved_iterator,
        saved_done,
        handler,
        exit,
    }
    .verify(body, body_end, &key, &child_owns, &children)?;
    ensure!(
        normal_back
            || body_cycle
            || f[0].name == "throw"
            || completions.last().is_some_and(|c| c.end == body_end),
        "unverified iterator body exit"
    );
    let protected = ExceptionLayout {
        regions: layout
            .regions
            .iter()
            .filter(|r| {
                ins[body].offset <= r.start
                    && r.end <= ins[body_end].offset
                    && ins[body].offset <= r.handler
                    && r.handler <= ins[body_end].offset
                    && r.handler != f[1].offset
                    && !completions.iter().any(|c| c.close_pc == r.start)
                    && !child_owns(r)
            })
            .cloned()
            .collect(),
    };
    ensure!(
        protected.regions.is_empty()
            || (latches.is_empty()
                && completions
                    .iter()
                    .all(|c| protected
                        .regions
                        .iter()
                        .all(
                            |r| (r.end <= ins[c.start].offset || r.start >= ins[c.end].offset)
                                && (r.handler <= ins[c.start].offset
                                    || r.handler >= ins[c.end].offset)
                        ))),
        "unsupported mixed iterator body completions"
    );
    ensure!(
        !body_cycle || (completions.is_empty() && children.is_empty() && latches.is_empty()),
        "unverified cyclic iterator completion"
    );
    for child in &children {
        ensure!(
            completions
                .iter()
                .all(|c| c.end <= child.head || c.start >= child.end),
            "overlapping iterator and inline close"
        );
        let start = ins[child.head].offset;
        let stop = ins[child.end].offset;
        // A detached latch after the final rethrow is a nonthrowing
        // jump. A surrounding cleanup may end immediately before it.
        let throw_end = ins[child.last_throw].offset + ins[child.last_throw].size;
        ensure!(
            protected.regions.iter().all(|r| (r.end <= start
                || r.start >= stop
                || (r.start <= start && r.end >= throw_end))
                && (r.handler <= start || r.handler >= stop)),
            "partially protected nested iterator"
        );
    }
    let user_end = body_end;
    let mut private = BTreeSet::from([iterator, next, done]);
    if item != step {
        private.insert(step);
    }
    let user_start = body;
    let mut hidden = BTreeSet::new();
    if aliases {
        ensure!(
            local(saved_iterator)
                && local(saved_done)
                && saved_iterator != saved_done
                && [saved_iterator, saved_done]
                    .iter()
                    // After step.value the result object is dead. O2 can
                    // reuse that slot for an exception snapshot when the
                    // item lives in a separate loop-carried register.
                    .all(|r| ![iterator, next, done, item].contains(r)),
            "invalid iterator handler snapshot registers"
        );
        let mut saved = BTreeSet::new();
        for (pos, i) in ins.iter().enumerate().take(user_end).skip(body) {
            if i.name == "nop" {
                continue;
            }
            if i.name == "mov"
                && [(saved_iterator, iterator), (saved_done, done)]
                    .contains(&(i.operand(0)?, i.operand(1)?))
            {
                hidden.insert(pos);
                saved.insert(i.operand(0)?);
            } else if i.name != "mov" {
                break;
            }
            // Nonthrowing user snapshot copies may be interleaved with
            // these stores. Their sources and destinations are checked
            // against every private register by the normal body proof.
        }
        ensure!(saved.len() == 2, "unproven iterator handler snapshots");
        private.extend([saved_iterator, saved_done]);
    }
    // O2 may constant-fold every close test, then reuse the original
    // done slot for public values on paths that never continue. The
    // exceptional close must still have its own immutable snapshot.
    let reuse_done = aliases
        && children.is_empty()
        && !completions.is_empty()
        && completions.iter().all(|c| ins[c.start].name == "ldfalse");
    let mut visible_copies = BTreeSet::new();
    for pos in setup
        .clone()
        .chain(at + head_indices[12] + 1..at + head_indices[13])
    {
        let i = &ins[pos];
        if i.name == "mov" {
            let dest = i.operand(0)?;
            let src = i.operand(1)?;
            ensure!(
                local(dest)
                    && local(src)
                    && !private.contains(&dest)
                    && !private.contains(&src)
                    && (!setup.contains(&pos) || (dest != step && src != step)),
                "iterator state escapes through an update copy"
            );
            visible_copies.insert(i.offset);
        }
    }
    for c in &completions {
        if let Exit::Return(Some(r)) = c.exit {
            ensure!(
                r == next || !private.contains(&r),
                "iterator scratch returned"
            );
        }
        ensure!(
            c.copies
                .iter()
                .all(|copy| !private.contains(&copy.dest) && !private.contains(&copy.source)),
            "iterator break result exposes private register"
        );
        hidden.extend(c.start..c.end);
    }
    for (index, i) in ins.iter().enumerate() {
        if hidden.contains(&index) {
            continue;
        }
        if (user_start..user_end).contains(&index) {
            // A repeated snapshot is redundant: the source registers
            // cannot change anywhere along a continuing body path.
            if aliases
                && i.name == "mov"
                && [(saved_iterator, iterator), (saved_done, done)]
                    .contains(&(i.operand(0)?, i.operand(1)?))
            {
                hidden.insert(index);
                continue;
            }
            for &r in private
                .iter()
                .filter(|&&r| !(r == next && children.is_empty() || r == done && reuse_done))
            {
                ensure!(
                    !writes_register(i, r) && !reads_register(i, r, limit)?,
                    "iterator state escapes loop body"
                );
            }
            if children.iter().any(|c| (c.head..c.end).contains(&index))
                || patterns.iter().any(|p| (p.head..p.end).contains(&index))
                || (body_cycle && index == back)
            {
                continue;
            }
            let expected = match protected.dispatch(i.offset) {
                Dispatch::Propagate => Dispatch::Handler(f[1].offset),
                local => local,
            };
            ensure!(
                (!is_exit(&i.name) || i.name == "throw") && layout.dispatch(i.offset) == expected,
                "abrupt or protected loop body"
            );
            if is_jump(&i.name) {
                let target = jump_target(i)?;
                ensure!(
                    continue_pcs.contains(&target)
                        || (normal_back && target == f[0].offset)
                        || ((target > i.offset
                            || (target >= ins[body].offset && completions.is_empty()))
                            && target < ins[user_end].offset
                            && completions
                                .iter()
                                .all(|c| target <= ins[c.start].offset
                                    || target >= ins[c.end].offset)),
                    "branch escapes iterator body or enters private completion"
                );
            }
        } else if !(at..end).contains(&index) && is_jump(&i.name) {
            let target = jump_target(i)?;
            ensure!(
                target <= h[0].offset || target >= ins[end].offset,
                "external branch into iterator protocol"
            );
        }
    }
    // The original next method must still be available at each continue.
    // On abrupt paths the allocator can reuse its slot as a normal local.
    let exits: BTreeMap<_, _> = completions
        .iter()
        .map(|c| (ins[c.start].offset, c.exit))
        .collect();
    if children.is_empty() {
        for register in std::iter::once(next).chain(reuse_done.then_some(done)) {
            verify_private_lifetime(
                &ins[user_start..user_end],
                &protected,
                register,
                &continue_pcs,
                normal_back.then_some(f[0].offset),
                &exits,
                limit,
                if register == done {
                    Some(saved_done)
                } else {
                    None
                },
            )?;
        }
    } else {
        ensure!(
            !exits.values().any(|e| *e == Exit::Return(Some(next))),
            "nested iterator returns next"
        );
    }
    // When .done is true, step is the final result object. Neither it nor
    // the compiler's iterator record is exposed by a native for-of statement.
    for r in private.into_iter().chain([step]) {
        ensure!(
            dead_before_read(ins, layout, exit_pc, r, None, limit)?,
            "observable iterator scratch on exit"
        );
    }
    Ok(Loop {
        head: at,
        body,
        back: body_end,
        exit,
        end,
        item,
        test,
        setup,
        latches,
        close: close_start,
        handler,
        last_throw: back + close_indices[17],
        first_throw: back + close_indices[15],
        close_handler: close_handler.offset,
        condition_pc: h[12].offset,
        value_pc: h[14].offset,
        store_pc: h[15].offset,
        offsets: header
            .iter()
            .filter(|i| !visible_copies.contains(&i.offset))
            .chain(hidden.into_iter().map(|pos| &ins[pos]))
            .chain(&ins[user_end..end])
            .map(|i| i.offset)
            .collect(),
        completions,
        protected,
    })
}

/// The body has two distinguished boundaries. A monotone bitset
/// join distinguishes private state from a normal register value. A
/// continuing path must preserve the private binding on every predecessor.
#[allow(clippy::too_many_arguments)]
fn verify_private_lifetime(
    body: &[Instruction],
    protected: &ExceptionLayout,
    register: i64,
    continues: &BTreeSet<u32>,
    back: Option<u32>,
    completions: &BTreeMap<u32, Exit>,
    limit: i64,
    snapshot: Option<i64>,
) -> Result<()> {
    const PRIVATE: u8 = 1;
    const LOCAL: u8 = 2;
    let mut incoming = vec![0; body.len() + 1];
    incoming[0] = PRIVATE;
    let mut work =
        crate::flow::WorkList::new(body.len() + 1, 2 * (body.len() + 1), "iterator register");
    work.push(0);
    while let Some(pos) = work.pop()? {
        let Some(i) = body.get(pos) else {
            continue;
        };
        let mut state = incoming[pos];
        if state == 0 {
            continue;
        }
        if let Some(exit) = completions.get(&i.offset) {
            ensure!(
                *exit != Exit::Return(Some(register)) || state == LOCAL,
                "unproven private register at return"
            );
            continue;
        }
        if reads_register(i, register, limit)? {
            if i.name == "mov" && snapshot == Some(i.operand(0)?) {
                ensure!(state == PRIVATE, "iterator snapshot after local reuse");
            } else {
                ensure!(state == LOCAL, "iterator state escapes loop body");
            }
        }
        let mut send = |to: usize, value: u8| {
            if incoming[to] & value != value {
                incoming[to] |= value;
                work.push(to);
            }
        };
        // The handler observes the state before a throwing operation.
        // Reuse is allowed on a rethrow path, never on a continuation.
        if crate::effects::effect(i) != crate::effects::Effect::Pure
            && let Dispatch::Handler(pc) = protected.dispatch(i.offset)
        {
            if Some(pc) == back {
                ensure!(
                    state == PRIVATE,
                    "overwritten iterator register on catch continuation"
                );
            } else {
                let to = body
                    .binary_search_by_key(&pc, |j| j.offset)
                    .ok()
                    .context("iterator catch boundary")?;
                send(to, state);
            }
        }
        if writes_register(i, register) {
            state = LOCAL;
        }
        if is_jump(&i.name) {
            let target = jump_target(i)?;
            if continues.contains(&target) || Some(target) == back {
                ensure!(
                    state == PRIVATE,
                    "overwritten iterator register on backedge"
                );
            } else {
                let to = body
                    .binary_search_by_key(&target, |j| j.offset)
                    .ok()
                    .context("iterator branch boundary")?;
                send(to, state);
            }
        }
        if i.name != "jmp" && !is_exit(&i.name) {
            send(pos + 1, state);
        }
    }
    let state = incoming[body.len()];
    ensure!(state & LOCAL == 0, "unverified iterator register lifetime");
    Ok(())
}

// A break may leave a protected region through a chain of forward
// transfers. No branch may observe ACC before its first overwrite.
fn discards_accumulator(ins: &[Instruction], mut pos: usize) -> bool {
    use crate::isa::AccEffect;
    while let Some(i) = ins.get(pos) {
        if i.name == "jmp" {
            let Ok(pc) = jump_target(i) else {
                return false;
            };
            if pc <= i.offset {
                return false;
            }
            let Ok(target) = ins.binary_search_by_key(&pc, |i| i.offset) else {
                return false;
            };
            pos = target;
        } else if i.acc != AccEffect::None || is_jump(&i.name) || is_exit(&i.name) {
            return i.acc == AccEffect::Write || i.name == "returnundefined";
        } else {
            pos += 1;
        }
    }
    false
}

fn first_nop(ins: &[Instruction], mut pos: usize) -> usize {
    while pos > 0 && ins[pos - 1].name == "nop" {
        pos -= 1;
    }
    pos
}

/// Verify the optimizer's extra exception snapshot across the getter and
/// close call. The only restoring edge is its own catch, which must see the
/// original exception even if the getter itself failed.
fn verify_spills(
    footer: &[Instruction],
    positions: &[usize; 18],
    error: i64,
    iterator: i64,
    method: i64,
    code: &Code,
) -> Result<bool> {
    let mut saved = None;
    let mut restored = false;
    for (pos, i) in footer.iter().enumerate().filter(|(_, i)| i.name == "mov") {
        let (dest, src) = (i.operand(0)?, i.operand(1)?);
        if (positions[4] + 1..positions[12]).contains(&pos) {
            ensure!(
                src == error
                    && (0..i64::from(code.num_vregs)).contains(&dest)
                    && ![iterator, error, method].contains(&dest)
                    && (saved == Some(dest) || (saved.is_none() && pos < positions[6])),
                "invalid exception snapshot in iterator close"
            );
            saved = Some(dest);
        } else {
            ensure!(
                !restored
                    && (positions[13] + 1..positions[14]).contains(&pos)
                    && dest == error
                    && saved == Some(src),
                "invalid iterator close exception restore"
            );
            restored = true;
        }
    }
    ensure!(
        saved.is_some() == restored,
        "incomplete iterator close exception snapshot"
    );
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exception::ExceptionLayout;
    use crate::isa::{Isa, OperandKind};

    fn load(rel: &str, suffix: &str) -> (Abc, usize) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(rel);
        let abc = Abc::parse(std::fs::read(path).unwrap()).unwrap();
        let index = abc
            .methods
            .iter()
            .position(|m| m.name.ends_with(suffix))
            .unwrap();
        (abc, index)
    }

    fn return_lookup(abc: &Abc, method: &Method, ins: &[Instruction]) -> Instruction {
        ins.iter()
            .find(|i| {
                i.name == "ldobjbyname"
                    && i.operands.iter().any(|o| {
                        o.kind == OperandKind::StringId
                            && abc
                                .string(abc.resolve_id(method, o.value as u32).unwrap())
                                .is_ok_and(|s| s == "return")
                    })
            })
            .expect("fixture has a return lookup")
            .clone()
    }

    fn replace_slot(ins: &[Instruction], offset: u32, template: &Instruction) -> Vec<Instruction> {
        let mut out = ins.to_vec();
        let slot = out.iter_mut().find(|i| i.offset == offset).unwrap();
        let (pc, size) = (slot.offset, slot.size);
        *slot = template.clone();
        slot.offset = pc;
        slot.size = size;
        out
    }

    #[test]
    fn positive_control_recovers_verified_inline_completions_and_hides_offsets() {
        let isa = Isa::load().unwrap();
        for (file, method, expected_count) in [
            ("iterator-exit/o0.abc", "#first", 1),
            ("iterator-exit/o2.abc", "#first", 1),
            ("iterator-exit/o2.abc", "#leave", 1),
            ("iterator-multi/o2.abc", "#choose", 2),
        ] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(file);
            let abc = Abc::parse(std::fs::read(path).unwrap()).unwrap();
            let m = abc
                .methods
                .iter()
                .find(|m| m.name.ends_with(method))
                .unwrap();
            let code = m.code.as_ref().unwrap();
            let raw = code.decode(&isa).unwrap();
            let checked = ExceptionLayout::checked(code, &raw).unwrap();
            let it = Iterations::verify(&abc, m, code, &checked.instructions, &checked.layout)
                .expect("genuine inline close fixture verifies");
            let l = &it.loops[0];
            assert_eq!(l.completions.len(), expected_count, "{file} {method}");
            for c in &l.completions {
                for pos in c.start..c.end {
                    let pc = checked.instructions[pos].offset;
                    assert!(
                        it.contains(pc),
                        "verified completion pc {pc:#x} must be elided"
                    );
                }
            }
        }
        // Positive control on break exit kind as well.
        let (abc, index) = load("iterator-exit/o2.abc", "#leave");
        let m = &abc.methods[index];
        let code = m.code.as_ref().unwrap();
        let ins = code.decode(&isa).unwrap();
        let checked = ExceptionLayout::checked(code, &ins).unwrap();
        let it = Iterations::verify(&abc, m, code, &checked.instructions, &checked.layout).unwrap();
        assert!(
            it.loops[0]
                .completions
                .iter()
                .any(|c| c.exit == Exit::Break)
        );
    }

    #[test]
    fn user_return_property_catch_is_skipped_and_left_to_protected_lowering() {
        let (abc, index) = load("iterator-protected/o0.abc", "#within");
        let m = &abc.methods[index];
        let code = m.code.as_ref().unwrap();
        let isa = Isa::load().unwrap();
        let raw = code.decode(&isa).unwrap();
        let checked = ExceptionLayout::checked(code, &raw).unwrap();
        let base_ins = checked.instructions.into_owned();
        let base = Iterations::verify(&abc, m, code, &base_ins, &checked.layout).unwrap();
        let l = &base.loops[0];
        let body_pc = base_ins[l.body].offset;
        let body_end_pc = base_ins[l.back].offset;
        let pr = l
            .protected
            .regions
            .iter()
            .find(|r| r.start > body_pc && r.end < body_end_pc)
            .expect("user catch protected region inside loop body")
            .clone();
        let slot = base_ins
            .iter()
            .find(|i| i.offset > pr.start && i.offset < pr.end && i.name == "lda")
            .map(|i| i.offset)
            .unwrap();
        let template = return_lookup(&abc, m, &raw);
        let ins = replace_slot(&base_ins, slot, &template);

        let it = Iterations::verify(&abc, m, code, &ins, &checked.layout)
            .expect("user .return access in protected catch must not fail Iterations::verify");
        assert_eq!(it.loops.len(), base.loops.len());
        let got = &it.loops[0];
        assert!(
            got.completions.is_empty(),
            "must claim 0 inline completions"
        );
        assert!(got.completions.iter().all(|c| c.close_pc != pr.start));
        for i in &ins {
            if (pr.start..pr.end).contains(&i.offset) {
                assert!(
                    !it.contains(i.offset),
                    "unaccepted pc {:#x} hidden",
                    i.offset
                );
                assert!(got.offsets.binary_search(&i.offset).is_err());
            }
        }
        // The candidate's own handler is retained as a protected user catch,
        // not dropped from handler ownership or left in outer dispatch.
        assert!(
            got.protected
                .regions
                .iter()
                .any(|r| r.start == pr.start && r.end == pr.end && r.handler == pr.handler)
        );
        assert!(
            !it.outer
                .regions
                .iter()
                .any(|r| { r.start == pr.start && r.end == pr.end && r.handler == pr.handler })
        );
    }

    #[test]
    fn mixed_genuine_inline_close_and_invalid_return_candidate() {
        let isa = Isa::load().unwrap();
        for (file, suffix, slot_pc) in [
            ("iterator-handler-exit/o0.abc", "#after", 0x50u32),
            ("iterator-handler-exit/o0.abc", "#before", 0xaa),
            ("iterator-handler-exit/o2.abc", "#before", 0x8b),
        ] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(file);
            let abc = Abc::parse(std::fs::read(path).unwrap()).unwrap();
            let m = abc
                .methods
                .iter()
                .find(|m| m.name.ends_with(suffix))
                .unwrap();
            let code = m.code.as_ref().unwrap();
            let raw = code.decode(&isa).unwrap();
            let checked = ExceptionLayout::checked(code, &raw).unwrap();
            let base_ins = checked.instructions.clone().into_owned();
            let base = Iterations::verify(&abc, m, code, &base_ins, &checked.layout).unwrap();
            let base_l = &base.loops[0];
            assert!(!base_l.completions.is_empty());
            let pr = base_l
                .protected
                .regions
                .iter()
                .find(|r| slot_pc >= r.start && slot_pc < r.end)
                .expect("slot lies in a protected user region")
                .clone();
            let body_pc = base_ins[base_l.body].offset;
            let body_end_pc = base_ins[base_l.back].offset;
            assert!(pr.start > body_pc && pr.end < body_end_pc);

            let template = return_lookup(&abc, m, &raw);
            let ins = replace_slot(&base_ins, slot_pc, &template);
            let key = |i: &Instruction| -> Result<String> {
                let o = i
                    .operands
                    .iter()
                    .find(|o| o.kind == OperandKind::StringId)
                    .context("string operand")?;
                abc.string(abc.resolve_id(m, u32::try_from(o.value)?)?)
            };
            // Sanity: the new lookup really sits inside `pr` with key "return".
            assert_eq!(
                key(&ins[ins.binary_search_by_key(&slot_pc, |i| i.offset).unwrap()]).unwrap(),
                "return"
            );

            let it = Iterations::verify(&abc, m, code, &ins, &checked.layout)
                .expect("valid inline close plus non-inline .return candidate must verify");
            let l = &it.loops[0];
            // Genuine inline close still recovered identically.
            assert_eq!(
                l.completions.len(),
                base_l.completions.len(),
                "{file} {suffix}"
            );
            for (got, base_c) in l.completions.iter().zip(&base_l.completions) {
                assert_eq!(got.close_pc, base_c.close_pc);
                assert_eq!(got.start, base_c.start);
                assert_eq!(got.end, base_c.end);
                assert_eq!(got.exit, base_c.exit);
            }
            // Invalid candidate claimed nothing, and stays unhidden.
            assert!(l.completions.iter().all(|c| c.close_pc != pr.start));
            for i in &ins {
                if (pr.start..pr.end).contains(&i.offset) {
                    assert!(
                        !it.contains(i.offset),
                        "candidate instruction {:#x} hidden",
                        i.offset
                    );
                    assert!(l.offsets.binary_search(&i.offset).is_err());
                }
            }
            // And the user catch stays protected for structured lowering.
            assert!(
                l.protected
                    .regions
                    .iter()
                    .any(|r| r.start == pr.start && r.end == pr.end && r.handler == pr.handler)
            );
        }
    }
}
