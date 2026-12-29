//! Validated class buffers. Every serialized member must be accounted for.
mod constructor;

use crate::{
    abc::{Abc, Method},
    isa::{Instruction, OperandKind},
    metadata::{Literal, LiteralMethodKind},
};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, serde::Serialize)]
pub struct Member {
    pub key: String,
    pub method: u32,
    pub kind: LiteralMethodKind,
    pub length: u32,
    pub is_static: bool,
}
pub(crate) struct Definition {
    pub constructor: u32,
    pub length: u32,
    pub members: Vec<Member>,
}

pub(crate) fn reference(
    abc: &Abc,
    owner: &Method,
    instruction: &Instruction,
    kind: OperandKind,
) -> Result<u32> {
    let operand = instruction
        .operands
        .iter()
        .find(|o| o.kind == kind)
        .context("class reference operand")?;
    abc.resolve_id(owner, u32::try_from(operand.value)?)
}

/// The ordinary class buffer and the prefix of a shared class buffer have
/// exactly the same serialized layout. Keep structural facts even when the
/// member kind or property name has no source lowering.
pub(crate) fn decode_members(values: &[Literal]) -> Result<Vec<Member>> {
    let (Literal::Integer(instance_count), members) = values
        .split_last()
        .context("invalid_class_buffer: empty literal")?
    else {
        anyhow::bail!("invalid_class_buffer: missing instance member count");
    };
    ensure!(
        members.len().is_multiple_of(3),
        "invalid_class_buffer: expected key/method/length triples"
    );
    let count = usize::try_from(*instance_count)
        .context("invalid_class_buffer: negative instance count")?;
    ensure!(
        count <= members.len() / 3,
        "invalid_class_buffer: instance count exceeds members"
    );
    members
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .map(|(index, triple)| {
            let [
                Literal::String(key),
                Literal::Method { offset, kind },
                Literal::MethodAffiliate(length),
            ] = triple
            else {
                anyhow::bail!("unsupported_class_member: expected string/method/affiliate triple");
            };
            Ok(Member {
                key: key.clone(),
                method: *offset,
                kind: *kind,
                length: u32::from(*length),
                is_static: index >= count,
            })
        })
        .collect()
}

pub(crate) fn validate_members(members: &[Member]) -> Result<()> {
    let mut keys = std::collections::BTreeSet::new();
    for member in members {
        ensure!(
            member.kind == LiteralMethodKind::Method,
            "unsupported_class_member: expected ordinary method"
        );
        // The class prototype is a non-configurable own property; an instance
        // constructor entry would replace the runtime's implicit constructor link.
        ensure!(
            !(member.is_static && matches!(member.key.as_str(), "prototype" | "name" | "length")),
            "unsupported_class_key: static prototype/name/length"
        );
        ensure!(
            member.is_static || member.key != "constructor",
            "unsupported_class_key: instance constructor"
        );
        ensure!(
            keys.insert((member.is_static, &member.key)),
            "unsupported_class_key: duplicate member"
        );
    }
    Ok(())
}

pub(crate) fn parse(abc: &Abc, owner: &Method, instruction: &Instruction) -> Result<Definition> {
    let values = abc.literals(reference(abc, owner, instruction, OperandKind::LiteralId)?)?;
    let members = decode_members(&values)?;
    validate_members(&members)?;
    Ok(Definition {
        constructor: reference(abc, owner, instruction, OperandKind::MethodId)?,
        length: u32::try_from(instruction.operand(3)?)?,
        members,
    })
}

/// The role is supplied only by a validated class definition, never inferred from
/// method names or a standalone FunctionKind field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Role {
    #[default]
    Function,
    /// Non-arrow function installed by a validated DEFINEFUNC site.
    Ordinary,
    Constructor,
    DerivedConstructor,
    Method,
    /// A method installed separately onto a verified class or prototype.
    InstalledMethod(u32),
    InstalledArrow(u32),
    /// An arrow inherits its enclosing class method's home object.
    HomeArrow(u32),
    /// A direct constructor or method with its verified class identity.
    SendableMember(u32),
    SendableDerivedConstructor(u32),
}

impl Role {
    pub(crate) fn for_child(self, method: u32, arrow: bool) -> Self {
        if !arrow {
            return Self::Function;
        }
        match self {
            Self::Constructor | Self::DerivedConstructor | Self::Method => Self::HomeArrow(method),
            Self::InstalledMethod(owner) => Self::InstalledArrow(owner),
            Self::HomeArrow(_) | Self::InstalledArrow(_) => self,
            _ => Self::Function,
        }
    }

    pub(crate) fn has_new_target(self) -> bool {
        !matches!(
            self,
            Self::Function | Self::HomeArrow(_) | Self::InstalledArrow(_)
        )
    }

    pub(crate) fn installed_home(self) -> Option<String> {
        match self {
            Self::InstalledArrow(owner) | Self::InstalledMethod(owner) => {
                Some(format!("__abc_home_{owner:x}"))
            }
            _ => None,
        }
    }

    pub(crate) fn sendable(self) -> bool {
        matches!(
            self,
            Self::SendableMember(_) | Self::SendableDerivedConstructor(_)
        )
    }

