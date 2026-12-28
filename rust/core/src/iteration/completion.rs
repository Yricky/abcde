//! Verify the inlined IteratorClose emitted before a return or break.
//! O0 saves a completion record. O2 reuses dead registers and may propagate
//! the initial done flag as a constant. Interpret only private copies, tests,
//! the return lookup/call and the completion checks. All other operations
//! remain user instructions and cannot be swallowed by the protocol.
use super::{Code, Dispatch, ExceptionLayout, Instruction, is_jump, jump_target};
use crate::{flow::dead_before_read, isa::AccEffect};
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
    pub exit: Exit,
    pub copies: Vec<ResultCopy>,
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
    Iterator,
    Bool(bool),
    Undefined,
    Hole,
    Method,
    Object,
    Primitive,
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
    pub iterator: i64,
    pub done: i64,
    pub saved_iterator: i64,
    pub saved_done: i64,
    pub handler: usize,
    pub exit: usize,
}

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
    fn run(
        &self,
        range: std::ops::Range<usize>,
        scenario: Scenario,
        visited: &mut BTreeSet<usize>,
        writes: &mut BTreeSet<i64>,
    ) -> Result<(Outcome, State)> {
        use Value::*;
        let mut state = State {
            registers: BTreeMap::from([
                (self.iterator, Iterator),
                (self.saved_iterator, Iterator),
                (self.done, Bool(false)),
                (self.saved_done, Bool(false)),
            ]),
            acc: None,
            last_store: BTreeMap::new(),
        };
        let mut lookup = false;
        let mut called = false;
        let mut checked = false;
        let mut pos = range.start;
        let mut budget = range.len();
        let result = loop {
            if pos == self.exit {
                break Outcome::Break;
            }
            ensure!(
                range.contains(&pos) && budget > 0,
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
                    ensure!(!lookup && state.acc()? == Iterator, "invalid close lookup");
                    lookup = true;
                    match scenario {
                        Scenario::GetterThrows => thrown = Some(Error),
                        Scenario::Absent => state.acc = Some(Undefined),
                        _ => state.acc = Some(Method),
                    }
                }
                "eq" => {
                    // The compiler compares the looked-up method loosely to
                    // undefined, so null and undefined both take this edge.
                    ensure!(
                        lookup
                            && state.acc()? == Undefined
                            && matches!(state.get(r(1)?), Method | Undefined),
                        "invalid close nullish check"
                    );
                    state.acc = Some(Bool(state.get(r(1)?) == Undefined));
                }
                "callthis0" => {
                    ensure!(
                        !called && state.acc()? == Method && state.get(r(1)?) == Iterator,
                        "invalid close receiver"
                    );
                    called = true;
                    match scenario {
                        Scenario::CallThrows => thrown = Some(Error),
                        Scenario::ReturnsPrimitive => state.acc = Some(Primitive),
                        Scenario::ReturnsObject => state.acc = Some(Object),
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
                    ensure!(!checked, "multiple close result checks");
                    checked = true;
                    match state.get(r(0)?) {
                        Object => {}
                        Primitive => thrown = Some(TypeError),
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
                let Dispatch::Handler(pc) = self.layout.dispatch(i.offset) else {
                    break Outcome::Throw(error);
                };
                if pc == self.ins[self.handler].offset {
                    // The exceptional close sees done=true, so it must
                    // rethrow this completion without a second lookup.
                    ensure!(
                        state.get(self.saved_done) == Bool(true),
                        "close would run twice"
                    );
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
            lookup
                && called
                    == matches!(
                        scenario,
                        Scenario::CallThrows | Scenario::ReturnsPrimitive | Scenario::ReturnsObject
                    )
                && checked
                    == matches!(
                        scenario,
                        Scenario::ReturnsPrimitive | Scenario::ReturnsObject
                    ),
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
        let mut completions = vec![];
        for close in &self.layout.regions {
            if close.start <= ins[body].offset || close.end >= ins[end].offset || child_owns(close)
            {
                continue;
            }
            // A user catch can also be nested entirely in the body.
            // A nested loop owns its own return lookup even when the
            // enclosing frame cleanup protects the complete child.
            // Its instructions must remain visible to normal lowering.
            let at = ins
                .binary_search_by_key(&close.start, |i| i.offset)
                .ok()
                .context("close boundary")?;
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
            ensure!(completions.len() < 32, "inline close budget");
            completions.push(self.verify_one(body, end, close, key)?);
        }
        completions.sort_unstable_by_key(|c| c.start);
        ensure!(
            completions
                .windows(2)
                .all(|pair| pair[0].end <= pair[1].start),
            "overlapping inline completions"
        );
        Ok(completions)
    }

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
                            (self.saved_iterator, self.iterator),
                            (self.saved_done, self.done),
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
                    ins[load].name == "lda" && ins[load].operand(0)? == self.done,
                    "unverified inline done flag"
                );
                load
            }
            _ => bail!("unverified inline done check"),
        };
        // End this particular arm at its terminal transfer, leaving any
        // other user paths and later completions in the original graph.
        let mut checked = false;
        let end = (lookup..body_end.min(start + 256))
            .find(|&p| {
                let i = &ins[p];
                checked |= i.name == "throw.ifnotobject";
                checked
                    && (matches!(i.name.as_str(), "return" | "returnundefined")
                        || (i.name == "jmp" && jump_target(i).ok() == Some(ins[self.exit].offset)))
            })
            .map(|p| p + 1)
            .context("missing inline close exit")?;
        ensure!(
            start >= body
                && start < lookup
                && close.handler >= ins[lookup].offset
                && close.handler < ins[end].offset,
            "invalid inline close span"
        );
        let range = start..end;
        let tail = &ins[range.clone()];
        for i in tail {
            if i.name == "ldobjbyname" {
                ensure!(key(i)? == "return", "invalid close property");
            }
            if is_jump(&i.name) {
                let target = jump_target(i)?;
                ensure!(
                    target > i.offset
                        && (target == ins[self.exit].offset
                            || (target < ins[end].offset
                                && ins.binary_search_by_key(&target, |i| i.offset).is_ok())),
                    "external branch in inline close"
                );
            }
            let expected = if (close.start..close.end).contains(&i.offset) {
                Dispatch::Handler(close.handler)
            } else if i.name == "jmp"
                && jump_target(i)? == ins[self.exit].offset
                && self.handler == end
            {
                Dispatch::Propagate
            } else {
                Dispatch::Handler(ins[self.handler].offset)
            };
            ensure!(
                self.layout.dispatch(i.offset) == expected,
                "incorrect inline close dispatch"
            );
        }
        let mut visited = BTreeSet::new();
        let mut writes = BTreeSet::new();
        let mut run = |scenario| self.run(range.clone(), scenario, &mut visited, &mut writes);
        let (normal, completed) = run(Scenario::ReturnsObject)?;
        let (missing, absent) = run(Scenario::Absent)?;
        let locals = i64::from(self.code.num_vregs);
        let limit = locals + i64::from(self.code.num_args);
        let ordinary = |r| (0..locals).contains(&r) || (locals + 3..limit).contains(&r);
        ensure!(
            missing == normal
                && run(Scenario::GetterThrows)?.0 == Outcome::Throw(Value::Error)
                && run(Scenario::CallThrows)?.0 == Outcome::Throw(Value::Error)
                && run(Scenario::ReturnsPrimitive)?.0 == Outcome::Throw(Value::TypeError)
                // O2 leaves copies behind the statically false done test.
                // These are the only instructions outside the five paths.
                && range.clone().all(|p| visited.contains(&p) || (ins[p].name == "mov"
                    && [0,1].iter().all(|&n| ins[p].operand(n).is_ok_and(ordinary)))),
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
                    ins[self.exit..]
                        .iter()
                        .find(|i| i.acc != AccEffect::None
                            || is_jump(&i.name)
                            || crate::cfg::is_exit(&i.name))
                        .is_some_and(|i| i.acc == AccEffect::Write || i.name == "returnundefined"),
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
            exit,
            copies,
        })
    }
}
