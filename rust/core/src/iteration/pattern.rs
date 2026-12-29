//! Fixed-length ArrayBindingPattern. Ark unrolls each step and emits both
//! normal and exceptional close handlers. A loop-shaped header alone cannot
//! establish how many times next() runs or whether return() is observable.
use super::{
    Abc, Code, Dispatch, ExceptionLayout, Instruction, Method, OperandKind, dead_before_read,
    is_jump, jump_target,
};
use crate::isa::AccEffect;
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Pattern {
    pub head: usize,
    pub end: usize,
    pub offsets: Vec<u32>,
    // A discarded element still reads .value. An array elision would skip it.
    pub targets: Vec<Option<i64>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Input(i64),
    Iterator,
    Next,
    StepResult(usize),
    Item(usize),
    Done(bool),
    Bool(bool),
    Undefined,
    Hole,
    Missing,
    Close,
    Object,
    Primitive,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Event {
    Next,
    InvalidResult,
    Done,
    Value,
    Exhausted,
    Lookup,
    Call,
    Primitive,
    Missing,
    Object,
}

struct Protocol<'a> {
    ins: &'a [Instruction],
    head: usize,
    end: usize,
    steps: usize,
    layout: &'a ExceptionLayout,
    outer: Dispatch,
    keys: BTreeMap<usize, String>,
}

type Registers = BTreeMap<i64, Value>;

impl Protocol<'_> {
    // All observable operations in this restricted instruction set are
    // checked against the expected trace. Local copies may differ between
    // O0 and O2. Values from application code never determine private
    // branches except the specified done and nullish-return tests.
    fn run(&self, at: usize, event: Event) -> Result<Option<Registers>> {
        use Value::*;
        let mut regs = Registers::new();
        let mut acc = Iterator;
        let mut pos = self.head + 1;
        let mut acquired = false;
        let mut step = 0;
        let mut pending = false;
        let mut checked = false;
        let mut done = false;
        let mut exhausted = false;
        let mut lookup = false;
        let mut called = false;
        let mut validated = false;
        let mut failed = false;
        let mut budget = self.end - self.head;
        while pos != self.end {
            ensure!(
                (self.head + 1..self.end).contains(&pos) && budget > 0,
                "pattern control escaped"
            );
            budget -= 1;
            let i = &self.ins[pos];
            let reg = |n| -> Result<Value> {
                let r = i.operand(n)?;
                Ok(regs.get(&r).copied().unwrap_or(Input(r)))
            };
            let mut branch = false;
            let mut throws = false;
            match i.name.as_str() {
                "nop" => {}
                "lda" => acc = reg(0)?,
                "sta" | "mov" => {
                    let value = if i.name == "mov" { reg(1)? } else { acc };
                    regs.insert(i.operand(0)?, value);
                }
                "ldfalse" | "ldtrue" => acc = Bool(i.name == "ldtrue"),
                "ldundefined" => acc = Undefined,
                "ldhole" => acc = Hole,
                "ldobjbyname" => {
                    ensure!(!failed, "observable lookup after abrupt step");
                    acc = match (acc, self.keys[&pos].as_str()) {
                        (Iterator, "next") if !acquired => {
                            acquired = true;
                            Next
                        }
                        (StepResult(k), "done") if checked && k == step && !done => {
                            done = true;
                            throws = at == step && event == Event::Done;
                            exhausted = at == step && event == Event::Exhausted;
                            Done(exhausted)
                        }
                        (StepResult(k), "value") if done && k == step && !exhausted => {
                            throws = at == step && event == Event::Value;
                            done = false;
                            checked = false;
                            step += 1;
                            Item(k)
                        }
                        (Iterator, "return") if step == self.steps && !lookup => {
                            lookup = true;
                            throws = event == Event::Lookup;
                            if event == Event::Missing {
                                Missing
                            } else {
                                Close
                            }
                        }
                        _ => bail!("invalid pattern property access"),
                    };
                }
                "callthis0" => {
                    ensure!(!failed && reg(1)? == Iterator, "invalid pattern receiver");
                    acc = match acc {
                        Next if acquired
                            && step < self.steps
                            && !done
                            && !checked
                            && !exhausted =>
                        {
                            // next() may not be invoked again before the
                            // preceding result has been validated and consumed.
                            ensure!(!pending, "duplicate pattern step");
                            pending = true;
                            throws = at == step && event == Event::Next;
                            StepResult(step)
                        }
                        Close if lookup && !called => {
                            called = true;
                            throws = event == Event::Call;
                            if event == Event::Primitive {
                                Primitive
                            } else {
                                Object
                            }
                        }
                        _ => bail!("invalid pattern call"),
                    };
                }
                "throw.ifnotobject" => match reg(0)? {
                    StepResult(k) if pending && k == step && !checked && !done => {
                        checked = true;
                        pending = false;
                        throws = at == step && event == Event::InvalidResult;
                    }
                    Object | Primitive if called && !validated => {
                        validated = true;
                        throws = reg(0)? == Primitive;
                    }
                    _ => bail!("invalid pattern result check"),
                },
                "callruntime.istrue" | "callruntime.isfalse" => {
                    let (Bool(flag) | Done(flag)) = acc else {
                        bail!("unknown pattern condition")
                    };
                    acc = Bool(flag == (i.name == "callruntime.istrue"));
                }
                "eq" => {
                    ensure!(
                        acc == Undefined && matches!(reg(1)?, Close | Missing),
                        "invalid pattern null check"
                    );
                    acc = Bool(reg(1)? == Missing);
                }
                "noteq" => {
                    let other = reg(1)?;
                    ensure!(
                        matches!((acc, other), (Hole | Error, Hole) | (Hole, Error)),
                        "invalid pattern exception check"
                    );
                    acc = Bool(acc != other);
                }
                "jeqz" | "jnez" => {
                    let Bool(flag) = acc else {
                        bail!("unknown pattern branch")
                    };
                    branch = flag == (i.name == "jnez");
                }
                "jmp" => branch = true,
                "throw" => {
                    ensure!(acc == Error && failed, "wrong pattern rethrow");
                    throws = true
                }
                _ => bail!("unsupported array pattern operation"),
            }
            if throws {
                failed = true;
                acc = Error;
                let target = self.layout.dispatch(i.offset);
                if target == self.outer {
                    return Ok(None);
                }
                let Dispatch::Handler(pc) = target else {
                    bail!("unexpected pattern propagation")
                };
                pos = position(self.ins, pc)?;
            } else if branch {
                pos = position(self.ins, jump_target(i)?)?;
            } else {
                pos += 1;
            }
        }
        ensure!(
            !failed
                && acquired
                && if exhausted {
                    step == at && !lookup
                } else {
                    step == self.steps
                        && lookup
                        && (event == Event::Missing || (called && validated))
                },
            "incomplete array pattern"
        );
        Ok(Some(regs))
    }
}

