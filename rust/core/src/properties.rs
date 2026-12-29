//! Verified own-property definitions. Emitted helpers assume standard Object,
//! Reflect and Symbol intrinsics have not been replaced.
use crate::{
    abc::{Abc, Code, Method},
    cfg::Graph,
    ir::{Expr, FunctionFlavor, Statement, Stmt},
    isa::{AccEffect, Instruction, Isa, OperandKind},
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct Recovery {
    pub overrides: BTreeMap<u32, Vec<Statement>>,
    pub definitions: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Object,
    Array,
    Class,
    Prototype,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Value {
    #[default]
    Unknown,
    Object(u32, Kind),
    Method(u32, String),
    // A numeric key, never an arbitrary value convertible to "length".
    SpreadIndex(u32),
    Undefined,
    Bool(bool),
    String(String),
}
#[derive(Clone, Default)]
struct State {
    registers: BTreeMap<i64, Value>,
    acc: Value,
    // Identity, rather than register, is essential: escaping any alias invalidates all.
    fresh: BTreeSet<u32>,
    captured: BTreeSet<u32>,
    accessors: BTreeMap<u32, BTreeSet<String>>,
}
impl State {
    fn reg(&self, r: i64) -> Value {
        self.registers.get(&r).cloned().unwrap_or_default()
    }
    fn escape(&mut self, value: &Value) {
        match value {
            Value::Object(id, Kind::Class | Kind::Prototype) => {
                self.fresh.remove(id);
                // A constructor and its prototype expose each other.
                self.fresh.remove(&(id ^ 1));
            }
            Value::Object(id, _) | Value::Method(id, _) => {
                self.fresh.remove(id);
            }
            _ => {}
        }
    }
    fn user_code(&mut self) {
        for id in std::mem::take(&mut self.captured) {
            self.fresh.remove(&id);
        }
    }
    // Only ordinary objects and arrays have no hidden home/prototype edges.
    // Keep such allocations across unrelated calls and forward control flow.
    fn private_aggregates(&mut self) {
        let keep: BTreeSet<_> = self
            .registers
            .values()
            .chain([&self.acc])
            .filter_map(|v| {
                if let Value::Object(id, Kind::Object | Kind::Array) = v {
                    Some(*id)
                } else {
                    None
                }
            })
            .collect();
        self.fresh.retain(|id| keep.contains(id));
    }

    fn expose_operands(&mut self, i: &Instruction, code: &Code) -> Result<()> {
        // Reading a property, performing coercion or passing an argument may
        // publish that object. A range also consumes implicit registers.
        self.private_aggregates();
        if matches!(i.acc, AccEffect::Read | AccEffect::ReadWrite) {
            self.escape(&self.acc.clone());
        }
        if let Some(range) =
            crate::flow::register_range(i, i64::from(code.num_args) + i64::from(code.num_vregs))?
        {
            let values: Vec<_> = self
                .registers
                .range(range)
                .filter_map(|(_, v)| {
                    matches!(v, Value::Object(..) | Value::Method(..)).then_some(v)
                })
                .cloned()
                .collect();
            for v in values {
                self.escape(&v);
            }
        } else {
            for r in i
                .operands
                .iter()
                .filter(|o| o.kind == OperandKind::Register)
            {
                self.escape(&self.reg(r.value));
            }
        }
        self.acc = Value::Unknown;
        Ok(())
    }

    fn branch(&self) -> Self {
        let mut out = Self::default();
        let private = |v: &Value| matches!(v, Value::Object(id, Kind::Object | Kind::Array) if self.fresh.contains(id) && !self.accessors.contains_key(id));
        for (&r, v) in &self.registers {
            if private(v) {
                out.registers.insert(r, v.clone());
            }
        }
        if private(&self.acc) {
            out.acc = self.acc.clone();
        }
        out.fresh = self.fresh.clone();
        out.private_aggregates();
        out
    }

    fn intersect(&mut self, incoming: Self) {
        // It is insufficient to intersect the register maps. An alias that
        // exists on just one path could later escape through an unknown value.
        self.fresh.retain(|id| incoming.fresh.contains(id));
        for (r, v) in &incoming.registers {
            if self.registers.get(r) != Some(v) {
                self.escape(v);
            }
        }
        if self.acc != incoming.acc {
            self.escape(&incoming.acc);
            self.escape(&self.acc.clone());
            self.acc = Value::Unknown;
        }
        let fresh = &mut self.fresh;
        self.registers.retain(|r, v| {
            if incoming.registers.get(r) == Some(v) {
                return true;
            }
            if let Value::Object(id, _) = v {
                fresh.remove(id);
            }
            false
        });
    }

    fn allocation(&mut self, pc: u32, kind: Kind) {
        self.acc = Value::Object(pc * 2, kind);
        self.fresh.insert(pc * 2);
    }
}

fn string_operand(abc: &Abc, method: &Method, i: &Instruction) -> Result<String> {
    let id = i
        .operands
        .iter()
        .find(|o| o.kind == OperandKind::StringId)
        .context("property string ID")?;
    abc.string(abc.resolve_id(method, u32::try_from(id.value)?)?)
}

/// Only proven-private aggregates can cross forward branches. Every incoming
/// path must agree. Handler entries and backedge targets discard all facts.
/// This lets us visit blocks in bytecode order without speculating about loops.
pub fn recover(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    graph: &Graph,
) -> Result<Recovery> {
    recover_with_buffers(abc, method, instructions, graph, None, &Default::default())
}

pub(crate) fn recover_with_buffers(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    graph: &Graph,
    bindings: Option<&crate::bindings::Recovery>,
    spread_sites: &BTreeSet<u32>,
) -> Result<Recovery> {
    let code = method.code.as_ref().context("method has no code")?;
    let mut result = Recovery::default();
    if !instructions
        .iter()
        .any(|i| is_definition(i.name.strip_prefix("wide.").unwrap_or(&i.name)))
    {
        return Ok(result);
    }
    let mut predecessors = vec![Vec::new(); graph.blocks.len()];
    for (n, block) in graph.blocks.iter().enumerate() {
        for &next in &block.successors {
            predecessors[next].push(n);
        }
    }
    let handlers: BTreeSet<_> = graph
        .throw_sites
        .iter()
        .filter_map(|s| match s.target {
            crate::exception::Dispatch::Handler(pc) => Some(pc),
            _ => None,
        })
        .collect();
    let mut entries: Vec<Option<State>> = (0..graph.blocks.len()).map(|_| None).collect();
    let mut budget = 1_000_000usize;
    for (n, block) in graph.blocks.iter().enumerate() {
        let mut state = entries[n].take().unwrap_or_default();
        for i in &instructions[block.instructions.clone()] {
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            if name == "definegettersetterbyvalue" {
                let receiver = state.reg(i.operand(0)?);
                let Value::Object(id, kind) = receiver else {
                    bail!("unproven_accessor_receiver: {} at 0x{:x}", i.name, i.offset);
                };
                let getter = state.reg(i.operand(2)?);
                let setter = state.reg(i.operand(3)?);
                let method_name = |value: &Value| -> Result<Option<String>> {
                    match value {
                        Value::Method(id, name) if state.fresh.contains(id) => {
                            Ok(Some(name.clone()))
                        }
                        Value::Undefined => Ok(None),
                        _ => bail!(
                            "unproven_accessor_function: requires unescaped methods or undefined at 0x{:x}",
                            i.offset
                        ),
                    }
                };
                let getter_name = method_name(&getter)?;
                let setter_name = method_name(&setter)?;
                let Value::Bool(flag) = state.acc else {
                    bail!("unproven_accessor_name_flag at 0x{:x}", i.offset);
                };
                result.overrides.insert(
                    i.offset,
                    accessor(code, i, kind, flag, getter_name, setter_name)?,
                );
                state.escape(&getter);
                state.escape(&setter);
                result.definitions += 1;
                if let Value::String(key) = state.reg(i.operand(1)?) {
                    state.accessors.entry(id).or_default().insert(key);
                } else {
                    state.user_code();
                    state.escape(&receiver);
                }
                state.acc = receiver;
                continue;
            }
            if is_definition(name) {
                let receiver = state.reg(receiver_operand(i)?);
                let mut enumerable = true;
                let mut numeric_append = false;
                if name.starts_with("stownby") {
                    let allowed = if let Value::Object(id, kind) = &receiver {
                        enumerable = !matches!(kind, Kind::Class | Kind::Prototype);
                        let key = if name.ends_with("byname") {
                            Some(string_operand(abc, method, i)?)
                        } else if name.ends_with("byindex") {
                            Some(i.operands.last().context("index")?.value.to_string())
                        } else {
                            match state.reg(i.operands.last().context("key")?.value) {
                                Value::String(s) => Some(s),
                                _ => None,
                            }
                        };
                        numeric_append = *kind == Kind::Array
                            && name == "stownbyvalue"
                            && state.reg(i.operands.last().context("key")?.value)
                                == Value::SpreadIndex(*id);
                        let ordinary = matches!(kind, Kind::Object)
                            || (name == "stownbyindex" && *kind == Kind::Array)
                            || numeric_append;
                        let class = matches!(kind, Kind::Class | Kind::Prototype)
                            && key.as_deref().is_some_and(|k| {
                                !matches!(k, "prototype" | "name" | "length" | "constructor")
                            });
                        let data = key.as_ref().is_some_and(|k| {
                            !state.accessors.get(id).is_some_and(|keys| keys.contains(k))
                        }) || (key.is_none() && !state.accessors.contains_key(id));
                        let key_can_reach_receiver = name == "stownbyvalue"
                            && key.is_none()
                            && (state.captured.contains(id)
                                || matches!(state.reg(i.operands.last().context("key")?.value), Value::Object(key_id, _) if key_id == *id));
                        state.fresh.contains(id)
                            && (ordinary || class)
                            && data
                            && !key_can_reach_receiver
                    } else {
                        false
                    };
                    ensure!(
                        allowed,
                        "unproven_own_property_receiver: {} at 0x{:x} requires a proven unescaped allocation with a compatible own data descriptor",
                        i.name,
                        i.offset
                    );
                }
                result
                    .overrides
                    .insert(i.offset, definition(abc, method, code, i, enumerable)?);
                result.definitions += 1;
                // Fixed-name definitions on a private ordinary object do not
                // call setters or coerce a key. They cannot expose unrelated
                // allocations (e.g. the outer array of [{name, builder}]).
                let private_named_definition =
                    matches!(name, "definepropertybyname" | "definefieldbyname")
                        && matches!(&receiver, Value::Object(id, Kind::Object)
                            if state.fresh.contains(id));
                // A stored allocation can later be reached through its container,
                // including nested stores; discard every alias of the stored value.
                state.escape(&state.acc.clone());
                if !matches!(name, "stownbyname" | "stownbyindex")
                    && !private_named_definition
                    && !numeric_append
                {
                    state.fresh.clear();
                }
                continue;
            }
            match name {
                "createemptyobject" | "createobjectwithbuffer" => {
                    state.allocation(i.offset, Kind::Object);
                    if name == "createobjectwithbuffer" {
                        let keys = if let Some(bindings) = bindings {
                            bindings
                                .accessors
                                .get(&i.offset)
                                .cloned()
                                .unwrap_or_default()
                        } else {
                            crate::bindings::buffered_accessors(abc, method, i)?
                        };
                        if !keys.is_empty() {
                            state.accessors.insert(i.offset * 2, keys);
                        }
                    }
                }
                "createemptyarray" | "createarraywithbuffer" => {
                    state.allocation(i.offset, Kind::Array)
                }
                "defineclasswithbuffer" => {
                    state.user_code();
                    state.allocation(i.offset, Kind::Class);
                    state.fresh.insert(i.offset * 2 + 1);
                }
                // Creating a closure does not execute its body. Allocations
                // published to captured lexical slots already lost freshness.
                "definefunc" => state.acc = Value::Unknown,
                "definemethod" => {
                    let reference = i
                        .operands
                        .iter()
                        .find(|o| o.kind == OperandKind::MethodId)
                        .context("method reference")?;
                    let child = abc
                        .method(abc.resolve_id(method, u32::try_from(reference.value)?)?)
                        .context("invalid_closure_method: accessor provenance target is not a local method")?;
                    state.acc = Value::Method(
                        i.offset * 2,
                        crate::lower::runtime_function_name(&child.name),
                    );
                    state.fresh.insert(i.offset * 2);
                }
                "sta" => {
                    state.registers.insert(i.operand(0)?, state.acc.clone());
                }
                "mov" => {
                    state
                        .registers
                        .insert(i.operand(0)?, state.reg(i.operand(1)?));
                }
                "lda" => state.acc = state.reg(i.operand(0)?),
                "ldundefined" => state.acc = Value::Undefined,
                "ldtrue" => state.acc = Value::Bool(true),
                "ldfalse" => state.acc = Value::Bool(false),
                "lda.str" => state.acc = Value::String(string_operand(abc, method, i)?),
                "stlexvar" => {
                    if let Value::Object(id, Kind::Class | Kind::Prototype) = state.acc {
                        state.captured.insert(id);
                        state.captured.insert(id ^ 1);
                    } else {
                        state.escape(&state.acc.clone());
                    }
                }
                "ldlexvar" => {
                    // A lexical read cannot expose a private array or object.
                    // stlexvar already escaped stored values, except for captured
                    // class/prototype pairs. Drop those too: the unknown load
                    // may alias one of them and later escape through a store.
                    state.user_code();
                    state.acc = Value::Unknown;
                }
                // Only spread::recover can certify the dense private prefix,
                // exceptional exits and the immediately following length load.
                "starrayspread" if spread_sites.contains(&i.offset) => {
                    state.user_code();
                    state.escape(&state.acc.clone());
                    state.acc = Value::Unknown;
                    if let Value::Object(id, Kind::Array) = state.reg(i.operand(0)?)
                        && state.fresh.contains(&id)
                        && !state.accessors.contains_key(&id)
                    {
                        // A spread can materialize a new array. Give that
                        // result a fresh identity, invalidating old snapshots.
                        let result = i.offset * 2;
                        state.registers.insert(i.operand(0)?, Value::Object(result, Kind::Array));
                        state.fresh.remove(&id);
                        state.fresh.insert(result);
                    } else {
                        state.fresh.clear();
                    }
                }
                "inc" if matches!(state.acc, Value::SpreadIndex(_)) => {}
                "ldobjbyname" => {
                    if let Value::Object(id, Kind::Array) = state.acc
                        && spread_sites.contains(&(id / 2))
                        && state.fresh.contains(&id)
                        && string_operand(abc, method, i)? == "length"
                    {
                        state.acc = Value::SpreadIndex(id);
                    } else if let Value::Object(id, Kind::Class) = state.acc
                        && string_operand(abc, method, i)? == "prototype"
                    {
                        // A native class's prototype property is non-writable and
                        // non-configurable; reading it cannot run a getter.
                        state.acc = Value::Object(id + 1, Kind::Prototype);
                    } else {
                        state.user_code();
                        state.escape(&state.acc.clone());
                        state.acc = Value::Unknown;
                    }
                }
                "ldobjbyvalue" | "ldobjbyindex" => {
                    state.user_code();
                    state.escape(&state.acc.clone());
                    for r in i
                        .operands
                        .iter()
                        .filter(|o| o.kind == OperandKind::Register)
                    {
                        state.escape(&state.reg(r.value));
                    }
                    state.acc = Value::Unknown;
                }
                op if crate::sendable::shared_import(op).is_some() => {
                    state.user_code();
                    state.acc = Value::Unknown;
                }
                "callruntime.ldlazymodulevar"
                | "callruntime.wideldlazymodulevar"
                | "ldexternalmodulevar"
                | "ldlocalmodulevar"
                | "ldglobalvar"
                | "tryldglobalbyname"
                | "getmodulenamespace" => {
                    state.user_code();
                    state.acc = Value::Unknown;
                }
                "callarg0" | "callarg1" | "callargs2" | "callargs3" | "callrange" | "callthis0"
                | "callthis1" | "callthis2" | "callthis3" | "callthisrange" | "newobjrange"
                | "add2" | "sub2" | "mul2" | "div2" | "mod2" | "exp" | "shl2" | "shr2"
                | "ashr2" | "and2" | "or2" | "xor2" | "neg" | "tonumeric" | "inc" | "dec"
                | "not" | "eq" | "noteq" | "less" | "lesseq" | "greater" | "greatereq" => {
                    let cost = 1 + state.registers.len() + state.fresh.len();
                    if cost > budget {
                        budget = 0;
                        state.fresh.clear();
                        state.acc = Value::Unknown;
                    } else {
                        budget -= cost;
                        state.expose_operands(i, code)?;
                    }
                }
                "stricteq" | "strictnoteq" => state.acc = Value::Unknown,
                "nop"
                | "jeqz"
                | "jnez"
                | "jmp"
                | "newlexenv"
                | "newlexenvwithname"
                | "poplexenv"
                // The super guard only tests undefined/hole. The exceptional
                // successor starts without facts; classes verifies its mode.
                | "throw.ifsupernotcorrectcall"
                | "throw.undefinedifhole"
                | "throw.undefinedifholewithname" => {}
                // A direct SFunctionEnv read exposes only the owning class.
                // It cannot observe other private allocations in this frame.
                crate::sendable::SELF
                | "ldnull"
                | "ldai"
                | "fldai"
                | "ldbigint"
                | "ldglobal"
                | "ldnan"
                | "ldinfinity"
                | "ldhole"
                | "ldthis"
                | "getunmappedargs"
                | "typeof"
                | "istrue"
                | "isfalse"
                | "callruntime.istrue"
                | "callruntime.isfalse" => state.acc = Value::Unknown,
                _ => {
                    // Ordinary stores, captures and unknown protocols may
                    // expose aliases or mutate descriptors. Keep only type facts.
                    state.fresh.clear();
                    if matches!(i.acc, AccEffect::Write | AccEffect::ReadWrite) {
                        state.acc = Value::Unknown;
                    }
                }
            }
        }
        let last = &instructions[block.instructions.end - 1];
        for &next in &block.successors {
            if next <= n
                || predecessors[next].iter().any(|&p| p >= next)
                || handlers.contains(&graph.blocks[next].offset)
            {
                continue;
            }
            if block.successors.len() == 1
                && !crate::cfg::is_jump(&last.name)
                && predecessors[next].len() == 1
            {
                entries[next] = Some(std::mem::take(&mut state));
                continue;
            }
            let cost = 1 + state.registers.len() + state.fresh.len();
            if cost > budget {
                budget = 0;
                entries[next] = Some(State::default());
                continue;
            }
            budget -= cost;
            let incoming = state.branch();
            if let Some(existing) = &mut entries[next] {
                existing.intersect(incoming);
            } else {
                entries[next] = Some(incoming);
            }
        }
    }
    Ok(result)
}

/// Convenience entry point; the pipeline uses recover to share its decoded CFG.
pub fn lower(
    abc: &Abc,
    method: &Method,
    code: &Code,
    i: &Instruction,
) -> Result<Option<Vec<Statement>>> {
    let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
    if !is_definition(name) {
        return Ok(None);
    }
    if !name.starts_with("stownby") && name != "definegettersetterbyvalue" {
        return Ok(Some(definition(abc, method, code, i, true)?));
    }
    let instructions = code.decode(&Isa::load()?)?;
    let layout = crate::exception::ExceptionLayout::new(code, &instructions)?;
    let graph = Graph::build_with_layout(&instructions, &layout)?;
    Ok(recover(abc, method, &instructions, &graph)?
        .overrides
        .remove(&i.offset))
}

fn is_definition(name: &str) -> bool {
    matches!(
        name,
        "definegettersetterbyvalue"
            | "definepropertybyname"
            | "definefieldbyname"
            | "callruntime.definefieldbyvalue"
            | "callruntime.definefieldbyindex"
            | "stownbyname"
            | "stownbyvalue"
            | "stownbyindex"
    )
}

fn receiver_operand(i: &Instruction) -> Result<i64> {
    let registers: Vec<_> = i
        .operands
        .iter()
        .filter(|o| o.kind == OperandKind::Register)
        .collect();
    let index = usize::from(i.name == "callruntime.definefieldbyvalue");
    Ok(registers
        .get(index)
        .context("property receiver register")?
        .value)
}

fn register(code: &Code, number: i64) -> Result<Expr> {
    let number = u32::try_from(number)?;
    ensure!(
        number < code.num_vregs + code.num_args,
        "register {number} out of bounds"
    );
    Ok(if number < code.num_vregs {
        Expr::name(format!("__abc_v{number}"))
    } else {
        match number - code.num_vregs {
            0 | 1 => bail!("implicit FunctionObject/NewTarget requires function-kind recovery"),
            2 => Expr::This,
            n => Expr::name(format!("arg{}", n - 3)),
        }
    })
}

fn definition(
    abc: &Abc,
    method: &Method,
    code: &Code,
    i: &Instruction,
    enumerable: bool,
) -> Result<Vec<Statement>> {
    let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
    let target = register(code, receiver_operand(i)?)?;
    let key = if name.ends_with("byname") {
        let id = i
            .operands
            .iter()
            .find(|o| o.kind == OperandKind::StringId)
            .context("property string ID")?;
        Expr::String(abc.string(abc.resolve_id(method, u32::try_from(id.value)?)?)?)
    } else if name.ends_with("byindex") {
        let index = i
            .operands
            .iter()
            .rfind(|o| o.kind == OperandKind::Unsigned)
            .context("property index")?;
        Expr::Number(u32::try_from(index.value)? as f64)
    } else {
        let key_index = usize::from(name == "stownbyvalue");
        let key = i
            .operands
            .iter()
            .filter(|o| o.kind == OperandKind::Register)
            .nth(key_index)
            .context("property key register")?;
        register(code, key.value)?
    };
    // interpreter-inl.cpp preserves ACC for all these instructions. In particular,
    // the Object.defineProperty return value must never replace the stored value.
    // RuntimeDefineField (runtime_stubs-inl.h) uses CreateDataPropertyOrThrow:
    // no inferred function name, home object, or owner-function-kind check.
    Ok(vec![Statement::at(
        i.offset,
        Stmt::Expr(Expr::DefineDataProperty {
            object: Box::new(target),
            key: Box::new(key),
            value: Box::new(Expr::name("__abc_acc")),
            enumerable,
        }),
    )])
}

fn intrinsic(owner: &str, method: &str, args: Vec<Expr>) -> Expr {
    Expr::call(
        Expr::property(Expr::name(owner), Expr::String(method.into())),
        args,
    )
}
fn descriptor(fields: Vec<(&str, Expr)>) -> Expr {
    intrinsic(
        "Object",
        "setPrototypeOf",
        vec![
            Expr::Object(fields.into_iter().map(|(k, v)| (k.into(), v)).collect()),
            Expr::Null,
        ],
    )
}

/// Ark's ACCESSOR tag creates an enumerable, configurable property with
/// undefined get and set. Later definitions can install either half separately.
pub(crate) fn empty_accessors(pc: u32, keys: &BTreeSet<String>) -> Statement {
    let descriptors = keys
        .iter()
        .map(|key| {
            (
                key.clone(),
                descriptor(vec![
                    ("get", Expr::Undefined),
                    ("set", Expr::Undefined),
                    ("enumerable", Expr::Bool(true)),
                    ("configurable", Expr::Bool(true)),
                ]),
            )
        })
        .collect();
    Statement::at(
        pc,
        Stmt::Expr(intrinsic(
            "Object",
            "defineProperties",
            vec![Expr::name("__abc_acc"), Expr::Object(descriptors)],
        )),
    )
}

/// interpreter-inl.cpp DEFINEGETTERSETTERBYVALUE writes the receiver to ACC
/// only after RuntimeDefineGetterSetterByValue succeeds. The runtime converts
/// the key first, optionally sets names, omits undefined counterparts, and calls
/// DefineOwnProperty (not DefinePropertyOrThrow). Its internal function-kind
/// change is represented by accepting only already non-constructable methods;
/// their bodies/home-object restrictions are independently checked by lowering.
fn accessor(
    code: &Code,
    i: &Instruction,
    kind: Kind,
    rename: bool,
    getter_name: Option<String>,
    setter_name: Option<String>,
) -> Result<Vec<Statement>> {
    let getter = getter_name.is_some();
    let setter = setter_name.is_some();
    let local = |name: &str| Expr::name(format!("__abc_accessor_{name}"));
    let at = |kind| Statement::at(i.offset, kind);
    // Normalize exactly once, before names or receiver definition. A fresh
    // null-prototype object provides native ToPropertyKey, including symbols,
    // without spelling a second, subtly different coercion algorithm in JS.
    let mut body = vec![at(Stmt::Assign {
        target: local("key"),
        value: Expr::property(
            intrinsic(
                "Reflect",
                "ownKeys",
                vec![intrinsic(
                    "Object",
                    "defineProperty",
                    vec![
                        intrinsic("Object", "create", vec![Expr::Null]),
                        local("key"),
                        descriptor(vec![("value", Expr::Undefined)]),
                    ],
                )],
            ),
            Expr::Number(0.0),
        ),
    })];
    if kind == Kind::Class {
        body.push(at(Stmt::If {
            condition: Expr::binary("===", local("key"), Expr::String("prototype".into())),
            then_body: vec![at(Stmt::Throw(Expr::New {
                callee: Box::new(Expr::name("TypeError")),
                args: vec![Expr::String("In a class, computed property names for static getter that are named 'prototype' throw a TypeError".into())],
            }))], else_body: vec![],
        }));
    }
    if rename && (getter || setter) {
        body.push(at(Stmt::Let {
            name: "__abc_accessor_name".into(),
            value: Some(local("key")),
        }));
        body.push(at(Stmt::If {
            condition: Expr::binary(
                "===",
                Expr::unary("typeof", local("key")),
                Expr::String("symbol".into()),
            ),
            then_body: vec![
                at(Stmt::Assign {
                    target: local("name"),
                    value: Expr::property(local("key"), Expr::String("description".into())),
                }),
                at(Stmt::If {
                    condition: Expr::binary("===", local("name"), Expr::Undefined),
                    then_body: vec![at(Stmt::Assign {
                        target: local("name"),
                        value: Expr::String("".into()),
                    })],
                    else_body: vec![at(Stmt::Assign {
                        target: local("name"),
                        value: Expr::binary(
                            "+",
                            Expr::binary("+", Expr::String("[".into()), local("name")),
                            Expr::String("]".into()),
                        ),
                    })],
                }),
            ],
            else_body: vec![],
        }));
        for (present, value, prefix) in [(getter, "getter", "get "), (setter, "setter", "set ")] {
            if present {
                body.push(at(Stmt::Expr(intrinsic(
                    "Object",
                    "defineProperty",
                    vec![
                        local(value),
                        Expr::String("name".into()),
                        descriptor(vec![
                            (
                                "value",
                                Expr::binary("+", Expr::String(prefix.into()), local("name")),
                            ),
                            ("writable", Expr::Bool(false)),
                            ("enumerable", Expr::Bool(false)),
                            ("configurable", Expr::Bool(true)),
                        ]),
                    ],
                ))));
            }
        }
    }
    if !rename {
        // With flag=false the runtime changes Method::FunctionKind. Its lazy
        // JSFunction::NameGetter consequently prefixes the serialized method
        // name (but leaves an empty name empty). These methods are proven not
        // to have escaped or had their name descriptor replaced.
        for (name, value, prefix) in [
            (getter_name, "getter", "get "),
            (setter_name, "setter", "set "),
        ] {
            if let Some(name) = name {
                let name = if name.is_empty() {
                    name
                } else {
                    format!("{prefix}{name}")
                };
                body.push(at(Stmt::Expr(intrinsic(
                    "Object",
                    "defineProperty",
                    vec![
                        local(value),
                        Expr::String("name".into()),
                        descriptor(vec![
                            ("value", Expr::String(name)),
                            ("writable", Expr::Bool(false)),
                            ("enumerable", Expr::Bool(false)),
                            ("configurable", Expr::Bool(true)),
                        ]),
                    ],
                ))));
            }
        }
    }
    let mut fields = vec![
        (
            "enumerable",
            Expr::Bool(!matches!(kind, Kind::Class | Kind::Prototype)),
        ),
        ("configurable", Expr::Bool(true)),
    ];
    if getter {
        fields.push(("get", local("getter")));
    }
    if setter {
        fields.push(("set", local("setter")));
    }
    // With both functions absent Ark's descriptor is a data descriptor, with
    // writable=true and no value. An existing data property's value is retained.
    if !getter && !setter {
        fields.push(("writable", Expr::Bool(true)));
    }
    body.push(at(Stmt::Expr(intrinsic(
        "Reflect",
        "defineProperty",
        vec![local("target"), local("key"), descriptor(fields)],
    ))));
    body.push(at(Stmt::Return(Some(local("target")))));
    Ok(vec![at(Stmt::Assign {
        target: Expr::name("__abc_acc"),
        value: Expr::call(
            Expr::Closure {
                flavor: FunctionFlavor::Sync,
                has_rest: false,
                params: ["target", "key", "getter", "setter"]
                    .iter()
                    .map(|s| format!("__abc_accessor_{s}"))
                    .collect(),
                body,
                arrow: true,
            },
            (0..4)
                .map(|n| register(code, i.operand(n)?))
                .collect::<Result<Vec<_>>>()?,
        ),
    })])
}