    pub(crate) fn derived(self) -> bool {
        matches!(
            self,
            Self::DerivedConstructor | Self::SendableDerivedConstructor(_)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Unknown,
    Function,
    ArgumentArray,
    This(u32),
    Object,
    Primitive,
    Undefined,
    // A certified outer receiver; it need not be this function's native this.
    CapturedThis,
    // Identity with the home method's this in an arrow. Unlike the
    // derived receiver certificate, this alone never proves non-null.
    HomeThis { initialized: bool },
}

pub(crate) struct Recovery {
    pub instructions: Vec<Instruction>,
    pub overrides: std::collections::BTreeMap<u32, Vec<crate::ir::Statement>>,
    pub captured_receiver: Option<(u32, u32)>,
    pub home_receiver: Option<(u32, u32)>,
    pub deferred_arrows: std::collections::BTreeSet<u32>,
    pub class_homes: std::collections::BTreeSet<u32>,
}

/// Only a single immutable entry-frame store can establish this fact.
/// Competing stores from nested functions are rejected by lexical recovery.
fn method_receiver_slot(
    ins: &[Instruction],
    graph: &crate::cfg::Graph,
    hidden: i64,
    object_sites: &std::collections::BTreeSet<u32>,
) -> Option<(u32, u32)> {
    let mut frames = ins.iter().enumerate().filter(|(_, i)| {
        matches!(
            i.name.strip_prefix("wide.").unwrap_or(&i.name),
            "newlexenv" | "newlexenvwithname" | "poplexenv"
        )
    });
    let (position, frame) = frames.next()?;
    if frames.next().is_some()
        || frame.name == "poplexenv"
        || ins.iter().any(|i| crate::flow::writes_register(i, hidden))
    {
        return None;
    }
    let entry = &ins[graph.blocks.first()?.instructions.clone()];
    let store = entry.windows(2).enumerate().find_map(|(n, pair)| {
        (n > position
            && pair[0].name == "lda"
            && pair[0].operand(0).ok() == Some(hidden)
            && pair[1].name == "stlexvar"
            && pair[1].operand(0).ok() == Some(0))
        .then_some(n + 1)
    })?;
    let slot = entry[store].operand(1).ok()?;
    for (n, i) in ins.iter().enumerate() {
        if n < store
            && (object_sites.contains(&i.offset)
                || matches!(
                    i.name.as_str(),
                    "definefunc" | "definemethod" | "defineclasswithbuffer"
                ))
        {
            return None;
        }
        if matches!(
            i.name.as_str(),
            "stlexvar" | "wide.stlexvar" | "ldlexvar" | "wide.ldlexvar"
        ) && i.operand(0).ok()? == 0
            && i.operand(1).ok()? == slot
            && (n < store || (i.name.contains("stlexvar") && n != store))
        {
            return None;
        }
    }
    Some((frame.offset, u32::try_from(slot).ok()?))
}

/// The defining constructor must actually pass the arrow to super.
/// Follow only local aliases and loads up to that call, with no alternate
/// entry. Once super succeeds, the captured slot must be published before
/// another user operation can reenter the callback.
fn super_argument(
    ins: &[Instruction],
    start: usize,
    locals: i64,
    slot: i64,
    entries: &std::collections::BTreeSet<u32>,
) -> Result<bool> {
    let mut aliases = std::collections::BTreeSet::new();
    let mut in_acc = true;
    for (index, i) in ins.iter().enumerate().skip(start + 1).take(64) {
        if entries.contains(&i.offset) {
            return Ok(false);
        }
        match i.name.strip_prefix("wide.").unwrap_or(&i.name) {
            "lda" => in_acc = aliases.contains(&i.operand(0)?),
            "ldlexvar" => in_acc = false,
            "mov" | "sta" => {
                let dest = i.operand(0)?;
                if !(0..locals).contains(&dest) {
                    return Ok(false);
                }
                let source = if i.name == "sta" {
                    in_acc
                } else {
                    aliases.contains(&i.operand(1)?)
                };
                if source {
                    aliases.insert(dest);
                } else {
                    aliases.remove(&dest);
                }
            }
            "supercallthisrange" => {
                let base = i.operands.last().context("super range base")?.value;
                let count = i.operand(usize::from(!i.name.starts_with("wide.")))?;
                if !aliases
                    .iter()
                    .any(|&r| r >= base && r < base.saturating_add(count))
                {
                    return Ok(false);
                }
                let Some([save, _, _, reload, rest @ ..]) = ins.get(index + 1..) else {
                    return Ok(false);
                };
                if save.name != "sta"
                    || reload.name != "lda"
                    || reload.operand(0)? != save.operand(0)?
                {
                    return Ok(false);
                }
                let mut end = index + 5;
                if let [store, load, ..] = rest
                    && store.name == "sta"
                    && load.name == "lda"
                    && store.operand(0)? == load.operand(0)?
                    && (0..locals).contains(&store.operand(0)?)
                {
                    end += 2;
                }
                return Ok(ins.get(end).is_some_and(|i| {
                    i.name == "stlexvar"
                        && i.operand(0).ok() == Some(0)
                        && i.operand(1).ok() == Some(slot)
                }) && !ins[index + 1..=end]
                    .iter()
                    .any(|i| entries.contains(&i.offset)));
            }
            "nop" => {}
            _ => return Ok(false),
        }
    }
    Ok(false)
}

/// After eliding the mode-1 guard the accumulator still contains the
/// constructed object, not the previous receiver. Follow only forward
/// transfers and ACC-independent copies to a definite overwrite.
fn overwrites_guard_input(ins: &[Instruction], mut pos: usize) -> bool {
    for _ in 0..32 {
        let Some(i) = ins.get(pos) else { return false };
        if i.acc == crate::isa::AccEffect::Write {
            return true;
        }
        match i.name.as_str() {
            "mov" | "nop" => pos += 1,
            "jmp" => {
                let Ok(pc) = crate::cfg::jump_target(i) else {
                    return false;
                };
                let Ok(next) = ins.binary_search_by_key(&pc, |op| op.offset) else {
                    return false;
                };
                if next <= pos {
                    return false;
                }
                pos = next;
            }
            _ => return false,
        }
    }
    false
}

/// A terminal mode-0 guard of the current receiver is native JS
/// 'return this' even if only some paths executed super. A stale copy
/// (including the uninitialized value after super) does not qualify.
fn receiver_return(block: &[Instruction]) -> Option<i64> {
    let (load, guard) = match block {
        [load, guard, ret] if ret.name == "return" => (load, guard),
        [load, guard, reload, ret]
            if reload.name == "lda"
                && ret.name == "return"
                && reload.operand(0).ok()? == load.operand(0).ok()? =>
        {
            (load, guard)
        }
        _ => return None,
    };
    (load.name == "lda"
        && guard.name == "throw.ifsupernotcorrectcall"
        && guard.operand(0).ok()? == 0)
        .then(|| load.operand(0).ok())
        .flatten()
}

/// Fuse only the compiler's effect-free gap between constructing the superclass
/// result and checking/binding this. Native super binds this itself; moving that
/// binding over any observable instruction would change exception timing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn recover(
    abc: &Abc,
    method: &Method,
    code: &crate::abc::Code,
    instructions: &[Instruction],
    graph: &crate::cfg::Graph,
    role: Role,
    capture: &crate::lexical::Capture,
    object_sites: &std::collections::BTreeSet<u32>,
    iterations: &crate::iteration::Iterations,
) -> Result<Recovery> {
    use crate::ir::{Expr, Statement, Stmt};
    use crate::isa::AccEffect;
    use std::collections::{BTreeMap, BTreeSet};
    let mut result = Recovery {
        class_homes: prove_method_homes(abc, method, instructions, graph)?,
        instructions: instructions.to_vec(),
        overrides: BTreeMap::new(),
        captured_receiver: None,
        home_receiver: None,
        deferred_arrows: BTreeSet::new(),
    };
    let derived = role.derived();
    let flow = derived
        .then(|| constructor::Flow::new(instructions, graph))
        .transpose()?;
    let hidden_this = i64::from(code.num_vregs + 2);
    let mut registers = BTreeMap::new();
    let forwarding = instructions.iter().any(|i| {
        matches!(
            i.name.as_str(),
            "callruntime.supercallforwardallargs" | "supercallspread"
        )
    });
    if forwarding {
        registers.insert(i64::from(code.num_vregs), Value::Function);
    }
    registers.insert(hidden_this, Value::This(if derived { 0 } else { 1 }));
    // An owned captured receiver starts as Ark Hole. Its only permitted stores
    // are the erased compiler seed and the result of the unique native super.
    let captured_slot = if derived {
        instructions.windows(2).find_map(|pair| {
            (pair[0].name == "lda"
                && pair[0].operand(0).ok() == Some(hidden_this)
                && pair[1].name == "stlexvar"
                && pair[1].operand(0).ok() == Some(0))
            .then(|| pair[1].operand(1).ok())
            .flatten()
        })
    } else {
        None
    };
    if captured_slot.is_some() {
        ensure!(
            instructions
                .iter()
                .filter(|i| matches!(
                    i.name.as_str(),
                    "newlexenv"
                        | "newlexenvwithname"
                        | "wide.newlexenv"
                        | "wide.newlexenvwithname"
                        | "poplexenv"
                ))
                .count()
                == 1
                && instructions
                    .iter()
                    .position(|i| matches!(i.name.as_str(), "newlexenv" | "newlexenvwithname"))
                    .is_some_and(|n| n < instructions
                        .iter()
                        .position(|i| i.name == "stlexvar")
                        .unwrap()),
            "unsupported_super_protocol: captured receiver requires one owned environment"
        );
    }
    if let Some(slot) = captured_slot {
        result.captured_receiver = Some((
            instructions
                .iter()
                .find(|i| matches!(i.name.as_str(), "newlexenv" | "newlexenvwithname"))
                .unwrap()
                .offset,
            u32::try_from(slot)?,
        ));
    }
    // Ordinary class methods can store this in a local lexical frame.
    // This proves identity, not that a borrowed method was called with
    // a non-null receiver. Only a constructor proves initialization.
    if matches!(
        role,
        Role::Method | Role::Constructor | Role::InstalledMethod(_)
    ) {
        result.home_receiver = method_receiver_slot(instructions, graph, hidden_this, object_sites);
    }
    let inherited_home = if let Role::HomeArrow(owner) | Role::InstalledArrow(owner) = role {
        capture.home_receiver(owner)
    } else {
        None
    };
    // A function may allocate local frames before using an outer
    // certified receiver. Translate lexical depth only for unconditional
    // entry allocations. A later push/pop needs per-PC stack facts.
    let mut outer_receivers = capture.proven_receiver_slots();
    let mut local_depth = 0;
    let stable_depth = (outer_receivers.is_empty() && inherited_home.is_none())
        || !instructions.iter().enumerate().any(|(pos, i)| {
            match i.name.strip_prefix("wide.").unwrap_or(&i.name) {
                "newlexenv" | "newlexenvwithname" => !graph.blocks[0].instructions.contains(&pos),
                "poplexenv" => true,
                _ => false,
            }
        });
    if !stable_depth {
        outer_receivers.clear();
    }
    let inherited_home = inherited_home.filter(|_| stable_depth);
    let deferred_home = matches!(role, Role::HomeArrow(owner) if capture.deferred_home(owner));
    let mut receiver_slot = Value::This(0);
    let mut acc = Value::Unknown;
    let mut epoch = if derived { 0 } else { 1 };
    let starts: BTreeSet<_> = flow.as_ref().map_or_else(
        || graph.blocks.iter().map(|b| b.offset).collect(),
        |f| f.starts.clone(),
    );
    let mut removed = BTreeSet::new();
    let mut forwarding_prefix = true;
    let get =
        |registers: &BTreeMap<i64, Value>, n| registers.get(&n).copied().unwrap_or(Value::Unknown);
    let erase = |result: &mut Recovery, index: usize| {
        result.overrides.insert(instructions[index].offset, vec![]);
        result.instructions[index].name = "nop".into();
        result.instructions[index].operands.clear();
        result.instructions[index].acc = AccEffect::None;
    };
    // Forward edges propagate equal facts. Loop headers forget changing
    // aliases up front. A throw transfers the frame but replaces ACC.
    let mut exits = Vec::<(BTreeMap<i64, Value>, Value, u32, Value)>::new();
    let mut saved_registers = 0usize;
    let mut loop_budget = 1_000_000;
    for (block_index, block) in graph.blocks.iter().enumerate() {
        if let Some(flow) = &flow
            && block_index != 0
        {
            let entry = &flow.entries[block_index];
            let mut predecessors = entry.predecessors();
            let Some((first, exceptional)) = predecessors.next() else {
                // O0/O2 retain unreachable rethrow stubs and dead
                // IteratorClose result checks. Only a proved private
                // protocol can be skipped without a receiver input.
                let body = &instructions[block.instructions.clone()];
                ensure!(
                    body.iter().all(|i| iterations.contains(i.offset)
                        && !i.name.contains("super")
                        && !i.name.contains("thisby")
                        && !matches!(
                            i.name.as_str(),
                            "ldthis"
                                | "definefunc"
                                | "definemethod"
                                | "defineclasswithbuffer"
                                | "stlexvar"
                                | "wide.stlexvar"
                        ))
                        || matches!(body, [save, load, throw] if save.name == "sta" && load.name == "lda"
                        && throw.name == "throw" && save.operand(0)? == load.operand(0)?
                        && (0..i64::from(code.num_vregs)).contains(&save.operand(0)?)
                        && code.tries.iter().any(|t| t.catches.iter().any(|c| c.handler_pc == save.offset)
                            && crate::exception::isolated_rethrow(code, instructions, t) == Some(throw.offset))),
                    "unsupported_derived_control_flow: unreachable constructor block"
                );
                exits.push((BTreeMap::new(), Value::Unknown, 0, Value::Unknown));
                continue;
            };
            (registers, acc, epoch, receiver_slot) = exits[first].clone();
            if exceptional {
                acc = Value::Unknown;
            }
            if captured_slot.is_none()
                && entry.throws.is_empty()
                && block.successors.is_empty()
                && entry.ordinary.iter().any(|&p| exits[p].2 != epoch)
                && let Some(r) = receiver_return(&instructions[block.instructions.clone()])
                && entry.ordinary.iter().all(|&p| {
                    let (state, _, version, _) = &exits[p];
                    *version <= 1 && get(state, r) == Value::This(*version)
                })
            {
                let load = block.instructions.start;
                result.overrides.insert(
                    instructions[load].offset,
                    vec![Statement::at(
                        instructions[load].offset,
                        Stmt::Assign {
                            target: Expr::name("__abc_acc"),
                            value: Expr::This,
                        },
                    )],
                );
                result.instructions[load].name = "ldthis".into();
                result.instructions[load].operands.clear();
                for at in load + 1..block.instructions.end - 1 {
                    erase(&mut result, at);
                }
                exits.push((BTreeMap::new(), Value::Unknown, 0, Value::Unknown));
                continue;
            }
            for (previous, exceptional) in predecessors {
                let (incoming, incoming_acc, incoming_epoch, incoming_slot) = &exits[previous];
                let incoming_acc = if exceptional {
                    &Value::Unknown
                } else {
                    incoming_acc
                };
                ensure!(
                    epoch == *incoming_epoch && receiver_slot == *incoming_slot,
                    "unsupported_derived_control_flow: inconsistent super initialization at join"
                );
                for r in registers.keys().chain(incoming.keys()) {
                    let left = get(&registers, *r);
                    let right = get(incoming, *r);
                    ensure!(
                        left == right
                            || !matches!(left, Value::This(0) | Value::Function)
                                && !matches!(right, Value::This(0) | Value::Function),
                        "unsupported_derived_control_flow: internal receiver alias differs at join"
                    );
                }
                ensure!(
                    acc == *incoming_acc
                        || !matches!(acc, Value::This(0) | Value::Function)
                            && !matches!(*incoming_acc, Value::This(0) | Value::Function),
                    "unsupported_derived_control_flow: internal accumulator receiver differs at join"
                );
                registers.retain(|r, value| incoming.get(r) == Some(value));
                if acc != *incoming_acc {
                    acc = Value::Unknown;
                }
            }
            ensure!(
                entry.throws.is_empty()
                    || epoch == 1 && (captured_slot.is_none() || receiver_slot == Value::This(1)),
                "unsupported_derived_control_flow: handler before receiver initialization"
            );
            if entry.latch.is_some() {
                ensure!(
                    !forwarding
                        && epoch == 1
                        && (captured_slot.is_none() || receiver_slot == Value::This(1)),
                    "unsupported_derived_control_flow: loop before receiver initialization"
                );
                entry.restrict_loop(
                    instructions,
                    graph,
                    block.instructions.start,
                    &mut registers,
                    &mut acc,
                    &mut loop_budget,
                )?;
            }
        }
        for index in block.instructions.clone() {
            let i = &instructions[index];
            if removed.contains(&index) {
                continue;
            }
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            if (!outer_receivers.is_empty() || inherited_home.is_some())
                && matches!(name, "newlexenv" | "newlexenvwithname")
            {
                local_depth += 1;
            }
            let forward_all = name == "callruntime.supercallforwardallargs";
            let spread = name == "supercallspread";
            if forwarding && !matches!(name, "mov" | "sta" | "lda") && !forward_all && !spread {
                ensure!(
                    (!matches!(i.acc, AccEffect::Read | AccEffect::ReadWrite)
                        || acc != Value::Function)
                        && i.operands.iter().all(|o| o.kind != OperandKind::Register
                            || get(&registers, o.value) != Value::Function),
                    "unsupported_super_protocol: constructor function escapes"
                );
            }
            if forward_all {
                ensure!(
                    forwarding_prefix && get(&registers, i.operand(0)?) == Value::Function,
                    "unsupported_super_protocol: forwarding requires original constructor and untouched arguments"
                );
            } else if forwarding_prefix {
                forwarding_prefix = match name {
                    "nop" => true,
                    // The only effects before generated forwarding may
                    // be the owned environment and its private Hole seed.
                    // Both are checked against the unique receiver slot.
                    "newlexenv" | "newlexenvwithname" => captured_slot.is_some(),
                    "stlexvar" => {
                        captured_slot.is_some()
                            && epoch == 0
                            && acc == Value::This(0)
                            && i.operand(0)? == 0
                            && Some(i.operand(1)?) == captured_slot
                    }
                    "mov" | "sta" => (0..i64::from(code.num_vregs)).contains(&i.operand(0)?),
                    "lda" => true,
                    _ => false,
                };
            }
            if starts.contains(&i.offset) && index != 0 && !derived {
                registers.clear();
                registers.insert(hidden_this, Value::This(1));
                acc = Value::Unknown;
            }
            if derived
                && let Some(slot) = captured_slot
                && !matches!(receiver_slot, Value::This(1..))
                && (object_sites.contains(&i.offset)
                    || matches!(
                        name,
                        "definefunc" | "definemethod" | "defineclasswithbuffer"
                    ))
            {
                ensure!(
                    epoch == 0
                        && name == "definefunc"
                        && abc
                            .method(reference(abc, method, i, OperandKind::MethodId)?)
                            .is_some_and(|m| matches!(m.function_kind(), 2 | 6))
                        && super_argument(
                            instructions,
                            index,
                            i64::from(code.num_vregs),
                            slot,
                            &starts
                        )?,
                    "unsupported_super_protocol: closure captures uninitialized receiver"
                );
                result.deferred_arrows.insert(i.offset);
            }
            if derived
                && acc == Value::This(0)
                && matches!(i.acc, AccEffect::Read | AccEffect::ReadWrite)
                && !matches!(name, "sta" | "stlexvar" | "throw.ifsupernotcorrectcall")
            {
                anyhow::bail!(
                    "unsupported_super_protocol: uninitialized accumulator receiver escapes"
                );
            }
            if derived && (name.starts_with("ldthisby") || name.starts_with("stthisby")) {
                ensure!(
                    epoch != 0 && get(&registers, hidden_this) == Value::This(epoch),
                    "unsupported_super_protocol: implicit receiver is uninitialized or stale"
                );
            }
            if derived && matches!(name, "callrange" | "callthisrange" | "newobjrange") {
                let count = i.operand(usize::from(!i.name.starts_with("wide.")))?
                    + i64::from(name == "callthisrange");
                let start = i.operands.last().context("receiver range")?.value;
                ensure!(
                    (0..=65536).contains(&count)
                        && start >= 0
                        && start + count <= i64::from(code.num_vregs + code.num_args),
                    "register range out of bounds"
                );
                for n in start..start + count {
                    ensure!(
                        !matches!(get(&registers, n), Value::This(0) | Value::Function),
                        "unsupported_super_protocol: uninitialized receiver escapes through register range"
                    );
                }
            }
            if spread {
                // The runtime obtains the base from the constructor in
                // ACC and iterates a materialized JSArray. No other
                // function or arbitrary array-like operand qualifies.
                ensure!(
                    acc == Value::Function
                        && get(&registers, i.operand(1)?) == Value::ArgumentArray,
                    "unsupported_super_protocol: unverified forwarding or captured constructor"
                );
            }
            if name == "supercallthisrange" || forward_all || spread {
                ensure!(
                    derived,
                    "unsupported_super_context: constructor call outside derived constructor"
                );
                let tail = instructions
                    .get(index + 1..index + 4)
                    .context("unsupported_super_protocol: truncated binding sequence")?;
                ensure!(
                    tail[0].name == "sta"
                        && (tail[1].name == "lda"
                            || (captured_slot.is_some() && tail[1].name == "ldlexvar"))
                        && tail[2].name == "throw.ifsupernotcorrectcall"
                        && tail[2].operand(0)? == 1,
                    "unsupported_super_protocol: expected saved result, this check, restored result"
                );
                // Erasing the old receiver load changes ACC. It must be overwritten
                // before any subsequent observation (O2 may load a branch operand).
                ensure!(
                    overwrites_guard_input(instructions, index + 4)
                        && (!forward_all
                            || instructions
                                .get(index + 4)
                                .is_some_and(|next| next.name == "lda"
                                    && next.operand(0).ok() == tail[0].operand(0).ok())),
                    "unsupported_super_protocol: expected saved result or overwritten accumulator"
                );
                ensure!(
                    tail.iter().all(|x| !starts.contains(&x.offset)),
                    "unsupported_super_protocol: branch enters binding sequence"
                );
                let saved = tail[0].operand(0)?;
                ensure!(
                    saved < i64::from(code.num_vregs) && saved >= 0,
                    "unsupported_super_protocol: invalid result register"
                );
                ensure!(
                    (if tail[1].name == "ldlexvar" {
                        ensure!(
                            tail[1].operand(0)? == 0 && Some(tail[1].operand(1)?) == captured_slot,
                            "unsupported_super_protocol: duplicate check tests foreign slot"
                        );
                        receiver_slot
                    } else {
                        get(&registers, tail[1].operand(0)?)
                    }) == Value::This(epoch),
                    "unsupported_super_protocol: duplicate check does not test current this binding"
                );
                ensure!(
                    tail[1].name == "ldlexvar" || saved != tail[1].operand(0)?,
                    "unsupported_super_protocol: saved result overwrites receiver"
                );
                if !forward_all && !spread {
                    let count = i.operand(usize::from(!i.name.starts_with("wide.")))?;
                    let start = i.operands.last().context("super arguments")?.value;
                    ensure!(
                        (0..=65535).contains(&count)
                            && start >= 0
                            && start + count <= i64::from(code.num_vregs + code.num_args),
                        "super register range out of bounds"
                    );
                    for n in start..start + count {
                        ensure!(
                            !matches!(get(&registers, n), Value::This(0) | Value::Function),
                            "unsupported_super_protocol: uninitialized receiver passed to super"
                        );
                    }
                }
                if captured_slot.is_some() {
                    ensure!(
                        epoch == 0,
                        "unsupported_super_protocol: captured receiver has multiple super calls"
                    );
                }
                forwarding_prefix = false;
                epoch += 1;
                acc = Value::This(epoch);
                // Keep the saved result and restored accumulator; remove only the old
                // receiver read and guard already performed by native super().
                for at in [index + 2, index + 3] {
                    erase(&mut result, at);
                    removed.insert(at);
                }
                continue;
            }
            if name.contains("supercall") {
                anyhow::bail!(
                    "unsupported_super_protocol: unverified forwarding or captured constructor"
                );
            }
            if name == "throw.ifsupernotcorrectcall" {
                ensure!(
                    (derived
                        || matches!(
                            acc,
                            Value::CapturedThis | Value::HomeThis { initialized: true }
                        ))
                        && i.operand(0)? == 0,
                    "unsupported_super_protocol: unpaired duplicate check or invalid mode"
                );
                match acc {
                    Value::This(0) if epoch == 0 => {
                        result.overrides.insert(
                            i.offset,
                            vec![Statement::at(
                                i.offset,
                                Stmt::Assign {
                                    target: Expr::name("__abc_acc"),
                                    value: Expr::This,
                                },
                            )],
                        );
                        result.instructions[index].name = "nop".into();
                        result.instructions[index].operands.clear();
                        result.instructions[index].acc = AccEffect::None;
                        // This path always throws; no successful return can follow.
                        acc = Value::Object;
                    }
                    Value::This(n) if n == epoch => erase(&mut result, index),
                    Value::Object
                    | Value::ArgumentArray
                    | Value::Primitive
                    | Value::CapturedThis
                    | Value::HomeThis { initialized: true } => erase(&mut result, index),
                    _ => anyhow::bail!("unsupported_super_protocol: unchecked receiver provenance"),
                }
                continue;
            }
            if matches!(
                name,
                "ldsuperbyname" | "ldsuperbyvalue" | "stsuperbyname" | "stsuperbyvalue"
            ) {
                ensure!(
                    !matches!(role, Role::Function | Role::Ordinary),
                    "unsupported_super_context: missing class home object"
                );
                let receiver = if name == "ldsuperbyname" {
                    acc
                } else {
                    let position = if name == "stsuperbyname" { 2 } else { 1 };
                    get(&registers, i.operand(position)?)
                };
                if name.ends_with("byvalue") {
                    let key = if name == "ldsuperbyvalue" {
                        acc
                    } else {
                        get(&registers, i.operand(2)?)
                    };
                    ensure!(
                        matches!(key, Value::Primitive | Value::Undefined),
                        "unsupported_super_key: coercion ordering requires a proven primitive key"
                    );
                }
                ensure!(
                    if matches!(role, Role::HomeArrow(_) | Role::InstalledArrow(_)) {
                        matches!(receiver, Value::HomeThis { .. })
                    } else {
                        receiver == Value::This(epoch) && epoch != 0
                    },
                    "unsupported_super_receiver: receiver is not proven native this"
                );
            }
            match name {
                "ldlexvar"
                    if result.home_receiver.is_some_and(|(_, slot)| {
                        i.operand(0).ok() == Some(0) && i.operand(1).ok() == Some(i64::from(slot))
                    }) =>
                {
                    acc = Value::This(1)
                }
                "ldlexvar"
                    if inherited_home.is_some_and(|(depth, slot)| {
                        i.operand(0).ok() == Some(depth + local_depth)
                            && i.operand(1).ok() == Some(slot)
                    }) =>
                {
                    if deferred_home {
                        // An arrow created before super captures the native
                        // binding. Reading it now throws until super returns.
                        // Cross no effect, branch entry, or observing catch.
                        let mut after = index + 1;
                        while after < block.instructions.end
                            && matches!(instructions[after].name.as_str(), "nop" | "sta")
                        {
                            let copy = &instructions[after];
                            ensure!(
                                copy.name == "nop"
                                    || (0..i64::from(code.num_vregs)).contains(&copy.operand(0)?),
                                "unsupported_super_protocol: receiver copied to an argument"
                            );
                            after += 1;
                        }
                        ensure!(
                            after < block.instructions.end
                                && instructions[after].name == "throw.ifsupernotcorrectcall"
                                && instructions[after].operand(0)? == 0
                                && !graph
                                    .throw_sites
                                    .iter()
                                    .any(|site| site.origin_pc == instructions[after].offset
                                        && site.target != crate::exception::Dispatch::Propagate),
                            "unsupported_super_protocol: deferred receiver requires an immediate mode-0 guard"
                        );
                        result.overrides.insert(
                            i.offset,
                            vec![Statement::at(
                                i.offset,
                                Stmt::Assign {
                                    target: Expr::name("__abc_acc"),
                                    value: Expr::This,
                                },
                            )],
                        );
                        result.instructions[index].name = "ldthis".into();
                        result.instructions[index].operands.clear();
                    }
                    acc = Value::HomeThis {
                        initialized: deferred_home
                            || inherited_home.is_some_and(|home| outer_receivers.contains(&home)),
                    }
                }
                "ldlexvar"
                    if captured_slot.is_some()
                        && i.operand(0)? == 0
                        && Some(i.operand(1)?) == captured_slot =>
                {
                    ensure!(
                        matches!(receiver_slot, Value::This(1..)),
                        "unsupported_super_protocol: read of uninitialized captured receiver"
                    );
                    acc = receiver_slot;
                }
                "ldlexvar"
                    if !derived
                        && outer_receivers.contains(&(
                            i.operand(0)?
                                .checked_sub(local_depth)
                                .context("invalid receiver depth")?,
                            i.operand(1)?,
                        )) =>
                {
                    acc = Value::CapturedThis
                }
                "stlexvar"
                    if captured_slot.is_some()
                        && i.operand(0)? == 0
                        && Some(i.operand(1)?) == captured_slot =>
                {
                    ensure!(
                        acc == Value::This(epoch),
                        "unsupported_super_protocol: arbitrary captured receiver assignment"
                    );
                    if epoch == 0 {
                        ensure!(
                            index > 0
                                && instructions[index - 1].name == "lda"
                                && instructions[index - 1].operand(0)? == hidden_this,
                            "unsupported_super_protocol: invalid captured receiver seed"
                        );
                        erase(&mut result, index);
                    } else {
                        ensure!(
                            receiver_slot == Value::This(0),
                            "unsupported_super_protocol: captured receiver reassignment"
                        );
                        receiver_slot = acc;
                    }
                }
                "stlexvar" if derived && acc == Value::This(0) => anyhow::bail!(
                    "unsupported_super_protocol: internal receiver escapes to lexical slot"
                ),
                "mov" | "sta" => {
                    let value = if name == "mov" {
                        get(&registers, i.operand(1)?)
                    } else {
                        acc
                    };
                    let target = i.operand(0)?;
                    if value == Value::Function {
                        ensure!(
                            (0..i64::from(code.num_vregs)).contains(&target),
                            "unsupported_super_protocol: constructor function escapes"
                        );
                        erase(&mut result, index);
                    }
                    if derived && (value == Value::This(0) || target == hidden_this) {
                        ensure!(
                            target < i64::from(code.num_vregs) || target == hidden_this,
                            "unsupported_super_protocol: internal this escapes to argument"
                        );
                        ensure!(
                            value == Value::This(epoch),
                            "unsupported_super_protocol: stale or arbitrary this assignment"
                        );
                        erase(&mut result, index);
                    }
                    registers.insert(target, value);
                }
                "lda" | "ldthis" => {
                    let source = if name == "ldthis" {
                        hidden_this
                    } else {
                        i.operand(0)?
                    };
                    acc = if derived && source == i64::from(code.num_vregs + 1) {
                        Value::Object
                    } else {
                        get(&registers, source)
                    };
                    if acc == Value::Function {
                        erase(&mut result, index);
                    }
                    if derived && acc == Value::This(0) {
                        ensure!(
                            epoch == 0
                                && instructions.get(index + 1).is_some_and(|next| {
                                    !starts.contains(&next.offset)
                                        && (next.name == "throw.ifsupernotcorrectcall"
                                            && next.operand(0).ok() == Some(0)
                                            || captured_slot.is_some()
                                                && next.name == "stlexvar"
                                                && next.operand(0).ok() == Some(0)
                                                && next.operand(1).ok() == captured_slot)
                                }),
                            "unsupported_super_protocol: unguarded or stale uninitialized this read"
                        );
                        erase(&mut result, index);
                    }
                }
                "createemptyarray" | "createarraywithbuffer" | "copyrestargs" if forwarding => {
                    acc = Value::ArgumentArray
                }
                "createemptyobject"
                | "createobjectwithbuffer"
                | "createemptyarray"
                | "createarraywithbuffer"
                | "newobjrange"
                | "defineclasswithbuffer"
                | "definefunc"
                | "definemethod" => acc = Value::Object,
                "ldai" | "fldai" | "ldbigint" | "lda.str" | "ldnull" | "ldtrue" | "ldfalse"
                | "ldnan" | "ldinfinity" => acc = Value::Primitive,
                "ldundefined" => acc = Value::Undefined,
                "return" if derived => ensure!(
                    matches!(
                        acc,
                        Value::Object | Value::ArgumentArray | Value::Primitive | Value::This(1..)
                    ),
                    "unsupported_derived_return: result may be undefined or an uninitialized receiver"
                ),
                "returnundefined" if derived => anyhow::bail!(
                    "unsupported_derived_return: implicit return lacks proven compiler receiver check"
                ),
                _ if matches!(i.acc, AccEffect::Write | AccEffect::ReadWrite) => {
                    acc = Value::Unknown
                }
                _ => {}
            }
            // Reads of uninitialized aliases through arithmetic, arguments, property
            // operations, or lexical stores cannot expose Ark's internal Hole in JS.
            if derived && !matches!(name, "mov" | "sta" | "lda" | "ldthis") {
                for operand in &i.operands {
                    if operand.kind == OperandKind::Register {
                        ensure!(
                            get(&registers, operand.value) != Value::This(0),
                            "unsupported_super_protocol: uninitialized receiver escapes"
                        );
                    }
                }
            }
        }
        if derived {
            saved_registers += registers.len();
            ensure!(
                saved_registers <= 1_000_000,
                "constructor_dataflow_state_budget"
            );
            exits.push((registers.clone(), acc, epoch, receiver_slot));
        }
    }
    Ok(result)
}

/// es2panda wraps the final receiver guard in an identity catch-all. O2
/// may retain a receiver reload in the protected range and a local save/reload
/// in the handler. Only these no-effect copies may accompany the guard/rethrow.
pub(crate) fn constructor_instructions<'a>(
    code: &crate::abc::Code,
    instructions: &'a [Instruction],
) -> Result<crate::exception::CheckedCode<'a>> {
    let mut checked = crate::exception::ExceptionLayout::checked(code, instructions)?;
    let Some(handler_pc) = checked.layout.regions.iter().map(|r| r.handler).max() else {
        return Ok(checked);
    };
    let handler_index = instructions
        .iter()
        .position(|i| i.offset == handler_pc)
        .context("unsupported_exception_region: missing rethrow handler")?;
    let handler = &instructions[handler_index..];
    let identity = match handler {
        [throw] => throw.name == "throw",
        [save, reload, throw] => {
            save.name == "sta"
                && reload.name == "lda"
                && throw.name == "throw"
                && save.operand(0)? == reload.operand(0)?
                && (0..i64::from(code.num_vregs)).contains(&save.operand(0)?)
        }
        _ => false,
    };
    ensure!(
        identity
            && handler
                .last()
                .is_some_and(|i| i.offset + i.size == code.bytes.len() as u32),
        "unsupported_exception_region: handler must be a final identity rethrow"
    );
    // Dispatch order is serialized and need not match PC order. Remove
    // only the final, isolated identity catch. No user range can gain
    // coverage of the receiver guard or catch its rethrow after removal.
    let guard_start = checked
        .layout
        .regions
        .iter()
        .filter(|r| r.handler == handler_pc)
        .map(|r| r.start)
        .min()
        .unwrap();
    for region in &checked.layout.regions {
        if region.handler != handler_pc {
            ensure!(
                region.end <= guard_start
                    && region.handler < guard_start
                    && region.handler_end <= guard_start,
                "unsupported_exception_region: overlapping derived receiver cleanup"
            );
            continue;
        }
        ensure!(
            region.end <= handler_pc
                && (region.handler_end == handler_pc
                    || region.handler_end == code.bytes.len() as u32),
            "unsupported_exception_region: handler must be catch-all identity rethrow"
        );
        let protected: Vec<_> = instructions
            .iter()
            .filter(|i| region.start <= i.offset && i.offset < region.end)
            .collect();
        let guard = protected
            .last()
            .context("unsupported_exception_region: guard boundary")?;
        ensure!(
            guard.name == "throw.ifsupernotcorrectcall"
                && guard.operand(0)? == 0
                && protected[..protected.len() - 1]
                    .iter()
                    .all(|i| matches!(i.name.as_str(), "nop" | "lda")),
            "unsupported_exception_region: try must contain only receiver reloads and the receiver guard"
        );
    }
    ensure!(
        handler_index > 0
            && matches!(
                instructions[handler_index - 1].name.as_str(),
                "throw" | "return" | "returnundefined" | "jmp"
            ),
        "unsupported_exception_region: fallthrough enters rethrow handler"
    );
    for i in instructions.iter().filter(|i| crate::cfg::is_jump(&i.name)) {
        ensure!(
            crate::cfg::jump_target(i)? < handler_pc,
            "unsupported_exception_region: branch enters rethrow handler"
        );
    }
    checked.layout.regions.retain(|r| r.handler != handler_pc);
    checked.removed.extend(handler.iter().map(|i| i.offset));
    checked.instructions.to_mut().truncate(handler_index);
    Ok(checked)
}

