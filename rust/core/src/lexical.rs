//! Lexical recovery with explicit allocation identities supplied by a defining parent.
mod renewal;
use crate::{
    abc::{Abc, Code, Method},
    cfg::Graph,
    ir::{Expr, Statement, Stmt},
    isa::{AccEffect, Instruction, OperandKind},
    metadata::Literal,
};
use anyhow::{Context, Result, bail, ensure};
pub(crate) use renewal::Renewals;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const VALUE: u8 = 1;
const HOLE: u8 = 2;
const ENV: u8 = 4;
// Unlike an uninitialized slot, this proves the explicit no-extends sentinel.
const BASE_HOLE: u8 = 8;
const ACC: &str = "__abc_acc";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Frame {
    owner: u32,
    site: u32,
    iteration_pc: Option<u32>,
    size: u32,
    slots: BTreeMap<u32, u8>,
    // Slot -> first unconditional store after this closure's creation. Kept
    // separate from the dataflow state at the creation PC.
    before_call: BTreeMap<u32, u32>,
    // Private constructor proof: native super's result, with all writes checked.
    receiver_slots: BTreeSet<u32>,
    // The original this of a class method, including undefined on a
    // detached call. Only arrows within this exact owner may use super.
    home_slot: Option<u32>,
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
    pub(crate) fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub(crate) fn home_receiver(&self, owner: u32) -> Option<(i64, i64)> {
        self.frames
            .iter()
            .rev()
            .enumerate()
            .find_map(|(depth, frame)| {
                if frame.owner != owner {
                    return None;
                }
                Some((depth as i64, i64::from(frame.home_slot?)))
            })
    }

    /// Early arrow arguments retain the original uninitialized slot.
    /// Reading it requires a native receiver check in the arrow body.
    pub(crate) fn deferred_home(&self, owner: u32) -> bool {
        self.frames.iter().any(|frame| {
            frame.owner == owner
                && frame
                    .home_slot
                    .is_some_and(|slot| frame.slots.get(&slot).copied().unwrap_or(HOLE) == HOLE)
        })
    }

    /// A receiver certificate is stronger than initialization: undefined is an
    /// ordinary initialized value but still fails Ark's receiver guard.
    pub(crate) fn proven_receiver_slots(&self) -> BTreeSet<(i64, i64)> {
        self.frames
            .iter()
            .rev()
            .enumerate()
            .flat_map(|(depth, frame)| {
                frame
                    .receiver_slots
                    .iter()
                    .map(move |&slot| (depth as i64, i64::from(slot)))
            })
            .collect()
    }

    /// Only class bodies receive this private post-publication snapshot. Ordinary
    /// closure discovery and the owner's instruction states keep the real TDZ.
    pub(crate) fn for_class(
        &self,
        method: &Method,
        instructions: &[Instruction],
        graph: &Graph,
        creation_pc: u32,
    ) -> (Self, Vec<ClassSelfBinding>) {
        let Some(binding) = self.prove_class_self_binding(method, instructions, graph, creation_pc)
        else {
            return (self.clone(), vec![]);
        };
        let mut capture = self.clone();
        let frame = capture
            .frames
            .iter_mut()
            .find(|frame| {
                frame.owner == binding.owner_method && frame.site == binding.environment_offset
            })
            .expect("certificate names a live captured frame");
        frame.slots.insert(binding.slot, VALUE);
        (capture, vec![binding])
    }

    fn prove_class_self_binding(
        &self,
        method: &Method,
        instructions: &[Instruction],
        graph: &Graph,
        creation_pc: u32,
    ) -> Option<ClassSelfBinding> {
        let code = method.code.as_ref()?;
        let creation = instructions.iter().position(|i| i.offset == creation_pc)?;
        if instructions[creation]
            .name
            .strip_prefix("wide.")
            .unwrap_or(&instructions[creation].name)
            != "defineclasswithbuffer"
        {
            return None;
        }
        let mut previous_block = graph
            .blocks
            .iter()
            .position(|b| b.instructions.contains(&creation))?;
        let mut class_in_acc = true;
        let mut class_registers = BTreeSet::new();
        // A fixed budget keeps this a local publication certificate, not delayed
        // capture analysis. No callback, property access or escape is traversed.
        for (index, i) in instructions.iter().enumerate().skip(creation + 1).take(32) {
            let block = graph
                .blocks
                .iter()
                .position(|b| b.instructions.contains(&index))?;
            if graph
                .throw_sites
                .iter()
                .any(|site| site.target == crate::exception::Dispatch::Handler(i.offset))
            {
                return None;
            }
            if block != previous_block {
                let predecessors: Vec<_> = graph
                    .blocks
                    .iter()
                    .enumerate()
                    .filter_map(|(index, b)| b.successors.contains(&block).then_some(index))
                    .collect();
                if predecessors != [previous_block]
                    || graph.blocks[previous_block].successors != [block]
                {
                    return None;
                }
                previous_block = block;
            }
            let operand = |n| u32::try_from(i.operand(n).ok()?).ok();
            let local = |n| operand(n).filter(|&r| r < code.num_vregs);
            match i.name.strip_prefix("wide.").unwrap_or(&i.name) {
                "nop" => {}
                "sta" | "mov" => {
                    let target = local(0)?;
                    let is_class = if i.name == "sta" || i.name == "wide.sta" {
                        class_in_acc
                    } else {
                        class_registers.contains(&local(1)?)
                    };
                    if is_class {
                        class_registers.insert(target);
                    } else {
                        class_registers.remove(&target);
                    }
                }
                "lda" => class_in_acc = class_registers.contains(&local(0)?),
                "stlexvar" if class_in_acc => {
                    let (depth, slot) = (operand(0)?, operand(1)?);
                    let frame = self
                        .frames
                        .get(self.frames.len().checked_sub(depth as usize + 1)?)?;
                    if frame.owner != method.offset
                        || slot >= frame.size
                        || frame.slots.get(&slot).copied().unwrap_or(HOLE) != HOLE
                    {
                        return None;
                    }
                    let allocation_block = graph.blocks.iter().position(|b| {
                        instructions[b.instructions.clone()]
                            .iter()
                            .any(|i| i.offset == frame.site)
                    })?;
                    // Include exceptional re-entry: a handler can pop a frame and
                    // revisit its allocation even with no normal CFG back edge.
                    if discovery_block_in_cycle(graph, allocation_block) {
                        return None;
                    }
                    return Some(ClassSelfBinding {
                        owner_method: frame.owner,
                        environment_offset: frame.site,
                        slot,
                        initialization_offset: i.offset,
                    });
                }
                _ => return None,
            }
        }
        None
    }

    fn at_creation(
        state: &State,
        owner: u32,
        stores: &crate::bindings::HoistedStores,
        scopes: &BTreeMap<u32, crate::iteration::IterationScope>,
    ) -> Self {
        let mut capture = Self {
            frames: state.frames.clone(),
        };
        for frame in capture.frames.iter_mut().filter(|f| f.owner == owner) {
            if let Some(scope) = scopes.get(&frame.site) {
                frame.iteration_pc = Some(scope.head);
            }
        }
        if let Some(frame) = capture.frames.last_mut().filter(|f| f.owner == owner) {
            for (&slot, &pc) in &stores.lexical {
                if slot < frame.size && frame.slots.get(&slot).copied().unwrap_or(HOLE) == HOLE {
                    frame.before_call.insert(slot, pc);
                }
            }
        }
        capture
    }

    pub(crate) fn storage_cost(&self) -> usize {
        self.frames.len()
            + self
                .frames
                .iter()
                .map(|f| f.slots.len() + f.before_call.len())
                .sum::<usize>()
    }
    pub fn facts(&self) -> Vec<CaptureEnvironment> {
        self.frames
            .iter()
            .map(|f| CaptureEnvironment {
                owner_method: f.owner,
                allocation_pc: f.site,
                iteration_pc: f.iteration_pc,
                size: f.size,
                initialized_before_call: f.before_call.clone(),
                initialized_slots: f
                    .slots
                    .iter()
                    .filter_map(|(&slot, &kind)| (kind == VALUE).then_some(slot))
                    .collect(),
            })
            .collect()
    }
    pub fn environments(&self) -> Vec<(u32, u32)> {
        self.frames.iter().map(|f| (f.owner, f.site)).collect()
    }
}

