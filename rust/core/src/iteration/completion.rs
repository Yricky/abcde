//! Verify the inlined IteratorClose emitted before a return or break.
//! O0 saves a completion record. O2 reuses dead registers and may propagate
//! the initial done flag as a constant. Interpret only private copies, tests,
//! the return lookup/call and the completion checks. All other operations
//! remain user instructions and cannot be swallowed by the protocol.
use super::{Code, Dispatch, ExceptionLayout, Frame, Instruction, is_jump, jump_target};
use crate::flow::dead_before_read;
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Exit {
    Return(Option<i64>),
    Break,
}

pub(crate) struct Completion {
    pub start: usize,
    pub end: usize,
    pub close_pc: u32,
    additional_closes: Vec<u32>,
    pub(super) parents: Vec<Frame>,
    pub exit: Exit,
    pub copies: Vec<ResultCopy>,
}

impl Completion {
    pub(super) fn owns(&self, region: &crate::exception::Region) -> bool {
        self.close_pc == region.start || self.additional_closes.contains(&region.start)
    }

    pub(super) fn proves_handler_input(
        &self,
        pc: u32,
        reg: i64,
        handler: u32,
        ins: &[Instruction],
    ) -> bool {
        (ins[self.start].offset..ins[self.end].offset).contains(&pc)
            && self
                .parents
                .first()
                .is_some_and(|f| ins[f.handler].offset == handler)
            && self
                .parents
                .iter()
                .any(|f| reg == f.saved_done || reg == f.saved_iterator)
    }
}

/// A live value selected identically on every successful close path.
/// Stored before native break only when invisible to every outer catch.
pub(crate) struct ResultCopy {
    pub dest: i64,
    pub source: i64,
    pub pc: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Input(i64),
    Iterator(usize),
    Bool(bool),
    Undefined,
    Hole,
    Method(usize),
    Object(usize),
    Primitive(usize),
    Error,
    TypeError,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Absent,
    GetterThrows,
    CallThrows,
    ReturnsObject,
    ReturnsPrimitive,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Return(Value),
    Break,
    Throw(Value),
}

pub(super) struct Protocol<'a> {
    pub code: &'a Code,
    pub ins: &'a [Instruction],
    pub layout: &'a ExceptionLayout,
    pub frame: Frame,
    pub parents: &'a [Frame],
    pub exit: usize,
}

/// Marker distinguishing hard abstract-interpretation step budget exhaustion
/// from a candidate simply not matching the inline-close protocol.
#[derive(Debug)]
struct CloseBudget;

impl std::fmt::Display for CloseBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("inline close analysis step budget exhausted")
    }
}

impl std::error::Error for CloseBudget {}

struct State {
    registers: BTreeMap<i64, Value>,
    acc: Option<Value>,
    last_store: BTreeMap<i64, u32>,
}

impl State {
    fn get(&self, register: i64) -> Value {
        self.registers
            .get(&register)
            .copied()
            .unwrap_or(Value::Input(register))
    }

    fn acc(&self) -> Result<Value> {
        self.acc.context("close reads incoming accumulator")
    }
}

