//! Discover structural bounds before proving an iterator. An enclosing
//! frame supplies the expected register identities for nested returns.
//! Every discovered shape must still pass the full protocol verifier.
use super::{ExceptionLayout, Instruction, is_exit, jump_target};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Frame {
    pub iterator: i64,
    pub done: i64,
    pub saved_iterator: i64,
    pub saved_done: i64,
    pub handler: usize,
}

pub(super) struct Shape {
    pub at: usize,
    pub body: usize,
    pub back: usize,
    pub test: usize,
    pub end: usize,
    pub exit: usize,
    pub debug: bool,
    pub detached_backedge: bool,
    pub setup: std::ops::Range<usize>,
    pub latches: Vec<usize>,
    pub head_indices: [usize; 15],
    pub item_store: Option<usize>,
    pub close_indices: [usize; 18],
}

impl Shape {
    pub fn frame(&self, ins: &[Instruction]) -> Result<Frame> {
        Ok(Frame {
            iterator: ins[self.at + self.head_indices[1]].operand(0)?,
            done: ins[self.at + self.head_indices[5]].operand(0)?,
            saved_iterator: ins[self.back + self.close_indices[5]].operand(0)?,
            saved_done: ins[self.back + self.close_indices[2]].operand(0)?,
            handler: self.back + 1,
        })
    }

    pub fn discover(ins: &[Instruction], layout: &ExceptionLayout, at: usize) -> Result<Self> {
        const HEAD: [&str; 15] = [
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
            "istrue",
            "jnez",
            "lda",
            "ldobjbyname",
        ];
        const CLOSE: [&str; 18] = [
            "jmp",
            "sta",
            "lda",
            "istrue",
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
                ins.get(idx).is_some_and(|i| super::protocol_op(i) == op),
                "unverified iterator header"
            );
            head_indices[n] = idx - at;
            idx += 1;
        }
        // An unused loop binding can lose its STA at O2. The value
        // getter is still mandatory and precedes the protected body. Use
        // the exact handler boundary so no user operation can be skipped.
        let item_store = if !debug
            && ins.get(idx).is_some_and(|i| {
                i.name != "sta" && layout.regions.iter().any(|r| r.start == i.offset)
            }) {
            None
        } else {
            if !debug {
                while ins.get(idx).is_some_and(|i| i.name == "nop") {
                    idx += 1;
                }
            }
            ensure!(
                ins.get(idx).is_some_and(|i| i.name == "sta"),
                "unverified iterator header"
            );
            idx += 1;
            Some(idx - 1)
        };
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
                .map(|i| super::protocol_op(i))
                .eq(CLOSE[1..].iter().copied())
                && (f[0].name == "jmp" || (!debug && is_exit(&f[0].name))),
            "unverified IteratorClose"
        );

        Ok(Self {
            at,
            body,
            back,
            test,
            end,
            exit,
            debug,
            detached_backedge,
            setup,
            latches,
            head_indices,
            item_store,
            close_indices,
        })
    }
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
            let mut at = close_range(ins, r.handler)?.end;
            let latch = ins.get(at)?;
            if latch.name == "jmp" && jump_target(latch).ok() == Some(ins[test].offset) {
                at += 1;
            } else if debug {
                return None;
            }
            Some(at)
        })
}

/// Bound a potential exceptional iterator footer by its saved exception,
/// done test and final rethrow. The iterator pass must still verify every
/// throw origin, close operation and register before emitting for-of.
pub(crate) fn close_range(ins: &[Instruction], handler: u32) -> Option<std::ops::Range<usize>> {
    let mut at = ins.binary_search_by_key(&handler, |i| i.offset).ok()?;
    let start = at;
    let mut consume = |name: &str| {
        while matches!(ins.get(at)?.name.as_str(), "nop" | "mov") {
            at += 1;
        }
        let op = ins.get(at)?;
        at += 1;
        (super::protocol_op(op) == name).then_some(op)
    };
    consume("sta")?;
    consume("lda")?;
    consume("istrue")?;
    let last = jump_target(consume("jnez")?).ok()?;
    if last <= handler {
        return None;
    }
    at = ins.binary_search_by_key(&last, |i| i.offset).ok()?;
    while matches!(ins.get(at)?.name.as_str(), "nop" | "mov") {
        at += 1;
    }
    if ins.get(at)?.name != "lda" || ins.get(at + 1)?.name != "throw" {
        return None;
    }
    at += 2;
    Some(start..at)
}