/// Auditable origin only; constructing this value cannot certify a capture.
#[derive(Clone, Debug, Serialize)]
pub struct ClassSelfBinding {
    pub owner_method: u32,
    pub environment_offset: u32,
    pub slot: u32,
    pub initialization_offset: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Slot {
    pub owner_method: u32,
    pub environment_offset: u32,
    pub slot: u32,
    pub binding: String,
    pub name_hint: Option<String>,
    /// Shared owner readiness flag required by deferred-capture templates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initialized_binding: Option<String>,
}
#[derive(Default)]
pub struct Recovery {
    pub overrides: BTreeMap<u32, Vec<Statement>>,
    pub declarations: Vec<Statement>,
    pub slots: Vec<Slot>,
    pub environment_count: usize,
    pub captures: BTreeMap<u32, Capture>,
    pub derived_classes: BTreeSet<u32>,
}

impl Recovery {
    /// Descendants may be the only users of an uninitialized slot or its
    /// readiness flag. Materialize both in their owner's lexical scope.
    pub(crate) fn declarations_by_scope(
        &self,
        owner: u32,
        scopes: &BTreeMap<u32, crate::iteration::IterationScope>,
    ) -> (Vec<Statement>, BTreeMap<u32, Vec<Statement>>) {
        let mut seen = BTreeSet::new();
        let mut outer = Vec::new();
        let mut scoped = BTreeMap::<u32, Vec<Statement>>::new();
        for slot in self.slots.iter().filter(|s| s.owner_method == owner) {
            for (name, value) in std::iter::once((&slot.binding, None)).chain(
                slot.initialized_binding
                    .iter()
                    .map(|flag| (flag, Some(Expr::Bool(false)))),
            ) {
                if !seen.insert(name) {
                    continue;
                }
                let kind = Stmt::Let {
                    name: name.clone(),
                    value,
                };
                if let Some(scope) = scopes.get(&slot.environment_offset) {
                    scoped
                        .entry(scope.head)
                        .or_default()
                        .push(Statement::at(slot.environment_offset, kind));
                } else {
                    outer.push(Statement::synthetic(kind));
                }
            }
        }
        (outer, scoped)
    }

    /// Place the binding at the loop header, before any condition read
    /// or closure creation. Initial and increment stores target the carrier.
    pub(crate) fn install_renewals(
        &self,
        owner: u32,
        renewals: &Renewals,
        declarations: &mut [Statement],
    ) -> Result<BTreeMap<u32, Vec<Statement>>> {
        let mut heads = BTreeMap::<u32, Vec<Statement>>::new();
        for frame in renewals.iter() {
            let mut names = BTreeSet::new();
            for s in self
                .slots
                .iter()
                .filter(|s| s.owner_method == owner && s.environment_offset == frame.first)
            {
                ensure!(
                    s.initialized_binding.is_none(),
                    "unsupported_loop_capture: deferred counted slot"
                );
                names.insert(&s.binding);
            }
            for decl in &mut *declarations {
                if let Stmt::Let { name, value: None } = &mut decl.kind
                    && names.remove(name)
                {
                    let binding = std::mem::replace(name, carry(name));
                    let mut local = Statement::at(
                        frame.first,
                        Stmt::Let {
                            name: binding,
                            value: Some(Expr::name(name.as_str())),
                        },
                    );
                    local.offsets.push(frame.next);
                    heads.entry(frame.head).or_default().push(local);
                }
            }
            ensure!(
                names.is_empty(),
                "unsupported_loop_capture: missing counted slot"
            );
        }
        Ok(heads)
    }