fn position(ins: &[Instruction], pc: u32) -> Result<usize> {
    ins.binary_search_by_key(&pc, |i| i.offset)
        .ok()
        .context("pattern boundary")
}

impl Pattern {
    pub(super) fn candidate(ins: &[Instruction], head: usize) -> bool {
        let debug = usize::from(ins.get(head + 2).is_some_and(|i| i.name == "lda"));
        let at = head + 4 + debug;
        ins.get(at..at + 4).is_some_and(|ops| {
            ops.iter()
                .map(|i| i.name.as_str())
                .eq(["ldfalse", "sta", "ldfalse", "sta"])
        })
    }

    pub(super) fn verify(
        abc: &Abc,
        method: &Method,
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
        head: usize,
    ) -> Result<Self> {
        let start = ins[head].offset;
        let outer = layout.dispatch(start);
        // All steps share a catch for abrupt destructuring completion.
        // The first done test following it bypasses the entire close tail.
        let begin = ins
            .iter()
            .skip(head)
            .take(14)
            .find(|i| {
                layout
                    .regions
                    .iter()
                    .filter(|r| r.start == i.offset)
                    .count()
                    >= 2
            })
            .context("missing pattern step regions")?
            .offset;
        let steps_end = layout
            .regions
            .iter()
            .filter(|r| r.start == begin)
            .map(|r| r.end)
            .max()
            .context("missing pattern handler")?;
        let after = position(ins, steps_end)?;
        let skip = ins[after..]
            .iter()
            .take(6)
            .find(|i| i.name == "jnez")
            .context("missing pattern close test")?;
        let exit = jump_target(skip)?;
        let end = position(ins, exit)?;
        ensure!(
            head < after && after < end && end - head <= 768,
            "invalid pattern size"
        );
        let range = start..exit;
        let locals = i64::from(code.num_vregs);
        let limit = locals + i64::from(code.num_args);
        let mut keys = BTreeMap::new();
        let mut writes = BTreeSet::new();
        for (n, i) in ins.iter().enumerate() {
            if !(head..end).contains(&n) {
                ensure!(
                    !is_jump(&i.name) || !(start + 1..exit).contains(&jump_target(i)?),
                    "branch enters array pattern"
                );
                continue;
            }
            if n == head {
                continue;
            }
            ensure!(
                matches!(
                    i.name.as_str(),
                    "lda"
                        | "sta"
                        | "mov"
                        | "nop"
                        | "ldfalse"
                        | "ldtrue"
                        | "ldundefined"
                        | "ldhole"
                        | "ldobjbyname"
                        | "callthis0"
                        | "throw.ifnotobject"
                        | "callruntime.istrue"
                        | "callruntime.isfalse"
                        | "eq"
                        | "noteq"
                        | "jeqz"
                        | "jnez"
                        | "jmp"
                        | "throw"
                ),
                "unsupported pattern operation {}",
                i.name
            );
            ensure!(
                i.operands
                    .iter()
                    .filter(|o| o.kind == OperandKind::Register)
                    .all(|o| (0..locals).contains(&o.value)),
                "nonlocal array pattern register"
            );
            if matches!(i.name.as_str(), "sta" | "mov") {
                writes.insert(i.operand(0)?);
            }
            if is_jump(&i.name) {
                ensure!(
                    (i.offset + 1..=exit).contains(&jump_target(i)?),
                    "pattern branch escapes"
                );
            }
            if i.name == "ldobjbyname" {
                let key = i
                    .operands
                    .iter()
                    .find(|o| o.kind == OperandKind::StringId)
                    .context("pattern key")?;
                let name = abc.string(abc.resolve_id(method, u32::try_from(key.value)?)?)?;
                ensure!(
                    matches!(name.as_str(), "next" | "done" | "value" | "return"),
                    "unexpected pattern key"
                );
                if name == "next" {
                    ensure!(layout.dispatch(i.offset) == outer, "pattern next dispatch")
                }
                keys.insert(n, name);
            }
        }
        for r in &layout.regions {
            if range.contains(&r.handler) {
                ensure!(
                    start < r.start && r.end <= exit && r.handler >= r.end,
                    "invalid pattern handler"
                );
            } else {
                ensure!(
                    r.end <= start || r.start >= exit || (r.start <= start && r.end >= exit),
                    "partial pattern protection"
                );
            }
        }
        let steps = keys.values().filter(|s| *s == "value").count();
        ensure!(
            (1..=12).contains(&steps) && writes.len() <= 64,
            "array pattern budget"
        );
        let protocol = Protocol {
            ins,
            head,
            end,
            steps,
            layout,
            outer,
            keys,
        };
        let mut normal = Vec::new();
        for n in 0..steps {
            for event in [Event::Next, Event::InvalidResult, Event::Done, Event::Value] {
                ensure!(
                    protocol.run(n, event)?.is_none(),
                    "swallowed pattern step exception"
                );
            }
            normal.push(
                protocol
                    .run(n, Event::Exhausted)?
                    .context("unexpected exhaustion throw")?,
            );
        }
        for event in [Event::Lookup, Event::Call, Event::Primitive] {
            ensure!(
                protocol.run(steps, event)?.is_none(),
                "swallowed pattern close failure"
            );
        }
        let missing = protocol
            .run(steps, Event::Missing)?
            .context("missing return threw")?;
        let completed = protocol
            .run(steps, Event::Object)?
            .context("successful close threw")?;
        let mut targets = vec![None; steps];
        for reg in writes {
            if let Dispatch::Handler(pc) = outer {
                ensure!(
                    dead_before_read(ins, layout, pc, reg, None, limit)?,
                    "handler reads array pattern scratch"
                );
            }
            if dead_before_read(ins, layout, exit, reg, None, limit)? {
                continue;
            }
            // An enclosing loop can reuse a live local only on a throwing
            // path (notably its private next register). A normal continuation
            // still sees its original value on every path.
            if normal.iter().chain([&missing, &completed]).all(|regs| {
                regs.get(&reg)
                    .is_none_or(|value| *value == Value::Input(reg))
            }) {
                continue;
            }
            let Some(&Value::Item(k)) = completed.get(&reg) else {
                bail!("observable pattern scratch")
            };
            ensure!(
                targets[k].is_none()
                    && missing.get(&reg) == Some(&Value::Item(k))
                    && normal.iter().enumerate().all(|(n, r)| r.get(&reg)
                        == Some(&if k < n {
                            Value::Item(k)
                        } else {
                            Value::Undefined
                        })),
                "inconsistent pattern output"
            );
            targets[k] = Some(reg);
        }
        ensure!(
            ins[end..]
                .iter()
                .find(|i| i.acc != AccEffect::None
                    || is_jump(&i.name)
                    || crate::cfg::is_exit(&i.name))
                .is_some_and(|i| i.acc == AccEffect::Write || i.name == "returnundefined"),
            "observable accumulator after destructuring"
        );
        Ok(Self {
            head,
            end,
            targets,
            offsets: ins[head..end].iter().map(|i| i.offset).collect(),
        })
    }
}