/// RuntimeDefineMethod casts ACC to ECMAObject. Track only definitely-object local
/// values; do not assume unknown parameters, lexical slots or getter results are
/// objects. This proof is independent of class receiver/super provenance above.
fn prove_method_homes(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    graph: &crate::cfg::Graph,
) -> Result<std::collections::BTreeSet<u32>> {
    use crate::isa::AccEffect;
    use std::collections::{BTreeMap, BTreeSet, VecDeque};
    let mut homes = BTreeSet::new();
    if !instructions.iter().any(|i| i.name == "definemethod") {
        return Ok(homes);
    }
    #[derive(Clone, Default, PartialEq, Eq)]
    struct Objects {
        acc: bool,
        registers: BTreeSet<i64>,
        class_acc: bool,
        class_registers: BTreeSet<i64>,
        prototype_acc: bool,
        prototype_registers: BTreeSet<i64>,
    }
    impl Objects {
        fn join(&mut self, other: &Self) -> bool {
            let old = self.clone();
            self.acc &= other.acc;
            self.registers.retain(|r| other.registers.contains(r));
            self.prototype_acc &= other.prototype_acc;
            self.prototype_registers
                .retain(|r| other.prototype_registers.contains(r));
            self.class_acc &= other.class_acc;
            self.class_registers
                .retain(|r| other.class_registers.contains(r));
            *self != old
        }
        fn step(&mut self, abc: &Abc, method: &Method, i: &Instruction) -> Result<()> {
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            let class_receiver = self.class_acc;
            match name {
                "sta" | "mov" => {
                    let proto = if name == "mov" {
                        self.prototype_registers.contains(&i.operand(1)?)
                    } else {
                        self.prototype_acc
                    };
                    if proto {
                        self.prototype_registers.insert(i.operand(0)?);
                    } else {
                        self.prototype_registers.remove(&i.operand(0)?);
                    }
                }
                "lda" | "definegettersetterbyvalue" => {
                    self.prototype_acc = self.prototype_registers.contains(&i.operand(0)?)
                }
                _ if matches!(i.acc, AccEffect::Write | AccEffect::ReadWrite) => {
                    self.prototype_acc = false
                }
                _ => {}
            }
            if matches!(name, "mov" | "sta") {
                let class = if name == "mov" {
                    self.class_registers.contains(&i.operand(1)?)
                } else {
                    self.class_acc
                };
                let target = i.operand(0)?;
                if class {
                    self.class_registers.insert(target);
                } else {
                    self.class_registers.remove(&target);
                }
            }
            match name {
                "lda" => self.class_acc = self.class_registers.contains(&i.operand(0)?),
                "defineclasswithbuffer" => self.class_acc = true,
                "definegettersetterbyvalue" => {
                    self.class_acc = self.class_registers.contains(&i.operand(0)?)
                }
                _ if matches!(i.acc, AccEffect::Write | AccEffect::ReadWrite) => {
                    self.class_acc = false
                }
                _ => {}
            }
            match name {
                "mov" | "sta" => {
                    let object = if name == "mov" {
                        self.registers.contains(&i.operand(1)?)
                    } else {
                        self.acc
                    };
                    let target = i.operand(0)?;
                    if object {
                        self.registers.insert(target);
                    } else {
                        self.registers.remove(&target);
                    }
                }
                "lda" => self.acc = self.registers.contains(&i.operand(0)?),
                "ldobjbyname" if class_receiver => {
                    // Native class constructors own an immutable prototype data
                    // property. Its object identity survives calls and aliases.
                    let id = i
                        .operands
                        .iter()
                        .find(|o| o.kind == OperandKind::StringId)
                        .context("class prototype name")?;
                    self.acc = abc.string(abc.resolve_id(method, u32::try_from(id.value)?)?)?
                        == "prototype";
                    self.prototype_acc = self.acc;
                }
                "definegettersetterbyvalue" => self.acc = self.registers.contains(&i.operand(0)?),
                "createemptyobject"
                | "createobjectwithbuffer"
                | "createemptyarray"
                | "createarraywithbuffer"
                | "newobjrange"
                | "defineclasswithbuffer"
                | "definefunc"
                | "definemethod"
                | "getunmappedargs"
                | "getmodulenamespace" => self.acc = true,
                _ if matches!(i.acc, AccEffect::Write | AccEffect::ReadWrite) => self.acc = false,
                _ => {}
            }
            Ok(())
        }
    }
    let block_at: BTreeMap<_, _> = graph
        .blocks
        .iter()
        .enumerate()
        .map(|(n, b)| (b.offset, n))
        .collect();
    let targets: BTreeMap<_, _> = graph
        .throw_sites
        .iter()
        .filter_map(|site| match site.target {
            crate::exception::Dispatch::Handler(pc) => Some((site.origin_pc, block_at[&pc])),
            _ => None,
        })
        .collect();
    let mut entries: Vec<Option<Objects>> = vec![None; graph.blocks.len()];
    entries[0] = Some(Objects::default());
    let mut pending = VecDeque::from([0]);
    let mut queued = BTreeSet::from([0]);
    let mut visits = 0usize;
    while let Some(index) = pending.pop_front() {
        queued.remove(&index);
        visits += 1;
        ensure!(visits <= 100_000, "method_home_dataflow_limit");
        let mut state = entries[index].clone().unwrap();
        let mut propagate = |next: usize, incoming: &Objects| {
            let changed = if let Some(entry) = &mut entries[next] {
                entry.join(incoming)
            } else {
                entries[next] = Some(incoming.clone());
                true
            };
            if changed && queued.insert(next) {
                pending.push_back(next);
            }
        };
        for i in &instructions[graph.blocks[index].instructions.clone()] {
            if let Some(&next) = targets.get(&i.offset) {
                // Failed instructions leave local registers at their prestate;
                // the thrown value becomes ACC and is not necessarily an object.
                let mut exceptional = state.clone();
                exceptional.acc = false;
                exceptional.class_acc = false;
                exceptional.prototype_acc = false;
                propagate(next, &exceptional);
            }
            state.step(abc, method, i)?;
            if state.registers.len().saturating_mul(graph.blocks.len()) > 1_000_000 {
                return Err(crate::budget::memory_budget(
                    "method_home_state_memory_budget",
                ));
            }
        }
        for &next in &graph.blocks[index].successors {
            propagate(next, &state);
        }
    }
    for (index, block) in graph.blocks.iter().enumerate() {
        let Some(mut state) = entries[index].clone() else {
            continue;
        };
        for i in &instructions[block.instructions.clone()] {
            if i.name == "definemethod" && (state.class_acc || state.prototype_acc) {
                homes.insert(i.offset);
            }
            ensure!(
                i.name != "definemethod" || state.acc,
                "unsupported_method_home: ACC is not a proven object at 0x{:x}",
                i.offset
            );
            state.step(abc, method, i)?;
        }
    }
    Ok(homes)
}