    pub(crate) fn certify_receiver(
        &mut self,
        owner: u32,
        derived: Option<(u32, u32)>,
        ordinary: Option<(u32, u32)>,
        deferred: &BTreeSet<u32>,
    ) -> Result<()> {
        let Some((site, slot)) = derived.or(ordinary) else {
            return Ok(());
        };
        for (pc, capture) in &mut self.captures {
            let frame = capture
                .frames
                .iter_mut()
                .find(|f| f.owner == owner && f.site == site)
                .context("unsupported_super_protocol: missing captured receiver environment")?;
            if deferred.contains(pc) {
                ensure!(
                    derived.is_some()
                        && slot < frame.size
                        && frame.slots.get(&slot).copied().unwrap_or(HOLE) == HOLE,
                    "unsupported_super_protocol: invalid deferred receiver"
                );
                frame.home_slot = Some(slot);
                frame.before_call.remove(&slot);
                continue;
            }
            ensure!(
                frame.slots.get(&slot) == Some(&VALUE),
                "unsupported_super_protocol: captured receiver is not initialized"
            );
            frame.home_slot = Some(slot);
            if derived.is_some() {
                frame.receiver_slots.insert(slot);
            }
        }
        Ok(())
    }
}

fn relevant(name: &str) -> bool {
    matches!(
        name.strip_prefix("wide.").unwrap_or(name),
        "stmodulevar"
            | "ldlocalmodulevar"
            | "definefunc"
            | "definemethod"
            | "defineclasswithbuffer"
            | crate::sendable::DEFINE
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
    let code = method.code.as_ref().context("no code")?;
    let layout = crate::exception::ExceptionLayout::new(code, instructions)?;
    let scopes = BTreeMap::new();
    let mut result = recover_with_capture_layout(
        abc,
        method,
        instructions,
        capture,
        &Default::default(),
        Control {
            graph,
            layout: &layout,
            scopes: &scopes,
            renewals: &Renewals::default(),
        },
    )?;
    result.declarations = result.declarations_by_scope(method.offset, &scopes).0;
    Ok(result)
}

/// Context discovery and source lowering must agree on the lifetime of a
/// captured frame. Neither can infer per-iteration storage from a CFG cycle.
pub(crate) struct Control<'a> {
    pub graph: &'a Graph,
    pub layout: &'a crate::exception::ExceptionLayout,
    pub scopes: &'a BTreeMap<u32, crate::iteration::IterationScope>,
    pub renewals: &'a Renewals,
}

impl Control<'_> {
    fn check_capture(&self, owner: u32, state: &State) -> Result<()> {
        for frame in state
            .frames
            .iter()
            .filter(|f| f.owner == owner && self.renewals.get(f.site).is_some())
        {
            ensure!(
                frame.slots.len() == frame.size as usize
                    && frame.slots.values().all(|v| *v == VALUE),
                "unsupported_loop_capture: counted loop captures an uninitialized slot"
            );
        }
        Ok(())
    }