impl Protocol<'_> {
    // O2 sometimes schedules moves for the absent-method path after
    // the rethrows. Only follow nonthrowing copies to this exact exit.
    fn detached(&self, pc: u32) -> bool {
        let mut next = pc;
        for _ in 0..32 {
            if next == self.ins[self.exit].offset {
                return true;
            }
            if next <= self.ins[self.frame.handler].offset || next > self.ins[self.exit].offset {
                return false;
            }
            let Ok(pos) = self.ins.binary_search_by_key(&next, |i| i.offset) else {
                return false;
            };
            let i = &self.ins[pos];
            match i.name.as_str() {
                "mov" | "nop" => next = i.offset + i.size,
                "jmp" => match jump_target(i) {
                    Ok(target) if target > next => next = target,
                    _ => return false,
                },
                _ => return false,
            }
        }
        false
    }

    fn run(
        &self,
        range: std::ops::Range<usize>,
        scenarios: &[Scenario],
        visited: &mut BTreeSet<usize>,
        writes: &mut BTreeSet<i64>,
    ) -> Result<(Outcome, State)> {
        use Value::*;
        let mut state = State {
            registers: BTreeMap::new(),
            acc: None,
            last_store: BTreeMap::new(),
        };
        let frames = || std::iter::once(&self.frame).chain(self.parents);
        for (n, frame) in frames().enumerate() {
            for (register, value) in [
                (frame.iterator, Iterator(n)),
                (frame.saved_iterator, Iterator(n)),
                (frame.done, Bool(false)),
                (frame.saved_done, Bool(false)),
            ] {
                ensure!(
                    state
                        .registers
                        .insert(register, value)
                        .is_none_or(|v| v == value),
                    "conflicting nested iterator bindings"
                );
            }
        }
        // A folded done test can free the original register. Its value
        // cannot drive a private branch or be assumed false at this point.
        if self.frame.done != self.frame.saved_done
            && self
                .ins
                .get(range.start)
                .is_some_and(|i| i.name == "ldfalse")
        {
            state.registers.remove(&self.frame.done);
        }
        let mut depth = 0;
        let mut lookup = false;
        let mut called = false;
        let mut failed = false;
        let mut pos = range.start;
        let mut budget = range.len() + 32;
        let result = loop {
            if pos == self.exit {
                break Outcome::Break;
            }
            if budget == 0 {
                return Err(CloseBudget.into());
            }
            ensure!(
                range.contains(&pos) || self.ins.get(pos).is_some_and(|i| self.detached(i.offset)),
                "close escaped its completion region"
            );
            budget -= 1;
            visited.insert(pos);
            let i = &self.ins[pos];
            let r = |index| -> Result<i64> {
                let reg = i.operand(index)?;
                ensure!(
                    (0..i64::from(self.code.num_vregs) + i64::from(self.code.num_args))
                        .contains(&reg),
                    "invalid close register"
                );
                Ok(reg)
            };
            let mut jump = false;
            let mut thrown = None;
            match i.name.as_str() {
                "nop" => {}
                "lda" => state.acc = Some(state.get(r(0)?)),
                "sta" | "mov" => {
                    let dest = r(0)?;
                    ensure!(
                        dest < i64::from(self.code.num_vregs)
                            || (dest >= i64::from(self.code.num_vregs) + 3 && i.name == "mov"),
                        "close writes a hidden argument"
                    );
                    let value = if i.name == "sta" {
                        state.acc()?
                    } else {
                        state.get(r(1)?)
                    };
                    state.last_store.insert(dest, i.offset);
                    writes.insert(dest);
                    state.registers.insert(dest, value);
                }
                "ldundefined" => state.acc = Some(Undefined),
                "ldfalse" | "ldtrue" => state.acc = Some(Bool(i.name == "ldtrue")),
                "ldhole" => state.acc = Some(Hole),
                "callruntime.istrue" => {
                    ensure!(matches!(state.acc()?, Bool(_)), "invalid done flag")
                }
                "ldobjbyname" => {
                    ensure!(
                        !failed && !lookup && state.acc()? == Iterator(depth),
                        "invalid close lookup"
                    );
                    lookup = true;
                    match scenarios.get(depth).context("unexpected close lookup")? {
                        Scenario::GetterThrows => thrown = Some(Error),
                        Scenario::Absent => state.acc = Some(Undefined),
                        _ => state.acc = Some(Method(depth)),
                    }
                }
                "eq" => {
                    // The compiler compares the looked-up method loosely to
                    // undefined, so null and undefined both take this edge.
                    let value = state.get(r(1)?);
                    ensure!(
                        lookup
                            && !failed
                            && !called
                            && state.acc()? == Undefined
                            && (value == Method(depth) || value == Undefined),
                        "invalid close nullish check"
                    );
                    let absent = value == Undefined;
                    ensure!(
                        absent == (scenarios.get(depth) == Some(&Scenario::Absent)),
                        "wrong close method"
                    );
                    state.acc = Some(Bool(absent));
                    if absent {
                        depth += 1;
                        lookup = false;
                    }
                }
                "callthis0" => {
                    ensure!(
                        lookup
                            && !failed
                            && !called
                            && state.acc()? == Method(depth)
                            && state.get(r(1)?) == Iterator(depth),
                        "invalid close receiver"
                    );
                    called = true;
                    match scenarios.get(depth).context("unexpected close call")? {
                        Scenario::CallThrows => thrown = Some(Error),
                        Scenario::ReturnsPrimitive => state.acc = Some(Primitive(depth)),
                        Scenario::ReturnsObject => state.acc = Some(Object(depth)),
                        _ => bail!("unexpected close call"),
                    }
                }
                "noteq" => {
                    let (a, b) = (state.acc()?, state.get(r(1)?));
                    ensure!(
                        matches!((a, b), (Hole | Error, Hole) | (Hole, Error)),
                        "invalid completion sentinel"
                    );
                    state.acc = Some(Bool(a != b));
                }
                "throw.ifnotobject" => {
                    ensure!(called && !failed, "unexpected close result check");
                    match state.get(r(0)?) {
                        Object(n) if n == depth => {
                            depth += 1;
                            called = false;
                            lookup = false;
                        }
                        Primitive(n) if n == depth => thrown = Some(TypeError),
                        _ => bail!("invalid close result check"),
                    }
                }
                "throw" => {
                    ensure!(state.acc()? == Error, "close rethrows another value");
                    thrown = Some(Error);
                }
                "jmp" => jump = true,
                "jeqz" | "jnez" => {
                    let Bool(flag) = state.acc()? else {
                        bail!("close depends on a user condition")
                    };
                    jump = flag == (i.name == "jnez");
                }
                "returnundefined" => break Outcome::Return(Undefined),
                "return" => break Outcome::Return(state.acc()?),
                _ => bail!("unexpected instruction in IteratorClose"),
            }
            if let Some(error) = thrown {
                failed = true;
                let Dispatch::Handler(pc) = self.layout.dispatch(i.offset) else {
                    bail!("close bypassed the iterator handler")
                };
                if pc == self.ins[self.frame.handler].offset {
                    // The exceptional close sees done=true, so it must
                    // rethrow this completion without a second lookup.
                    for (n, frame) in frames().enumerate() {
                        ensure!(
                            state.get(frame.saved_done) == Bool(n <= depth)
                                && (n <= depth || state.get(frame.saved_iterator) == Iterator(n)),
                            "incorrect exceptional close order"
                        );
                    }
                    break Outcome::Throw(error);
                }
                state.acc = Some(error);
                pos = self
                    .ins
                    .binary_search_by_key(&pc, |i| i.offset)
                    .ok()
                    .context("close handler PC")?;
            } else if jump {
                let target = jump_target(i)?;
                ensure!(target > i.offset, "backedge inside IteratorClose");
                pos = self
                    .ins
                    .binary_search_by_key(&target, |i| i.offset)
                    .ok()
                    .context("close branch PC")?;
            } else {
                pos += 1;
            }
        };
        ensure!(
            depth + usize::from(failed) == scenarios.len()
                && failed == matches!(result, Outcome::Throw(_)),
            "incorrect close lookup, call or validation count"
        );
        Ok((result, state))
    }

    pub fn verify(
        &self,
        body: usize,
        end: usize,
        key: &impl Fn(&Instruction) -> Result<String>,
        child_owns: &impl Fn(&crate::exception::Region) -> bool,
        children: &[&super::Loop],
    ) -> Result<Vec<Completion>> {
        let ins = self.ins;
        let mut completions: Vec<Completion> = vec![];
        for close in &self.layout.regions {
            if close.start <= ins[body].offset || close.end >= ins[end].offset || child_owns(close)
            {
                continue;
            }
            // A user catch can also be nested entirely in the body.
            // A nested loop owns its own return lookup even when the
            // enclosing frame cleanup protects the complete child.
            // Its instructions must remain visible to normal lowering.
            // A non-instruction start PC is a structural non-match, never a
            // method failure.
            let Ok(at) = ins.binary_search_by_key(&close.start, |i| i.offset) else {
                continue;
            };
            if !ins[at..]
                .iter()
                .take_while(|i| i.offset < close.end)
                .any(|i| {
                    i.name == "ldobjbyname"
                        && !children
                            .iter()
                            .any(|l| (ins[l.head].offset..ins[l.end].offset).contains(&i.offset))
                        && key(i).as_deref().is_ok_and(|k| k == "return")
                })
            {
                continue;
            }
            if completions.len() >= 32 {
                // Stop claiming new candidates at the budget. Completions
                // already committed below are individually complete and
                // pairwise disjoint, so only fully verified intervals are
                // ever hidden.
                break;
            }
            let candidate = match self.verify_one(body, end, close, key) {
                Ok(candidate) => candidate,
                // Hard step budget inside abstract interpretation: stop
                // claiming further inline closes conservatively. Already
                // accepted completions stay complete and verify_loop still
                // runs every body, dispatch, liveness and overlap proof
                // before any offset is elided.
                Err(error) if error.downcast_ref::<CloseBudget>().is_some() => break,
                // Candidate failed structural inline-close verification
                // (e.g. a user try/catch around obj.return()). Claim none of
                // its instructions: they stay visible to ordinary lowering
                // and remain eligible for `protected` user-catch handling.
                Err(_) => continue,
            };
            // Do not commit an interval overlapping an already accepted
            // completion. Dropping this later candidate never un-elides or
            // alters the instructions of earlier accepted completions.
            if completions.iter().any(|c| {
                c.close_pc == candidate.close_pc
                    || (candidate.start < c.end && c.start < candidate.end)
            }) {
                continue;
            }
            completions.push(candidate);
        }
        completions.sort_unstable_by_key(|c| c.start);
        // Non-overlap is enforced before every insertion above.
        ensure!(
            completions
                .windows(2)
                .all(|pair| pair[0].end <= pair[1].start),
            "overlapping inline completions"
        );
        Ok(completions)
    }

    /// Side-effect-free with respect to shared state: `self` is only borrowed
    /// immutably and `visited`/`writes` are local sets. Callers commit nothing
    /// until this returns `Ok(Completion)`.
    fn verify_one(
        &self,
        body: usize,
        body_end: usize,
        close: &crate::exception::Region,
        key: &impl Fn(&Instruction) -> Result<String>,
    ) -> Result<Completion> {
        let ins = self.ins;
        let lookup = ins
            .binary_search_by_key(&close.start, |i| i.offset)
            .ok()
            .context("close start")?;
        let init = (body..lookup)
            .rev()
            .find(|&p| ins[p].name == "ldtrue")
            .context("missing done store")?;
        // Async recovery preserves bytecode PCs with nops. Repeated
        // copies between done tests must be exact snapshot refreshes.
        // The interpreter below still executes every one inside the arm.
        let previous = |at: usize| -> Result<usize> {
            for p in (body..at).rev().take(32) {
                let i = &ins[p];
                if i.name == "nop"
                    || (i.name == "mov"
                        && [
                            (self.frame.saved_iterator, self.frame.iterator),
                            (self.frame.saved_done, self.frame.done),
                        ]
                        .contains(&(i.operand(0)?, i.operand(1)?)))
                {
                    continue;
                }
                return Ok(p);
            }
            bail!("missing inline done test")
        };
        let jump = previous(init)?;
        ensure!(ins[jump].name == "jnez", "unverified inline done branch");
        let test = previous(jump)?;
        let start = match ins[test].name.as_str() {
            "ldfalse" => test,
            "callruntime.istrue" => {
                let load = previous(test)?;
                ensure!(
                    ins[load].name == "lda" && ins[load].operand(0)? == self.frame.done,
                    "unverified inline done flag"
                );
                load
            }
            _ => bail!("unverified inline done check"),
        };
        // End this particular arm at its terminal transfer, leaving any
        // other user paths and later completions in the original graph.
        let mut checked = false;
        // Projected async and exception refreshes retain their original
        // instruction slots. Bound both the span and the actual operations.
        let end = (start..body_end.min(start.saturating_add(2048)).min(ins.len()))
            .filter(|&p| ins[p].name != "nop")
            .take(256)
            .find(|&p| {
                let i = &ins[p];
                checked |= i.name == "throw.ifnotobject";
                checked
                    && (matches!(i.name.as_str(), "return" | "returnundefined")
                        || (i.name == "jmp" && jump_target(i).ok() == Some(ins[self.exit].offset)))
            })
            .map(|p| p + 1)
            .context("missing inline close exit")?;
        let Some(end_ins) = ins.get(end) else {
            bail!("invalid inline close span");
        };
        ensure!(
            start >= body
                && start < lookup
                && close.handler >= ins[lookup].offset
                && close.handler < end_ins.offset,
            "invalid inline close span"
        );
        let range = start..end;
        let tail = &ins[range.clone()];
        // Exhaust both successful paths at each level and fail the next
        // close in each possible way. Limit exponential work to three loops.
        let nested = !self.parents.is_empty()
            && matches!(ins[end - 1].name.as_str(), "return" | "returnundefined");
        let levels = if nested { 1 + self.parents.len() } else { 1 };
        ensure!(levels <= 3, "nested close depth budget");
        let mut closes = vec![close];
        for _ in 1..levels {
            let after = closes.last().unwrap().end;
            let next = self
                .layout
                .regions
                .iter()
                .filter(|r| {
                    after <= r.start
                        && r.end < end_ins.offset
                        && r.end <= r.handler
                        && r.handler < end_ins.offset
                })
                .min_by_key(|r| r.start)
                .context("missing outer close handler")?;
            closes.push(next);
        }
        for r in &closes {
            let mut ops = tail.iter().filter(|i| {
                (r.start..r.end).contains(&i.offset)
                    && matches!(i.name.as_str(), "ldobjbyname" | "callthis0")
            });
            ensure!(
                ops.next().is_some_and(|i| i.name == "ldobjbyname")
                    && ops.next().is_some_and(|i| i.name == "callthis0")
                    && ops.next().is_none(),
                "invalid protected close operations"
            );
        }
        for i in tail {
            if i.name == "ldobjbyname" {
                ensure!(key(i)? == "return", "invalid close property");
            }
            if is_jump(&i.name) {
                let target = jump_target(i)?;
                ensure!(
                    target > i.offset
                        && (self.detached(target)
                            || (target < ins[end].offset
                                && ins.binary_search_by_key(&target, |i| i.offset).is_ok())),
                    "external branch in inline close"
                );
            }
            // The final break transfer itself cannot throw. It often
            // falls outside the loop body but inside an enclosing user try.
            if i.name == "jmp"
                && jump_target(i)? == ins[self.exit].offset
                && self.frame.handler == end
            {
                continue;
            }
            let expected =
                if let Some(r) = closes.iter().find(|r| (r.start..r.end).contains(&i.offset)) {
                    Dispatch::Handler(r.handler)
                } else {
                    Dispatch::Handler(ins[self.frame.handler].offset)
                };
            ensure!(
                self.layout.dispatch(i.offset) == expected,
                "incorrect inline close dispatch"
            );
        }
        let mut visited = BTreeSet::new();
        let mut writes = BTreeSet::new();
        let mut run = |path: &[Scenario]| self.run(range.clone(), path, &mut visited, &mut writes);
        let (normal, completed) = run(&[Scenario::ReturnsObject; 3][..levels])?;
        let (missing, absent) = run(&[Scenario::Absent; 3][..levels])?;
        ensure!(
            matches!(normal, Outcome::Return(_) | Outcome::Break)
                && missing == normal
                && (!nested || matches!(normal, Outcome::Return(_))),
            "inconsistent close outcome"
        );
        let successful_path = |length: usize, mask: usize| {
            (0..length)
                .map(|n| {
                    if mask & (1 << n) == 0 {
                        Scenario::ReturnsObject
                    } else {
                        Scenario::Absent
                    }
                })
                .collect::<Vec<_>>()
        };
        for level in 0..levels {
            for mask in 0..(1 << level) {
                let mut path = successful_path(level, mask);
                for (scenario, error) in [
                    (Scenario::GetterThrows, Value::Error),
                    (Scenario::CallThrows, Value::Error),
                    (Scenario::ReturnsPrimitive, Value::TypeError),
                ] {
                    path.push(scenario);
                    ensure!(
                        run(&path)?.0 == Outcome::Throw(error),
                        "incorrect iterator close error"
                    );
                    path.pop();
                }
            }
        }
        // All-object and all-absent paths were checked above.
        for mask in 1..(1 << levels) - 1 {
            let path = successful_path(levels, mask);
            ensure!(run(&path)?.0 == normal, "inconsistent nested return");
        }
        let locals = i64::from(self.code.num_vregs);
        let limit = locals + i64::from(self.code.num_args);
        let ordinary = |r| (0..locals).contains(&r) || (locals + 3..limit).contains(&r);
        ensure!(
            // O2 leaves copies behind the statically false done test.
            // Async normalization and verified snapshot projection may
            // have already replaced some of those copies with NOPs.
            range.clone().all(|p| visited.contains(&p)
                || ins[p].name == "nop"
                || (ins[p].name == "mov"
                    && [0, 1]
                        .iter()
                        .all(|&n| ins[p].operand(n).is_ok_and(ordinary)))),
            "incorrect IteratorClose completion"
        );
        let mut copies = Vec::new();
        let exit = match normal {
            Outcome::Return(Value::Input(r))
                if r < i64::from(self.code.num_vregs)
                    || r >= i64::from(self.code.num_vregs) + 3 =>
            {
                Exit::Return(Some(r))
            }
            Outcome::Return(Value::Undefined) => Exit::Return(None),
            Outcome::Break => {
                // The loop exit assigns the natural done value to ACC.
                // No completion scratch or stale accumulator may be live.
                ensure!(
                    super::discards_accumulator(ins, self.exit),
                    "observable accumulator after break"
                );
                for dest in writes {
                    if dead_before_read(ins, self.layout, ins[self.exit].offset, dest, None, limit)?
                    {
                        continue;
                    }
                    // Any live output must be an incoming public register
                    // on both the absent and successful return paths.
                    let Value::Input(source) = completed.get(dest) else {
                        bail!("observable close scratch after break");
                    };
                    ensure!(
                        ordinary(source) && absent.get(dest) == Value::Input(source),
                        "inconsistent iterator break result"
                    );
                    if dest != source {
                        let pc = *completed
                            .last_store
                            .get(&dest)
                            .context("missing break copy")?;
                        copies.push(ResultCopy { dest, source, pc });
                    }
                }
                ensure!(
                    copies
                        .iter()
                        .all(|c| !copies.iter().any(|d| d.dest == c.source)),
                    "dependent parallel break copies"
                );
                Exit::Break
            }
            _ => bail!("unverified return value"),
        };
        Ok(Completion {
            start,
            end,
            close_pc: close.start,
            additional_closes: closes.iter().skip(1).map(|r| r.start).collect(),
            parents: if nested {
                self.parents.to_vec()
            } else {
                vec![]
            },
            exit,
            copies,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        abc::{Abc, Method},
        exception::Region,
        isa::{Instruction, Isa, OperandKind},
        iteration::Iterations,
    };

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

    fn string_key<'a>(
        abc: &'a Abc,
        method: &'a Method,
    ) -> impl Fn(&Instruction) -> Result<String> + 'a {
        move |i: &Instruction| {
            let operand = i
                .operands
                .iter()
                .find(|o| o.kind == OperandKind::StringId)
                .context("test property string")?;
            abc.string(abc.resolve_id(method, u32::try_from(operand.value)?)?)
        }
    }

    fn return_lookup(
        ins: &[Instruction],
        key: &impl Fn(&Instruction) -> Result<String>,
    ) -> Instruction {
        ins.iter()
            .find(|i| i.name == "ldobjbyname" && key(i).is_ok_and(|k| k == "return"))
            .expect("fixture contains a return lookup")
            .clone()
    }

    fn header_iterator_done(ins: &[Instruction]) -> (i64, i64) {
        let at = ins.iter().position(|i| i.name == "getiterator").unwrap();
        let after = &ins[at + 1..];
        let iterator = after
            .iter()
            .find(|i| i.name == "sta")
            .unwrap()
            .operand(0)
            .unwrap();
        let ldfalse = after.iter().position(|i| i.name == "ldfalse").unwrap();
        let done = after[ldfalse + 1..]
            .iter()
            .find(|i| i.name == "sta")
            .unwrap()
            .operand(0)
            .unwrap();
        (iterator, done)
    }

    fn replace_at(ins: &[Instruction], offset: u32, template: &Instruction) -> Vec<Instruction> {
        let mut out = ins.to_vec();
        let slot = out.iter_mut().find(|i| i.offset == offset).unwrap();
        let (pc, size) = (slot.offset, slot.size);
        *slot = template.clone();
        slot.offset = pc;
        slot.size = size;
        out
    }

    fn summary(completions: &[Completion]) -> Vec<(usize, usize, u32, Exit)> {
        completions
            .iter()
            .map(|c| (c.start, c.end, c.close_pc, c.exit))
            .collect()
    }

    struct ProtocolParams {
        body: usize,
        end: usize,
        handler: usize,
        exit: usize,
        iterator: i64,
        done: i64,
        saved_iterator: i64,
        saved_done: i64,
    }

    struct FirstCase {
        abc: Abc,
        index: usize,
        ins: Vec<Instruction>,
        layout: crate::exception::ExceptionLayout,
        params: ProtocolParams,
        expected: Vec<(usize, usize, u32, Exit)>,
    }

    // For iterator-exit/o2.abc #first, the close handler footer reloads the
    // saved iterator from v4 and saved done flag from v5 (verified against the
    // full Iterations::verify positive control below).
    fn first_o2() -> FirstCase {
        let (abc, index) = load("iterator-exit/o2.abc", "#first");
        let m = &abc.methods[index];
        let code = m.code.as_ref().unwrap();
        let raw = code.decode(&Isa::load().unwrap()).unwrap();
        let checked = crate::exception::ExceptionLayout::checked(code, &raw).unwrap();
        let ins = checked.instructions.into_owned();
        let layout = checked.layout;
        let iterations = Iterations::verify(&abc, m, code, &ins, &layout).unwrap();
        let l = &iterations.loops[0];
        assert_eq!(l.completions.len(), 1);
        let expected = summary(&l.completions);
        let (iterator, done) = header_iterator_done(&ins);
        let params = ProtocolParams {
            body: l.body,
            end: l.back,
            handler: l.handler,
            exit: l.exit,
            iterator,
            done,
            saved_iterator: 4,
            saved_done: 5,
        };
        FirstCase {
            abc,
            index,
            ins,
            layout,
            params,
            expected,
        }
    }

    fn make_protocol<'a>(
        code: &'a crate::abc::Code,
        ins: &'a [Instruction],
        layout: &'a crate::exception::ExceptionLayout,
        p: &ProtocolParams,
    ) -> Protocol<'a> {
        Protocol {
            code,
            ins,
            layout,
            parents: &[],
            frame: Frame {
                iterator: p.iterator,
                done: p.done,
                saved_iterator: p.saved_iterator,
                saved_done: p.saved_done,
                handler: p.handler,
            },
            exit: p.exit,
        }
    }

    #[test]
    fn positive_control_verifies_genuine_inline_close() {
        let case = first_o2();
        let m = &case.abc.methods[case.index];
        let key = string_key(&case.abc, m);
        let params = &case.params;
        let protocol = make_protocol(m.code.as_ref().unwrap(), &case.ins, &case.layout, params);
        let completions = protocol
            .verify(params.body, params.end, &key, &|_| false, &[])
            .unwrap();
        assert_eq!(completions.len(), 1);
        assert_eq!(summary(&completions), case.expected);
        assert_eq!(completions[0].close_pc, 0x54);
    }

    #[test]
    fn non_inline_return_catch_is_not_claimed_or_fatal() {
        let (abc, index) = load("iterator-protected/o0.abc", "#within");
        let m = &abc.methods[index];
        let code = m.code.as_ref().unwrap();
        let isa = Isa::load().unwrap();
        let raw = code.decode(&isa).unwrap();
        let checked = crate::exception::ExceptionLayout::checked(code, &raw).unwrap();
        let base_ins = checked.instructions.into_owned();
        let layout = checked.layout;
        let base = Iterations::verify(&abc, m, code, &base_ins, &layout).unwrap();
        let l = &base.loops[0];
        let body_pc = base_ins[l.body].offset;
        let body_end_pc = base_ins[l.back].offset;
        let pr = l
            .protected
            .regions
            .iter()
            .find(|r| r.start > body_pc && r.end < body_end_pc)
            .expect("user catch protected region strictly inside loop body")
            .clone();
        let key = string_key(&abc, m);
        let template = return_lookup(&raw, &key);
        let slot = base_ins
            .iter()
            .find(|i| i.offset > pr.start && i.offset < pr.end && i.name == "lda")
            .map(|i| i.offset)
            .expect("lda slot in protected region");
        let ins = replace_at(&base_ins, slot, &template);
        assert_eq!(
            ins.iter().filter(|i| i.name == "ldobjbyname").count(),
            raw.iter().filter(|i| i.name == "ldobjbyname").count() + 1
        );
        // The lookup with key "return" really lies inside the candidate region.
        let at = ins.binary_search_by_key(&slot, |i| i.offset).unwrap();
        assert_eq!(ins[at].name, "ldobjbyname");
        assert_eq!(key(&ins[at]).unwrap(), "return");
        assert!((pr.start..pr.end).contains(&ins[at].offset));

        let (iterator, done) = header_iterator_done(&ins);
        let params = ProtocolParams {
            body: l.body,
            end: l.back,
            handler: l.handler,
            exit: l.exit,
            iterator,
            done,
            saved_iterator: done,
            saved_done: iterator,
        };
        let protocol = make_protocol(code, &ins, &layout, &params);
        // The candidate genuinely fails inline-close shape verification...
        assert!(
            protocol
                .verify_one(params.body, params.end, &pr, &key)
                .is_err()
        );
        // ...yet candidate-level verification succeeds and claims nothing.
        let completions = protocol
            .verify(params.body, params.end, &key, &|_| false, &[])
            .expect("non-matching return property region must not fail");
        assert!(completions.is_empty());
        for (pos, i) in ins.iter().enumerate() {
            if (pr.start..pr.end).contains(&i.offset) {
                assert!(completions.iter().all(|c| !(c.start..c.end).contains(&pos)));
            }
        }
    }

    #[test]
    fn fake_sibling_candidates_and_non_boundary_starts_are_skipped() {
        let case = first_o2();
        let (abc, index, base_ins, base_layout, params, expected) = (
            case.abc,
            case.index,
            case.ins,
            case.layout,
            case.params,
            case.expected,
        );
        let m = &abc.methods[index];
        let key = string_key(&abc, m);
        let template = return_lookup(&base_ins, &key);
        // Build a user-like candidate interval before the genuine inline close
        // containing a .return property read but no inline done test.
        let ins = replace_at(&base_ins, 0x36, &template);
        let at = ins.binary_search_by_key(&0x36, |i| i.offset).unwrap();
        let fake = Region {
            start: 0x36,
            end: ins[at + 5].offset,
            handler: ins[params.handler].offset,
            handler_end: ins[params.handler].offset,
        };
        let non_boundary = Region {
            start: 0x37,
            end: fake.end,
            ..fake.clone()
        };
        assert!(ins.binary_search_by_key(&0x37, |i| i.offset).is_err());

        for extra in [fake.clone(), non_boundary] {
            for prepend in [true, false] {
                let mut regions = base_layout.regions.clone();
                if prepend {
                    regions.insert(0, extra.clone());
                } else {
                    regions.push(extra.clone());
                }
                let layout = crate::exception::ExceptionLayout { regions };
                let protocol = make_protocol(m.code.as_ref().unwrap(), &ins, &layout, &params);
                let got = protocol
                    .verify(params.body, params.end, &key, &|_| false, &[])
                    .expect("synthetic non-inline candidate must not fail Protocol::verify");
                assert_eq!(summary(&got), expected);
                assert!(got.iter().all(|c| c.close_pc != extra.start));
            }
        }
    }

    #[test]
    fn duplicate_overlapping_candidate_is_dropped_without_losing_first() {
        let case = first_o2();
        let (abc, index, ins, base_layout, params, expected) = (
            case.abc,
            case.index,
            case.ins,
            case.layout,
            case.params,
            case.expected,
        );
        let m = &abc.methods[index];
        let key = string_key(&abc, m);
        let close_dup = base_layout
            .regions
            .iter()
            .find(|r| r.start == 0x54)
            .unwrap()
            .clone();

        // Two distinct Region entries describing the same verified inline
        // close would previously be pushed twice and fail the final
        // non-overlap ensure, failing the whole method. Now the overlapping
        // later candidate is simply not committed.
        let mut regions = base_layout.regions.clone();
        regions.push(close_dup.clone());
        let layout = crate::exception::ExceptionLayout { regions };
        let protocol = make_protocol(m.code.as_ref().unwrap(), &ins, &layout, &params);
        let got = protocol
            .verify(params.body, params.end, &key, &|_| false, &[])
            .unwrap();
        assert_eq!(summary(&got), expected);
        assert_eq!(got.len(), 1);

        // Duplicated candidate placed immediately after the original.
        let mut regions = base_layout.regions.clone();
        let pos = regions.iter().position(|r| r.start == 0x54).unwrap();
        regions.insert(pos + 1, close_dup);
        let layout = crate::exception::ExceptionLayout { regions };
        let protocol = make_protocol(m.code.as_ref().unwrap(), &ins, &layout, &params);
        let got = protocol
            .verify(params.body, params.end, &key, &|_| false, &[])
            .unwrap();
        assert_eq!(summary(&got), expected);
    }

    #[test]
    fn run_step_budget_exhaustion_is_distinct_from_structural_errors() {
        use crate::isa::{AccEffect, Instruction as Ins, Operand};
        let insn = |name: &str, values: &[i64]| Ins {
            offset: 0,
            size: 1,
            name: name.into(),
            operands: values
                .iter()
                .map(|&value| Operand {
                    name: "test".into(),
                    kind: OperandKind::Register,
                    value,
                })
                .collect(),
            acc: AccEffect::None,
        };
        let mut ins: Vec<Ins> = vec![
            insn("lda", &[0]),
            insn("ldobjbyname", &[]),
            insn("nop", &[]),
            insn("throw", &[]),
            insn("nop", &[]),
            insn("nop", &[]),
        ];
        for (n, i) in ins.iter_mut().enumerate() {
            i.offset = n as u32;
        }
        let code = crate::abc::Code {
            num_vregs: 8,
            num_args: 3,
            bytes: vec![0u8; 64].into(),
            tries: vec![],
        };
        // Both the getter throw and the rethrow at offset 3 dispatch to
        // handler PC 3 (not Protocol.handler's PC 5), trapping `run` in a
        // tight handler cycle bounded only by its step budget.
        let layout = crate::exception::ExceptionLayout {
            regions: vec![Region {
                start: 1,
                end: 4,
                handler: 3,
                handler_end: 3,
            }],
        };
        let params = ProtocolParams {
            body: 0,
            end: 6,
            handler: 5,
            exit: 5,
            iterator: 0,
            done: 1,
            saved_iterator: 2,
            saved_done: 3,
        };
        let protocol = make_protocol(&code, &ins, &layout, &params);
        let err = protocol
            .run(
                0..6,
                &[Scenario::GetterThrows],
                &mut BTreeSet::new(),
                &mut BTreeSet::new(),
            )
            .err()
            .expect("cyclic handler throws exhaust step budget");
        assert!(err.downcast_ref::<CloseBudget>().is_some(), "{err:#}");

        // Non-budget structural failure is not tagged as budget exhaustion.
        let other_layout = crate::exception::ExceptionLayout {
            regions: vec![Region {
                start: 1,
                end: 2,
                handler: 4,
                handler_end: 4,
            }],
        };
        let other = make_protocol(&code, &ins, &other_layout, &params);
        let err = other
            .run(
                0..3,
                &[Scenario::GetterThrows],
                &mut BTreeSet::new(),
                &mut BTreeSet::new(),
            )
            .err()
            .expect("handler PC 4 is outside range 0..3");
        assert!(err.downcast_ref::<CloseBudget>().is_none(), "{err:#}");
    }
}
