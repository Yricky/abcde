//! Lexical recovery with explicit allocation identities supplied by a defining parent.
use crate::{
    abc::{Abc, Code, Method},
    cfg::Graph,
    ir::{Expr, Statement, Stmt},
    isa::{AccEffect, Instruction, OperandKind},
    metadata::Literal,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const VALUE: u8 = 1;
const HOLE: u8 = 2;
const ENV: u8 = 4;
const ACC: &str = "__abc_acc";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Frame {
    owner: u32,
    site: u32,
    size: u32,
    slots: BTreeMap<u32, u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    frames: Vec<Frame>,
    acc: u8,
    registers: BTreeMap<u32, u8>,
}
impl State {
    fn entry(capture: &Capture) -> Self {
        Self {
            frames: capture.frames.clone(),
            acc: HOLE,
            registers: BTreeMap::new(),
        }
    }
    fn register(&self, register: u32) -> u8 {
        *self.registers.get(&register).unwrap_or(&VALUE)
    }
    fn set_register(&mut self, register: u32, kind: u8) {
        if kind == VALUE {
            self.registers.remove(&register);
        } else {
            self.registers.insert(register, kind);
        }
    }
    fn frame(&mut self, depth: u32, slot: u32) -> Result<&mut Frame> {
        let index =
            self.frames.len().checked_sub(depth as usize + 1).context(
                "unresolved_outer_lexical: depth reaches the captured outer environment",
            )?;
        let frame = &mut self.frames[index];
        ensure!(
            slot < frame.size,
            "invalid_lexical_slot: {slot} >= {}",
            frame.size
        );
        Ok(frame)
    }
    fn join(&mut self, other: &Self) -> Result<bool> {
        ensure!(
            self.frames.len() == other.frames.len()
                && self
                    .frames
                    .iter()
                    .zip(&other.frames)
                    .all(|(a, b)| a.owner == b.owner && a.site == b.site && a.size == b.size),
            "incompatible_lexical_stack: control-flow join has different local environments"
        );
        let before = self.clone();
        self.acc |= other.acc;
        for key in self
            .registers
            .keys()
            .chain(other.registers.keys())
            .copied()
            .collect::<BTreeSet<_>>()
        {
            self.set_register(key, self.register(key) | other.register(key));
        }
        for (frame, incoming) in self.frames.iter_mut().zip(&other.frames) {
            for slot in frame
                .slots
                .keys()
                .chain(incoming.slots.keys())
                .copied()
                .collect::<BTreeSet<_>>()
            {
                let kind = frame.slots.get(&slot).copied().unwrap_or(HOLE)
                    | incoming.slots.get(&slot).copied().unwrap_or(HOLE);
                frame.slots.insert(slot, kind);
            }
        }
        Ok(*self != before)
    }
}

/// A snapshot of environment identities and definitely initialized slots. Generated
/// closures reference owner bindings, never copies of the values in this snapshot.
#[derive(Clone, Debug, Default)]
pub struct Capture {
    frames: Vec<Frame>,
}
impl Capture {
    pub fn environments(&self) -> Vec<(u32, u32)> {
        self.frames.iter().map(|f| (f.owner, f.site)).collect()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Slot {
    pub owner_method: u32,
    pub environment_offset: u32,
    pub slot: u32,
    pub binding: String,
    pub name_hint: Option<String>,
}
#[derive(Default)]
pub struct Recovery {
    pub overrides: BTreeMap<u32, Vec<Statement>>,
    pub declarations: Vec<Statement>,
    pub slots: Vec<Slot>,
    pub environment_count: usize,
    pub captures: BTreeMap<u32, Capture>,
}

fn relevant(name: &str) -> bool {
    matches!(
        name.strip_prefix("wide.").unwrap_or(name),
        "stmodulevar"
            | "ldlocalmodulevar"
            | "definefunc"
            | "newlexenv"
            | "newlexenvwithname"
            | "poplexenv"
            | "ldlexvar"
            | "stlexvar"
            | "ldhole"
            | "throw.undefinedifhole"
            | "throw.undefinedifholewithname"
    )
}

pub fn recover(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    graph: &Graph,
) -> Result<Recovery> {
    recover_with_capture(abc, method, instructions, graph, &Capture::default())
}

pub fn recover_with_capture(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    graph: &Graph,
    capture: &Capture,
) -> Result<Recovery> {
    let mut result = Recovery::default();
    if !instructions.iter().any(|i| relevant(&i.name)) {
        return Ok(result);
    }
    let code = method.code.as_ref().context("no code")?;
    let mut entries = vec![None; graph.blocks.len()];
    entries[0] = Some(State::entry(capture));
    let mut queue = VecDeque::from([0]);
    let mut queued = BTreeSet::from([0]);
    let mut steps = 0usize;
    while let Some(index) = queue.pop_front() {
        queued.remove(&index);
        steps += 1;
        ensure!(
            steps <= 100_000,
            "lexical_dataflow_limit: exceeded 100,000 block visits"
        );
        let mut state = entries[index].as_ref().unwrap().clone();
        for i in &instructions[graph.blocks[index].instructions.clone()] {
            step(
                method.offset,
                code,
                i,
                &mut state,
                false,
                &mut BTreeSet::new(),
            )
            .with_context(|| format!("lexical_analysis at 0x{:x}", i.offset))?;
        }
        for &successor in &graph.blocks[index].successors {
            let changed = if let Some(entry) = &mut entries[successor] {
                entry.join(&state)?
            } else {
                entries[successor] = Some(state.clone());
                true
            };
            if changed && queued.insert(successor) {
                queue.push_back(successor);
            }
        }
    }
    let mut bindings = BTreeSet::new();
    let mut hints = BTreeMap::new();
    let mut internal_stores = BTreeSet::new();
    for (index, block) in graph.blocks.iter().enumerate() {
        let Some(mut state) = entries[index].clone() else {
            ensure!(
                !instructions[block.instructions.clone()]
                    .iter()
                    .any(|i| relevant(&i.name)),
                "unreachable_lexical_region: no entry state"
            );
            continue;
        };
        for i in &instructions[block.instructions.clone()] {
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            if name == "definefunc" {
                result.captures.insert(
                    i.offset,
                    Capture {
                        frames: state.frames.clone(),
                    },
                );
            }
            if name == "stlexvar" && state.acc != VALUE {
                let frame =
                    state.frame(u32::try_from(i.operand(0)?)?, u32::try_from(i.operand(1)?)?)?;
                internal_stores.insert((frame.owner, frame.site));
            }
            if let Some(statements) = step(method.offset, code, i, &mut state, true, &mut bindings)
                .with_context(|| format!("lexical_recovery at 0x{:x}", i.offset))?
            {
                result.overrides.insert(i.offset, statements);
            }
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            if matches!(name, "newlexenv" | "newlexenvwithname") {
                result.environment_count += 1;
            }
            if name == "newlexenvwithname" {
                let operand = i
                    .operands
                    .iter()
                    .find(|o| o.kind == OperandKind::LiteralId)
                    .context("scope literal ID")?;
                let values =
                    abc.literals(abc.resolve_id(method, u32::try_from(operand.value)?)?)?;
                ensure!(
                    !values.is_empty()
                        && matches!(values[0], Literal::Integer(_))
                        && (values.len() - 1).is_multiple_of(2),
                    "invalid_scope_names: expected header and name/slot pairs"
                );
                for pair in values[1..].chunks_exact(2) {
                    let (Literal::String(name), Literal::Integer(slot)) = (&pair[0], &pair[1])
                    else {
                        bail!("invalid_scope_names: expected string/integer pair");
                    };
                    let slot = u32::try_from(*slot)?;
                    ensure!(
                        slot < u32::try_from(i.operand(0)?)?,
                        "scope name slot out of bounds"
                    );
                    ensure!(
                        hints.insert((i.offset, slot), name.clone()).is_none(),
                        "duplicate scope name slot"
                    );
                }
            }
        }
    }
    let captured: BTreeSet<_> = result
        .captures
        .values()
        .flat_map(Capture::environments)
        .collect();
    ensure!(
        captured.is_disjoint(&internal_stores),
        "unsupported_capture_initialization: captured environment has Hole/internal stores"
    );
    for &(owner, site) in &captured {
        if owner == method.offset {
            let index = graph
                .blocks
                .iter()
                .position(|b| {
                    instructions[b.instructions.clone()]
                        .iter()
                        .any(|i| i.offset == site)
                })
                .context("capture allocation block")?;
            ensure!(
                !block_in_cycle(graph, index),
                "unsupported_loop_capture: captured environment can be allocated repeatedly"
            );
        }
    }
    for (owner, site, slot) in bindings {
        let binding = slot_name(owner, site, slot);
        if owner == method.offset {
            result.declarations.push(Statement::synthetic(Stmt::Let {
                name: binding.clone(),
                value: None,
            }));
        }
        result.slots.push(Slot {
            owner_method: owner,
            environment_offset: site,
            slot,
            binding,
            name_hint: if owner == method.offset {
                hints.remove(&(site, slot))
            } else {
                None
            },
        });
    }
    Ok(result)
}

fn block_in_cycle(graph: &Graph, start: usize) -> bool {
    let mut pending = graph.blocks[start].successors.clone();
    let mut seen = BTreeSet::new();
    while let Some(index) = pending.pop() {
        if index == start {
            return true;
        }
        if seen.insert(index) {
            pending.extend(&graph.blocks[index].successors);
        }
    }
    false
}

fn slot_name(owner: u32, site: u32, slot: u32) -> String {
    format!("__abc_lex_{owner:x}_{site:x}_{slot}")
}

fn step(
    owner: u32,
    code: &Code,
    i: &Instruction,
    state: &mut State,
    validate: bool,
    bindings: &mut BTreeSet<(u32, u32, u32)>,
) -> Result<Option<Vec<Statement>>> {
    for operand in &i.operands {
        if operand.kind == OperandKind::Register {
            ensure!(
                operand.value >= 0 && operand.value < i64::from(code.num_vregs + code.num_args),
                "register out of bounds in lexical analysis"
            );
        }
    }
    let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
    let index = |n| -> Result<u32> { u32::try_from(i.operand(n)?).map_err(Into::into) };
    let assign = |target, value| {
        Some(vec![Statement::at(
            i.offset,
            Stmt::Assign { target, value },
        )])
    };
    match name {
        "newlexenv" | "newlexenvwithname" => {
            let size = index(0)?;
            ensure!(
                size <= 65_536 && state.frames.len() < 256,
                "lexical environment size/depth limit"
            );
            ensure!(
                !state
                    .frames
                    .iter()
                    .any(|f| f.owner == owner && f.site == i.offset),
                "unbounded_lexical_stack: allocation reenters before pop"
            );
            state.frames.push(Frame {
                owner,
                site: i.offset,
                size,
                slots: BTreeMap::new(),
            });
            state.acc = ENV;
            return Ok(Some(vec![]));
        }
        "poplexenv" => {
            ensure!(
                state.frames.last().is_some_and(|f| f.owner == owner),
                "unresolved_outer_lexical: pop escapes local environments"
            );
            state
                .frames
                .pop()
                .context("unresolved_outer_lexical: pop escapes local environments")?;
            return Ok(Some(vec![]));
        }
        "ldlexvar" | "stlexvar" => {
            let (depth, slot) = (index(0)?, index(1)?);
            let value = state.acc;
            let frame = state.frame(depth, slot)?;
            let site = frame.site;
            let frame_owner = frame.owner;
            if validate && frame_owner != owner {
                ensure!(
                    frame.slots.get(&slot).copied().unwrap_or(HOLE) == VALUE,
                    "unsupported_capture_initialization: outer slot is not initialized at closure creation"
                );
                ensure!(
                    name != "stlexvar" || value == VALUE,
                    "unsupported_capture_initialization: outer slot reset to Hole/internal value"
                );
            }
            if name == "ldlexvar" {
                let kind = frame.slots.get(&slot).copied().unwrap_or(HOLE);
                state.acc = kind;
                if kind == VALUE {
                    bindings.insert((frame_owner, site, slot));
                    return Ok(assign(
                        Expr::name(ACC),
                        Expr::name(slot_name(frame_owner, site, slot)),
                    ));
                }
            } else {
                frame.slots.insert(slot, value);
                if value == VALUE {
                    bindings.insert((frame_owner, site, slot));
                    return Ok(assign(
                        Expr::name(slot_name(frame_owner, site, slot)),
                        Expr::name(ACC),
                    ));
                }
            }
            return Ok(Some(vec![]));
        }
        "ldhole" => {
            state.acc = HOLE;
            return Ok(Some(vec![]));
        }
        "mov" | "sta" => {
            let target = index(0)?;
            let value = if name == "mov" {
                state.register(index(1)?)
            } else {
                state.acc
            };
            state.set_register(target, value);
            if value != VALUE {
                ensure!(
                    !validate || target < code.num_vregs,
                    "unsupported_internal_value: copy to implicit/user argument"
                );
                return Ok(Some(vec![]));
            }
            return Ok(None);
        }
        "lda" => {
            state.acc = state.register(index(0)?);
            return Ok(if state.acc == VALUE {
                None
            } else {
                Some(vec![])
            });
        }
        "throw.undefinedifhole" | "throw.undefinedifholewithname" => {
            let tested = if name == "throw.undefinedifhole" {
                state.register(index(0)?)
            } else {
                state.acc
            };
            ensure!(
                !validate || tested & HOLE == 0,
                "unresolved_tdz_check: value can still be Hole"
            );
            return Ok(Some(vec![]));
        }
        _ => {}
    }
    if validate {
        if matches!(i.acc, AccEffect::Read | AccEffect::ReadWrite) {
            ensure!(
                state.acc == VALUE,
                "unsupported_internal_value: {} consumes Hole/environment accumulator",
                i.name
            );
        }
        for operand in &i.operands {
            if operand.kind == OperandKind::Register {
                ensure!(
                    state.register(u32::try_from(operand.value)?) == VALUE,
                    "unsupported_internal_value: {} consumes Hole/environment register",
                    i.name
                );
            }
        }
        if name.contains("range") {
            ensure!(
                matches!(name, "callrange" | "callthisrange" | "newobjrange"),
                "unsupported_lexical_range: cannot prove implicit register reads for {}",
                i.name
            );
            let count = i.operand(usize::from(!i.name.starts_with("wide.")))?
                + i64::from(name == "callthisrange");
            let start = i.operands.last().context("range start")?.value;
            ensure!(
                count >= 0
                    && start >= 0
                    && start + count <= i64::from(code.num_args + code.num_vregs),
                "register range out of bounds"
            );
            for register in start..start + count {
                ensure!(
                    state.register(register as u32) == VALUE,
                    "unsupported_internal_value: range reads Hole/environment register"
                );
            }
        }
    }
    if matches!(i.acc, AccEffect::Write | AccEffect::ReadWrite) {
        state.acc = VALUE;
    }
    Ok(None)
}