    fn check_entry(&self, owner: u32, state: &State, pc: u32) -> Result<()> {
        if !self.scopes.is_empty() {
            for frame in &state.frames {
                if frame.owner == owner
                    && let Some(scope) = self.scopes.get(&frame.site)
                {
                    ensure!(
                        scope.body.contains(&pc),
                        "unsupported_loop_capture: live lexical frame escapes iteration"
                    );
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn recover_with_capture_layout(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    capture: &Capture,
    object_sites: &std::collections::BTreeSet<u32>,
    control: Control<'_>,
) -> Result<Recovery> {
    let Control {
        graph,
        layout,
        scopes,
        renewals,
    } = control;
    let mut result = Recovery::default();
    if object_sites.is_empty() && !instructions.iter().any(|i| relevant(&i.name)) {
        return Ok(result);
    }
    let code = method.code.as_ref().context("no code")?;
    let facts = StepFacts {
        guarded_loads: guarded_deferred_loads(Some(code), layout, instructions)?,
        renewals,
    };
    let block_at: BTreeMap<_, _> = graph
        .blocks
        .iter()
        .enumerate()
        .map(|(index, b)| (b.offset, index))
        .collect();
    let throw_targets: BTreeMap<_, _> = graph
        .throw_sites
        .iter()
        .map(|s| (s.origin_pc, s.target))
        .collect();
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
            if let Some(crate::exception::Dispatch::Handler(pc)) = throw_targets.get(&i.offset) {
                let successor = *block_at.get(pc).context("exception handler block")?;
                // A failed RHS never commits its destination. Shared bindings
                // remain references; only the accumulator receives the exception.
                let mut exceptional = state.clone();
                exceptional.acc = VALUE;
                let changed = if let Some(entry) = &mut entries[successor] {
                    entry.join(&exceptional)?
                } else {
                    entries[successor] = Some(exceptional);
                    true
                };
                if changed && queued.insert(successor) {
                    queue.push_back(successor);
                }
            }
            step(
                method.offset,
                code,
                i,
                &mut state,
                false,
                &mut BTreeSet::new(),
                &facts,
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
    let mut hoist_budget = 1_000_000;
    for (index, block) in graph.blocks.iter().enumerate() {
        let Some(mut state) = entries[index].clone() else {
            ensure!(
                !instructions[block.instructions.clone()]
                    .iter()
                    .any(|i| relevant(&i.name) || object_sites.contains(&i.offset)),
                "unreachable_lexical_region: no entry state"
            );
            continue;
        };
        control.check_entry(method.offset, &state, block.offset)?;
        for pos in block.instructions.clone() {
            let i = &instructions[pos];
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            if name == "defineclasswithbuffer"
                && state.register(u32::try_from(
                    i.operands.last().context("class base")?.value,
                )?) == VALUE
            {
                result.derived_classes.insert(i.offset);
            }
            if matches!(
                name,
                "definefunc" | "definemethod" | "defineclasswithbuffer"
            ) || object_sites.contains(&i.offset)
            {
                control.check_capture(method.offset, &state)?;
                let stores = crate::bindings::HoistedStores::scan(
                    &instructions[pos..block.instructions.end],
                    &mut hoist_budget,
                )?;
                result.captures.insert(
                    i.offset,
                    Capture::at_creation(&state, method.offset, &stores, scopes),
                );
            }
            if name == "stlexvar" && state.acc != VALUE {
                let frame =
                    state.frame(u32::try_from(i.operand(0)?)?, u32::try_from(i.operand(1)?)?)?;
                if frame.owner != method.offset || !renewals.private_restore(frame.site, i.offset) {
                    internal_stores.insert((frame.owner, frame.site));
                }
            }
            if let Some(statements) = step(
                method.offset,
                code,
                i,
                &mut state,
                true,
                &mut bindings,
                &facts,
            )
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
                for pair in values[1..].as_chunks::<2>().0 {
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
                scopes.contains_key(&site) || !discovery_block_in_cycle(graph, index),
                "unsupported_loop_capture: captured environment can be allocated repeatedly"
            );
        }
    }
    // Readiness is needed only when an owner binding was captured before it
    // became definitely initialized. Existing initialized-capture code keeps
    // its scalar storage and template contract unchanged.
    let ready_slots: BTreeSet<_> = bindings
        .iter()
        .copied()
        .filter(|&(owner, site, slot)| {
            owner == method.offset
                && result.captures.values().any(|capture| {
                    capture.frames.iter().any(|frame| {
                        frame.owner == owner
                            && frame.site == site
                            && frame.slots.get(&slot).copied().unwrap_or(HOLE) != VALUE
                    })
                })
        })
        .collect();
    let unused_flags: BTreeSet<_> = bindings
        .iter()
        .filter(|&&(owner, site, slot)| {
            owner == method.offset && !ready_slots.contains(&(owner, site, slot))
        })
        .map(|&(owner, site, slot)| initialized_name(owner, site, slot))
        .collect();
    for statements in result.overrides.values_mut() {
        statements.retain(|statement| {
            !matches!(&statement.kind,
            Stmt::Assign { target: Expr::Name(name), .. } if unused_flags.contains(name))
        });
    }
    for (owner, site, slot) in bindings {
        let binding = slot_name(owner, site, slot);
        result.slots.push(Slot {
            owner_method: owner,
            environment_offset: site,
            slot,
            binding,
            initialized_binding: (ready_slots.contains(&(owner, site, slot))
                || capture.frames.iter().any(|f| {
                    f.owner == owner
                        && f.site == site
                        && f.slots.get(&slot).copied().unwrap_or(HOLE) != VALUE
                }))
            .then(|| initialized_name(owner, site, slot)),
            name_hint: if owner == method.offset {
                hints.remove(&(site, slot))
            } else {
                None
            },
        });
    }
    Ok(result)
}

fn carry(name: &str) -> String {
    format!("{name}_next")
}

fn slot_name(owner: u32, site: u32, slot: u32) -> String {
    format!("__abc_lex_{owner:x}_{site:x}_{slot}")
}

// Only move the explicit guard across compiler-proven, unobservable copies.
// The shared import proof also checks handler liveness and dispatch identity.
fn guarded_deferred_loads(
    code: Option<&Code>,
    layout: &crate::exception::ExceptionLayout,
    instructions: &[Instruction],
) -> Result<BTreeSet<u32>> {
    let timing = crate::bindings::GuardTiming::new(code, layout, instructions);
    instructions
        .iter()
        .enumerate()
        .filter(|(_, i)| i.name.strip_prefix("wide.").unwrap_or(&i.name) == "ldlexvar")
        .filter_map(|(index, i)| {
            match crate::bindings::checked_before_effect(instructions, index) {
                Ok(true)
                    if timing.equivalent(index) && same_tdz_region(layout, instructions, index) =>
                {
                    Some(Ok(i.offset))
                }
                Err(error) => Some(Err(error)),
                _ => None,
            }
        })
        .collect()
}

fn same_tdz_region(
    layout: &crate::exception::ExceptionLayout,
    instructions: &[Instruction],
    index: usize,
) -> bool {
    let Some(guard) = instructions[index + 1..].iter().find(|i| {
        matches!(
            i.name.as_str(),
            "throw.undefinedifholewithname" | "throw.undefinedifhole"
        )
    }) else {
        return false;
    };
    // ldlexvar itself is Pure in the original CFG. An interval containing only
    // the load can be omitted by exception contraction even if a later guard
    // dispatches to the same handler from a different serialized interval.
    // Keep the moved runtime check inside every interval containing its guard.
    let load = instructions[index].offset;
    layout.regions.iter().all(|region| {
        (region.start <= load && load < region.end)
            == (region.start <= guard.offset && guard.offset < region.end)
    })
}

pub(crate) fn initialized_name(owner: u32, site: u32, slot: u32) -> String {
    format!("__abc_lex_ready_{owner:x}_{site:x}_{slot}")
}

// Trigger the engine's native ReferenceError without consulting an application
// global or introducing an observable Hole sentinel. The unreachable declaration
// intentionally establishes this helper's TDZ.
fn native_tdz() -> Expr {
    Expr::call(
        Expr::Closure {
            flavor: crate::ir::FunctionFlavor::Sync,
            has_rest: false,
            params: vec![],
            body: vec![
                Statement::synthetic(Stmt::Return(Some(Expr::name("__abc_uninitialized")))),
                Statement::synthetic(Stmt::Let {
                    name: "__abc_uninitialized".into(),
                    value: None,
                }),
            ],
            arrow: true,
        },
        vec![],
    )
}

struct StepFacts<'a> {
    guarded_loads: BTreeSet<u32>,
    renewals: &'a Renewals,
}

fn step(
    owner: u32,
    code: &Code,
    i: &Instruction,
    state: &mut State,
    validate: bool,
    bindings: &mut BTreeSet<(u32, u32, u32)>,
    facts: &StepFacts<'_>,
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
            let site = facts.renewals.canonical(i.offset);
            ensure!(
                size <= 65_536 && state.frames.len() < 256,
                "lexical environment size/depth limit"
            );
            ensure!(
                !state
                    .frames
                    .iter()
                    .any(|f| f.owner == owner && f.site == site),
                "unbounded_lexical_stack: allocation reenters before pop"
            );
            state.frames.push(Frame {
                owner,
                site,
                iteration_pc: facts.renewals.get(site).map(|f| f.head),
                size,
                slots: BTreeMap::new(),
                before_call: BTreeMap::new(),
                receiver_slots: BTreeSet::new(),
                home_slot: None,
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
            ensure!(
                name != "stlexvar"
                    || (!frame.receiver_slots.contains(&slot) && frame.home_slot != Some(slot)),
                "unsupported_super_protocol: captured receiver write invalidates constructor certificate"
            );
            let site = frame.site;
            let frame_owner = frame.owner;
            let binding = || {
                let name = slot_name(frame_owner, site, slot);
                if frame_owner == owner
                    && facts
                        .renewals
                        .get(site)
                        .is_some_and(|f| !(f.head..f.next).contains(&i.offset))
                {
                    carry(&name)
                } else {
                    name
                }
            };
            if validate && frame_owner != owner {
                ensure!(
                    name != "stlexvar" || value == VALUE,
                    "unsupported_capture_initialization: outer slot reset to Hole/internal value"
                );
            }
            if name == "ldlexvar" {
                let mut kind = frame.slots.get(&slot).copied().unwrap_or(HOLE);
                ensure!(
                    !validate
                        || frame_owner != owner
                        || kind == VALUE
                        || !facts.renewals.reads_in_body(site, i.offset),
                    "unsupported_loop_capture: read before initialization in counted loop"
                );
                // Never remove a recovered guard or promote the owner's state.
                if frame_owner != owner
                    && kind & !(HOLE | VALUE) == 0
                    && frame.before_call.contains_key(&slot)
                    && !facts.guarded_loads.contains(&i.offset)
                {
                    kind = VALUE;
                }
                if frame_owner != owner && kind != VALUE {
                    ensure!(
                        !validate
                            || (kind & !(HOLE | VALUE) == 0
                                && facts.guarded_loads.contains(&i.offset)),
                        "unsupported_capture_initialization: deferred outer read needs an immediate effect-free TDZ guard with equivalent exception dispatch"
                    );
                    // This is a runtime check, never a claim that creation initialized
                    // the owner slot. Keep the frame's state unchanged for descendants.
                    state.acc = VALUE;
                    bindings.insert((frame_owner, site, slot));
                    return Ok(Some(vec![
                        Statement::at(
                            i.offset,
                            Stmt::If {
                                condition: Expr::unary(
                                    "!",
                                    Expr::name(initialized_name(frame_owner, site, slot)),
                                ),
                                then_body: vec![Statement::at(i.offset, Stmt::Expr(native_tdz()))],
                                else_body: vec![],
                            },
                        ),
                        Statement::at(
                            i.offset,
                            Stmt::Assign {
                                target: Expr::name(ACC),
                                value: Expr::name(binding()),
                            },
                        ),
                    ]));
                }
                state.acc = kind;
                if kind == VALUE {
                    bindings.insert((frame_owner, site, slot));
                    return Ok(assign(Expr::name(ACC), Expr::name(binding())));
                }
            } else {
                let was_initialized = frame.slots.get(&slot).copied().unwrap_or(HOLE) == VALUE;
                frame.slots.insert(slot, value);
                if value == VALUE {
                    bindings.insert((frame_owner, site, slot));
                    let mut statements = vec![Statement::at(
                        i.offset,
                        Stmt::Assign {
                            target: Expr::name(binding()),
                            value: Expr::name(ACC),
                        },
                    )];
                    // An initialized captured slot cannot return to Hole. Such
                    // templates need only their existing scalar binding contract.
                    if frame_owner == owner || !was_initialized {
                        statements.push(Statement::at(
                            i.offset,
                            Stmt::Assign {
                                target: Expr::name(initialized_name(frame_owner, site, slot)),
                                value: Expr::Bool(true),
                            },
                        ));
                    }
                    return Ok(Some(statements));
                }
            }
            return Ok(Some(vec![]));
        }
        "ldhole" => {
            state.acc = BASE_HOLE;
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
        "defineclasswithbuffer" | crate::sendable::DEFINE => {
            let base = u32::try_from(i.operands.last().context("class base register")?.value)?;
            ensure!(
                !validate || name != crate::sendable::DEFINE || state.register(base) == BASE_HOLE,
                "unsupported_sendable_class: shared-class heritage requires explicit Hole"
            );
            ensure!(
                !validate || matches!(state.register(base), BASE_HOLE | VALUE),
                "unsupported_class_heritage: base must be a proven public value or explicit Hole sentinel"
            );
            state.acc = VALUE;
            return Ok(None);
        }
        "throw.undefinedifhole" | "throw.undefinedifholewithname" => {
            let tested = if name == "throw.undefinedifhole" {
                state.register(index(0)?)
            } else {
                state.acc
            };
            ensure!(
                !validate || tested & (HOLE | BASE_HOLE) == 0,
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
                matches!(
                    name,
                    "callrange" | "callthisrange" | "newobjrange" | "supercallthisrange"
                ),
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

/// Public slot initialization facts never contain VM values or copied bindings.
#[derive(Clone, Debug, Serialize)]
pub struct CaptureEnvironment {
    pub owner_method: u32,
    pub allocation_pc: u32,
    /// A fresh shared environment per iteration. The PC identifies the
    /// iterator acquisition or a counted loop's condition block.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iteration_pc: Option<u32>,
    pub size: u32,
    pub initialized_slots: Vec<u32>,
    /// Slot -> owner store PC proven to execute before the first possible call.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub initialized_before_call: BTreeMap<u32, u32>,
}

pub(crate) const MAX_DISCOVERY_VISITS: usize = 50_000_000;

pub(crate) struct Discovery {
    pub unsafe_module_slots: BTreeSet<u32>,
    pub captures: BTreeMap<u32, (Capture, crate::module::State)>,
    pub derived_classes: BTreeSet<u32>,
}

#[derive(Clone, PartialEq, Eq)]
struct DiscoveryState {
    lexical: State,
    initialized: BTreeSet<u32>,
}
impl DiscoveryState {
    fn join(&mut self, other: &Self) -> Result<bool> {
        let before = self.clone();
        self.lexical.join(&other.lexical)?;
        self.initialized.retain(|s| other.initialized.contains(s));
        Ok(*self != before)
    }
}

/// Discovery deliberately has its own effect contract. The lowering recovery's
/// default accumulator transfer is not evidence about an unknown VM operation.
pub(crate) fn discover(
    method: &Method,
    instructions: &[Instruction],
    control: Control<'_>,
    capture: &Capture,
    module: &crate::module::State,
    object_sites: &BTreeSet<u32>,
    visits: &mut usize,
) -> Result<Discovery> {
    let Control {
        graph,
        layout,
        scopes,
        renewals,
    } = control;
    let code = method.code.as_ref().context("no code")?;
    let facts = StepFacts {
        guarded_loads: guarded_deferred_loads(Some(code), layout, instructions)?,
        renewals,
    };
    let block_at: BTreeMap<_, _> = graph
        .blocks
        .iter()
        .enumerate()
        .map(|(n, b)| (b.offset, n))
        .collect();
    let targets: BTreeMap<_, _> = graph
        .throw_sites
        .iter()
        .map(|s| (s.origin_pc, s.target))
        .collect();
    let mut entries = vec![None; graph.blocks.len()];
    entries[0] = Some(DiscoveryState {
        lexical: State::entry(capture),
        initialized: module.initialized_on_entry(method.offset),
    });
    let mut queue = VecDeque::from([0]);
    let mut queued = BTreeSet::from([0]);
    let guarded_slots = if method.offset == module.entry || module.slots.is_empty() {
        BTreeMap::new()
    } else {
        crate::module::guarded_slots(instructions, layout)?
    };
    let transfer = |state: &mut DiscoveryState, pos: usize, start: usize| -> Result<()> {
        let i = &instructions[pos];
        ensure!(
            crate::effects::discovery_effect(i) != crate::effects::Effect::Unproven,
            "NEEDS_CONTEXT: unproven discovery opcode {} at 0x{:x}",
            i.name,
            i.offset
        );
        let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
        if matches!(name, "ldlocalmodulevar" | "stmodulevar") {
            let slot = u32::try_from(i.operand(0)?)?;
            ensure!(
                module.slots.contains(&slot),
                "invalid_local_module_slot: {slot}"
            );
            if name == "ldlocalmodulevar" {
                state.lexical.acc = if state.initialized.contains(&slot) {
                    VALUE
                } else {
                    VALUE | HOLE
                };
            } else if state.lexical.acc == VALUE {
                state.initialized.insert(slot);
            } else {
                state.initialized.remove(&slot);
            }
            return Ok(());
        }
        if matches!(
            name,
            "ldexternalmodulevar"
                | "callruntime.ldlazymodulevar"
                | "callruntime.wideldlazymodulevar"
        ) {
            state.lexical.acc = VALUE | HOLE;
            return Ok(());
        }
        if matches!(
            name,
            "throw.undefinedifhole" | "throw.undefinedifholewithname"
        ) {
            if let Some(&slot) = guarded_slots.get(&i.offset) {
                state.initialized.insert(slot);
            }
            if name == "throw.undefinedifhole" {
                let reg = u32::try_from(i.operand(0)?)?;
                let value = state.lexical.register(reg);
                ensure!(
                    value & ENV == 0 && value & VALUE != 0,
                    "NEEDS_CONTEXT: always-throwing/internal TDZ guard"
                );
                state.lexical.set_register(reg, VALUE);
            } else {
                ensure!(
                    state.lexical.acc & ENV == 0 && state.lexical.acc & VALUE != 0,
                    "NEEDS_CONTEXT: always-throwing/internal TDZ guard"
                );
                state.lexical.acc = VALUE;
                // O2 saves an import before checking ACC for Hole. Only the
                // normal successor knows an immediately preceding STA copied
                // that exact value. A side entry at the guard breaks the proof.
                if pos > start && instructions[pos - 1].name == "sta" {
                    state
                        .lexical
                        .set_register(u32::try_from(instructions[pos - 1].operand(0)?)?, VALUE);
                }
            }
            return Ok(());
        }
        // Validate reads on every transfer; only explicitly contracted writes
        // may reach step's generic public-value transfer.
        step(
            method.offset,
            code,
            i,
            &mut state.lexical,
            true,
            &mut BTreeSet::new(),
            &facts,
        )?;
        Ok(())
    };
    while let Some(index) = queue.pop_front() {
        queued.remove(&index);
        let mut state = entries[index].as_ref().unwrap().clone();
        let block = &graph.blocks[index];
        for pos in block.instructions.clone() {
            let i = &instructions[pos];
            *visits += 1;
            ensure!(
                *visits <= MAX_DISCOVERY_VISITS,
                "context_instruction_budget"
            );
            if let Some(crate::exception::Dispatch::Handler(pc)) = targets.get(&i.offset) {
                let next = block_at[pc];
                let mut exceptional = state.clone();
                exceptional.lexical.acc = VALUE;
                let changed = if let Some(entry) = &mut entries[next] {
                    entry.join(&exceptional)?
                } else {
                    entries[next] = Some(exceptional);
                    true
                };
                if changed && queued.insert(next) {
                    queue.push_back(next);
                }
            }
            transfer(&mut state, pos, block.instructions.start)?;
            let state_cost = state.lexical.registers.len()
                + state.lexical.frames.len()
                + state
                    .lexical
                    .frames
                    .iter()
                    .map(|f| f.slots.len())
                    .sum::<usize>()
                + state.initialized.len();
            if state_cost.saturating_mul(graph.blocks.len()) > 1_000_000 {
                return Err(crate::budget::memory_budget("context_state_memory_budget"));
            }
        }
        for &next in &graph.blocks[index].successors {
            let changed = if let Some(entry) = &mut entries[next] {
                entry.join(&state)?
            } else {
                entries[next] = Some(state.clone());
                true
            };
            if changed && queued.insert(next) {
                queue.push_back(next);
            }
        }
    }
    let mut result = Discovery {
        unsafe_module_slots: BTreeSet::new(),
        captures: BTreeMap::new(),
        derived_classes: BTreeSet::new(),
    };
    // All children share the same immutable export layout. Their definite
    // initialization and before-call facts still have separate storage.
    let mut snapshot_cost = module.slots.len();
    let mut hoist_budget = 1_000_000;
    let mut unsafe_environments = BTreeSet::new();
    let mut unsafe_module_slots = BTreeSet::new();
    for (index, block) in graph.blocks.iter().enumerate() {
        let Some(mut state) = entries[index].clone() else {
            continue;
        };
        control.check_entry(method.offset, &state.lexical, block.offset)?;
        for pos in block.instructions.clone() {
            let i = &instructions[pos];
            *visits += 1;
            ensure!(
                *visits <= MAX_DISCOVERY_VISITS,
                "context_instruction_budget"
            );
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            if name == "stlexvar" && state.lexical.acc != VALUE {
                let f = state
                    .lexical
                    .frame(u32::try_from(i.operand(0)?)?, u32::try_from(i.operand(1)?)?)?;
                if f.owner != method.offset || !renewals.private_restore(f.site, i.offset) {
                    unsafe_environments.insert((f.owner, f.site));
                }
            }
            if name == "stmodulevar" && state.lexical.acc != VALUE {
                unsafe_module_slots.insert(u32::try_from(i.operand(0)?)?);
            }
            if matches!(name, "definefunc" | "defineclasswithbuffer")
                || object_sites.contains(&i.offset)
            {
                if name == "defineclasswithbuffer"
                    && state.lexical.register(u32::try_from(
                        i.operands.last().context("class base")?.value,
                    )?) == VALUE
                {
                    result.derived_classes.insert(i.offset);
                }
                let stores = crate::bindings::HoistedStores::scan(
                    &instructions[pos..block.instructions.end],
                    &mut hoist_budget,
                )?;
                control.check_capture(method.offset, &state.lexical)?;
                let child_capture =
                    Capture::at_creation(&state.lexical, method.offset, &stores, scopes);
                let child_module = module.child(method.offset, &state.initialized, &stores);
                snapshot_cost += child_capture.storage_cost()
                    + state.initialized.len()
                    + child_module.before_call.len();
                if snapshot_cost > 1_000_000 {
                    return Err(crate::budget::memory_budget(
                        "context_snapshot_memory_budget",
                    ));
                }
                result
                    .captures
                    .insert(i.offset, (child_capture, child_module));
            }
            if matches!(name, "newlexenv" | "newlexenvwithname")
                && !scopes.contains_key(&i.offset)
                && discovery_block_in_cycle(graph, index)
            {
                unsafe_environments.insert((method.offset, i.offset));
            }
            transfer(&mut state, pos, block.instructions.start)?;
        }
    }
    result.captures.retain(|_, (capture, module)| {
        module
            .initialized
            .retain(|s| !unsafe_module_slots.contains(s));
        module
            .before_call
            .retain(|s, _| !unsafe_module_slots.contains(s));
        capture
            .environments()
            .iter()
            .all(|e| !unsafe_environments.contains(e))
    });
    result.unsafe_module_slots = unsafe_module_slots;
    Ok(result)
}

impl Serialize for Capture {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.facts().serialize(serializer)
    }
}

// Exception handlers can re-enter an allocation after its frame was popped.
// Such edges participate in discovery lifetime proofs, not only normal CFG flow.
fn discovery_block_in_cycle(graph: &Graph, start: usize) -> bool {
    let mut pending = vec![start];
    let mut seen = BTreeSet::new();
    while let Some(index) = pending.pop() {
        if !seen.insert(index) {
            continue;
        }
        let block = &graph.blocks[index];
        let end = graph.blocks.get(index + 1).map_or(u32::MAX, |b| b.offset);
        let mut successors = block.successors.clone();
        for site in &graph.throw_sites {
            if site.origin_pc >= block.offset
                && site.origin_pc < end
                && let crate::exception::Dispatch::Handler(pc) = site.target
                && let Some(next) = graph.blocks.iter().position(|b| b.offset == pc)
            {
                successors.push(next);
            }
        }
        for next in successors {
            if next == start {
                return true;
            }
            pending.push(next);
        }
    }
    false
}

#[cfg(test)]
mod class_self_tests {
    use super::*;
    use crate::{cfg::Block, exception::Dispatch, isa::Isa};

    #[test]
    fn certificate_is_class_private_and_rejects_foreign_mixed_internal_or_repeated_frames() {
        let method = Method {
            offset: 42,
            name: "owner".into(),
            class_name: "record".into(),
            index_data: 0,
            debug_info_offset: None,
            annotations: vec![],
            code: Some(Code {
                num_vregs: 1,
                num_args: 3,
                bytes: vec![9, 1, 112, 97, 0, 53, 0, 1, 0, 0, 0, 0, 0, 0, 61, 0, 101].into(),
                tries: vec![],
            }),
        };
        let instructions = Isa::load()
            .unwrap()
            .decode(&method.code.as_ref().unwrap().bytes.read().unwrap())
            .unwrap();
        // Successful fallthrough after a MayThrow class instruction is legitimate.
        let graph = Graph {
            blocks: vec![
                Block {
                    offset: 0,
                    instructions: 0..4,
                    successors: vec![1],
                },
                Block {
                    offset: 14,
                    instructions: 4..6,
                    successors: vec![],
                },
            ],
            throw_sites: vec![],
        };
        let capture = Capture {
            frames: vec![Frame {
                receiver_slots: BTreeSet::new(),
                home_slot: None,
                owner: 42,
                site: 0,
                iteration_pc: None,
                size: 1,
                slots: BTreeMap::new(),
                before_call: BTreeMap::new(),
            }],
        };
        let (certified, origins) = capture.for_class(&method, &instructions, &graph, 5);
        assert_eq!(origins.len(), 1);
        assert_eq!(certified.facts()[0].initialized_slots, vec![0]);
        assert!(capture.facts()[0].initialized_slots.is_empty());
        for return_opcode in [100, 101] {
            let mut bytes = method.code.as_ref().unwrap().bytes.read().unwrap();
            bytes.insert(14, return_opcode);
            let early_return = Isa::load().unwrap().decode(&bytes).unwrap();
            let early_return_graph = Graph::build(&early_return).unwrap();
            let (unchanged, origins) =
                capture.for_class(&method, &early_return, &early_return_graph, 5);
            assert!(origins.is_empty());
            assert!(unchanged.facts()[0].initialized_slots.is_empty());
        }
        for kind in [VALUE, VALUE | HOLE, ENV, BASE_HOLE] {
            let mut changed = capture.clone();
            changed.frames[0].slots.insert(0, kind);
            let (_, origins) = changed.for_class(&method, &instructions, &graph, 5);
            assert!(origins.is_empty());
        }
        let mut foreign = capture.clone();
        foreign.frames[0].owner = 7;
        assert!(
            foreign
                .for_class(&method, &instructions, &graph, 5)
                .1
                .is_empty()
        );
        let mut handler_entry = graph.clone();
        handler_entry.throw_sites.push(crate::cfg::ThrowSite {
            origin_pc: 5,
            target: Dispatch::Handler(14),
        });
        assert!(
            capture
                .for_class(&method, &instructions, &handler_entry, 5)
                .1
                .is_empty()
        );
        let mut exception_cycle = graph.clone();
        exception_cycle.throw_sites.push(crate::cfg::ThrowSite {
            origin_pc: 16,
            target: Dispatch::Handler(0),
        });
        assert!(
            capture
                .for_class(&method, &instructions, &exception_cycle, 5)
                .1
                .is_empty()
        );
        let mut normal_cycle = graph.clone();
        normal_cycle.blocks[1].successors.push(0);
        assert!(
            capture
                .for_class(&method, &instructions, &normal_cycle, 5)
                .1
                .is_empty()
        );
    }
}

#[cfg(test)]
mod deferred_guard_tests {
    use super::*;
    use crate::abc::{Catch, TryRegion};

    fn proof(bytes: &[u8], start: u32, length: u32, handler: u32) -> BTreeSet<u32> {
        let code = Code {
            num_vregs: 2,
            num_args: 3,
            bytes: bytes.to_vec().into(),
            tries: vec![TryRegion {
                start,
                length,
                catches: vec![Catch {
                    type_index: 0,
                    handler_pc: handler,
                    code_size: 0,
                }],
            }],
        };
        let instructions = crate::isa::Isa::load().unwrap().decode(bytes).unwrap();
        let layout = crate::exception::ExceptionLayout::new(&code, &instructions).unwrap();
        guarded_deferred_loads(Some(&code), &layout, &instructions).unwrap()
    }

    #[test]
    fn moving_deferred_check_preserves_handler_register_prestate_and_dispatch() {
        // ldlexvar; sta r0; explicit guard; return; handler reads r0.
        // Moving the throw would leave r0's previous value visible to this catch.
        assert!(proof(&[60, 0, 97, 0, 254, 9, 0, 0, 100, 96, 0, 100], 0, 8, 9).is_empty());
        // Overwriting the copy before any use makes its previous value unobservable.
        assert!(
            proof(
                &[60, 0, 97, 0, 254, 9, 0, 0, 100, 97, 0, 96, 0, 100],
                0,
                8,
                9
            )
            .contains(&0)
        );
        // A guard protected by a handler cannot be moved to an unprotected load.
        assert!(proof(&[60, 0, 254, 9, 0, 0, 100, 101], 2, 4, 7).is_empty());
        // Neither calls nor branches may separate a deferred load from its guard.
        assert!(proof(&[60, 0, 41, 0, 254, 9, 0, 0, 100, 101], 0, 8, 9).is_empty());
        assert!(proof(&[60, 0, 77, 2, 254, 9, 0, 0, 100, 101], 0, 8, 9).is_empty());
    }

    #[test]
    fn adjacent_regions_with_the_same_handler_do_not_authorize_a_moved_throw() {
        let instructions = crate::isa::Isa::load()
            .unwrap()
            .decode(&[60, 0, 254, 9, 0, 0, 100, 101])
            .unwrap();
        let layout = crate::exception::ExceptionLayout {
            regions: vec![
                crate::exception::Region {
                    start: 0,
                    end: 2,
                    handler: 7,
                    handler_end: 7,
                },
                crate::exception::Region {
                    start: 2,
                    end: 6,
                    handler: 7,
                    handler_end: 7,
                },
            ],
        };
        assert_eq!(layout.dispatch(0), layout.dispatch(2));
        assert!(crate::bindings::GuardTiming::new(None, &layout, &instructions).equivalent(0));
        assert!(
            guarded_deferred_loads(None, &layout, &instructions)
                .unwrap()
                .is_empty()
        );
    }
}
