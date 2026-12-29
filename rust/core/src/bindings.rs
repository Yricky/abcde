//! Convert verified serialized bindings and literal buffers to source IR.
use crate::{
    abc::{Abc, Method},
    ir::{Expr, Import, Statement, Stmt},
    isa::{Instruction, OperandKind},
    metadata::{Literal, ModuleRecord, RequestPhase},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
};

/// Stores in the straight-line declaration run immediately after definefunc.
/// No operation in this prefix can call the closure, suspend, throw to a
/// handler or change the current environment. Publishing a binding does not
/// execute user code. Keep evidence separate from the state at creation.
#[derive(Default)]
pub(crate) struct HoistedStores {
    pub lexical: BTreeMap<u32, u32>,
    pub module: BTreeMap<u32, u32>,
}

impl HoistedStores {
    /// Pass only the suffix of the creation block. A per-method budget bounds
    /// repeated prefixes. Exhaustion drops optional proofs, never adds any.
    pub fn scan(suffix: &[Instruction], remaining: &mut usize) -> Result<Self> {
        let mut stores = Self::default();
        if suffix[0].name != "definefunc" {
            return Ok(stores);
        }
        let mut function = true;
        let mut copies = BTreeMap::new();
        for i in &suffix[1..] {
            if *remaining == 0 {
                break;
            }
            *remaining -= 1;
            let index = |n| -> Result<u32> { Ok(u32::try_from(i.operand(n)?)?) };
            match i.name.strip_prefix("wide.").unwrap_or(&i.name) {
                "nop" => {}
                "definefunc" => function = true,
                "ldundefined" => function = false,
                "sta" => {
                    copies.insert(index(0)?, function);
                }
                "mov" => {
                    let Some(&value) = copies.get(&index(1)?) else {
                        break;
                    };
                    copies.insert(index(0)?, value);
                }
                "lda" => {
                    let Some(&value) = copies.get(&index(0)?) else {
                        break;
                    };
                    function = value;
                }
                "stlexvar" if index(0)? == 0 => {
                    stores.lexical.entry(index(1)?).or_insert(i.offset);
                }
                "stmodulevar" => {
                    // A public export needs an actual function declaration.
                    // Do not infer module readiness from placeholder values.
                    if function {
                        stores.module.entry(index(0)?).or_insert(i.offset);
                    }
                }
                _ => break,
            }
        }
        Ok(stores)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct BindingOrigin {
    pub owner_method: u32,
    pub instruction_offset: u32,
    pub opcode: String,
    pub module_slot: u32,
    pub original_local_name: Option<String>,
    pub import: Import,
}

#[derive(Default)]
pub struct Recovery {
    pub overrides: BTreeMap<u32, Vec<Statement>>,
    pub imports: Vec<Import>,
    pub origins: Vec<BindingOrigin>,
    pub literal_buffers: usize,
    pub(crate) accessors: BTreeMap<u32, BTreeSet<String>>,
}

pub fn recover(abc: &Abc, method: &Method, instructions: &[Instruction]) -> Result<Recovery> {
    let layout = crate::exception::ExceptionLayout::new(
        method.code.as_ref().context("no code")?,
        instructions,
    )?;
    let (result, methods) = recover_with_layout(abc, method, instructions, &layout, false)?;
    ensure!(
        methods.is_empty(),
        "unsupported_literal_value: object methods require closure lowering"
    );
    Ok(result)
}

pub(crate) fn recover_with_layout(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    layout: &crate::exception::ExceptionLayout,
    sendable: bool,
) -> Result<(Recovery, ObjectMethods)> {
    let mut methods = ObjectMethods::new();
    let mut result = Recovery::default();
    let timing = GuardTiming::for_method(method, layout, instructions);
    let mut module: Option<ModuleRecord> = None;
    let mut buffers = BTreeMap::new();
    for (instruction_index, i) in instructions.iter().enumerate() {
        let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
        let name = match (sendable, crate::sendable::shared_import(name)) {
            (true, Some(RequestPhase::Eager)) => "ldexternalmodulevar",
            (true, Some(RequestPhase::Lazy)) => "callruntime.ldlazymodulevar",
            _ => name,
        };
        let expression = match name {
            "createobjectwithbuffer" | "createarraywithbuffer" => {
                let operand = i
                    .operands
                    .iter()
                    .find(|o| o.kind == OperandKind::LiteralId)
                    .context("literal buffer ID")?;
                let offset = abc.resolve_id(method, u32::try_from(operand.value)?)?;
                let key = (offset, name == "createobjectwithbuffer");
                if let std::collections::btree_map::Entry::Vacant(entry) = buffers.entry(key) {
                    let values = abc
                        .literals(offset)
                        .with_context(|| format!("invalid_literal_buffer at 0x{:x}", i.offset))?;
                    let value = if key.1 {
                        object(&values)?
                    } else {
                        Buffer::Data(array(&values)?)
                    };
                    entry.insert(value);
                }
                result.literal_buffers += 1;
                match buffers[&key].clone() {
                    Buffer::Data(value) => value,
                    Buffer::Object(entries) => {
                        let keys = accessor_keys(&entries);
                        if !keys.is_empty() {
                            result.accessors.insert(i.offset, keys);
                        }
                        if entries
                            .iter()
                            .any(|(_, v)| matches!(v, ObjectEntry::Method { .. }))
                        {
                            methods.insert(i.offset, entries);
                            continue;
                        }
                        assemble(entries, |_, _, _| {
                            bail!("object method requires closure lowering")
                        })?
                    }
                }
            }
            "ldexternalmodulevar"
            | "getmodulenamespace"
            | "callruntime.ldlazymodulevar"
            | "callruntime.wideldlazymodulevar" => {
                let lazy = matches!(
                    name,
                    "callruntime.ldlazymodulevar" | "callruntime.wideldlazymodulevar"
                );
                if module.is_none() {
                    module = Some(
                        abc.module_record(&method.class_name)?
                            .context("missing_module_record: binding cannot be resolved")?,
                    );
                }
                let module = module.as_ref().unwrap();
                let slot = u32::try_from(i.operand(0)?)?;
                let (import, original_name) = if name != "getmodulenamespace" {
                    let entry = module
                        .imports
                        .get(slot as usize)
                        .context("invalid_external_module_slot")?;
                    ensure!(
                        !entry.namespace,
                        "invalid_external_module_slot: namespace entries are not external-value slots"
                    );
                    let phase = module.request_phase(u32::from(entry.module_request_index))?;
                    ensure!(
                        lazy == (phase == RequestPhase::Lazy),
                        "module_import_phase_mismatch: {} reads slot {slot} with {phase:?} request phase",
                        i.name
                    );
                    ensure!(
                        checked_before_effect(instructions, instruction_index)?
                            && timing.equivalent(instruction_index),
                        "unproven_import_tdz: external load at 0x{:x} is not checked before an observable operation",
                        i.offset
                    );
                    (
                        Import {
                            phase,
                            module_request_index: u32::from(entry.module_request_index),
                            source: entry.module_request.to_string(),
                            imported: Some(entry.import_name.clone()),
                            local: format!("__abc_import_{slot}"),
                        },
                        Some(entry.local_name.clone()),
                    )
                } else {
                    let source = module
                        .module_requests
                        .get(slot as usize)
                        .context("invalid_module_request_slot")?;
                    let phase = module.request_phase(slot)?;
                    ensure!(
                        phase == RequestPhase::Eager,
                        "unsupported_lazy_namespace_import"
                    );
                    ensure!(
                        abc.is_esm_request(source)?,
                        "unverified_namespace_module: dependency must be a known ES module in this ABC"
                    );
                    (
                        Import {
                            phase,
                            module_request_index: slot,
                            source: source.to_string(),
                            imported: None,
                            local: format!("__abc_namespace_{slot}"),
                        },
                        module
                            .imports
                            .iter()
                            .find(|e| e.namespace && u32::from(e.module_request_index) == slot)
                            .map(|e| e.local_name.clone()),
                    )
                };
                if !result.imports.iter().any(|e| e.local == import.local) {
                    result.imports.push(import.clone());
                }
                let expression = if lazy {
                    Expr::LazyImportRead {
                        binding: import.clone(),
                    }
                } else {
                    Expr::name(&import.local)
                };
                result.origins.push(BindingOrigin {
                    owner_method: method.offset,
                    instruction_offset: i.offset,
                    opcode: i.name.clone(),
                    module_slot: slot,
                    original_local_name: original_name,
                    import,
                });
                expression
            }
            _ => continue,
        };
        result
            .overrides
            .insert(i.offset, result.assign(i.offset, expression));
    }
    Ok((result, methods))
}

/// JS throws at the binding read, Ark at its explicit TDZ guard. Prove
/// that moving this throw preserves the selected handler and all live
/// registers. Compute definite equality at most once for this code view.
pub(crate) struct GuardTiming<'a> {
    code: Option<&'a crate::abc::Code>,
    layout: &'a crate::exception::ExceptionLayout,
    instructions: &'a [Instruction],
    redundant: OnceCell<BTreeSet<usize>>,
    method: Option<&'a Method>,
}

impl<'a> GuardTiming<'a> {
    pub(crate) fn new(
        code: Option<&'a crate::abc::Code>,
        layout: &'a crate::exception::ExceptionLayout,
        instructions: &'a [Instruction],
    ) -> Self {
        Self {
            code,
            layout,
            instructions,
            redundant: OnceCell::new(),
            method: None,
        }
    }

    pub(crate) fn for_method(
        method: &'a Method,
        layout: &'a crate::exception::ExceptionLayout,
        instructions: &'a [Instruction],
    ) -> Self {
        Self {
            method: Some(method),
            ..Self::new(method.code.as_ref(), layout, instructions)
        }
    }

    fn redundant(&self, pos: usize) -> bool {
        let Some(code) = self.code else {
            return false;
        };
        self.redundant
            .get_or_init(|| {
                let locals = i64::from(code.num_vregs);
                crate::flow::copies::redundant(
                    self.instructions,
                    self.layout,
                    locals,
                    locals + i64::from(code.num_args),
                    self.method.is_some_and(|method| {
                        crate::flow::copies::ordinary_receiver(method, self.instructions)
                    }),
                )
                .unwrap_or_default()
            })
            .contains(&pos)
    }

    pub(crate) fn equivalent(&self, index: usize) -> bool {
        let layout = self.layout;
        let instructions = self.instructions;
        if layout.regions.is_empty() {
            return true;
        }
        let dispatch = layout.dispatch(instructions[index].offset);
        let mut modified = std::collections::BTreeSet::new();
        for (pos, next) in instructions.iter().enumerate().skip(index + 1).take(4096) {
            match next.name.as_str() {
                "nop" => {}
                "sta" | "mov" => {
                    let Ok(register) = next.operand(0) else {
                        return false;
                    };
                    // A refresh of a saved iterator or exception register may
                    // be read in the catch. Skip it only if the prestate on
                    // every incoming path proves the exact same value. Never
                    // erase an earlier nonredundant write to the destination.
                    if next.name != "mov" || !self.redundant(pos) {
                        modified.insert(register);
                    }
                }
                "throw.undefinedifholewithname" | "throw.undefinedifhole" => {
                    if layout.dispatch(next.offset) != dispatch {
                        return false;
                    }
                    if modified.is_empty() {
                        return true;
                    }
                    let crate::exception::Dispatch::Handler(handler) = dispatch else {
                        // Frame-local register writes cannot be seen after unwind.
                        return true;
                    };
                    // A copied Hole or a prior temporary can be observed on
                    // *either* branch and through nested exception dispatch.
                    return modified.len() <= 32
                        && modified.into_iter().all(|register| {
                            crate::flow::dead_before_read(
                                instructions,
                                layout,
                                handler,
                                register,
                                None,
                                65536,
                            )
                            .unwrap_or(false)
                        });
                }
                _ => return false,
            }
        }
        false
    }
}

/// Ark may load Hole and only throw at the subsequent explicit check. An ES
/// import read throws immediately, so permit moving that throw only across
/// effect-free register copies, never across calls, branches, stores or returns.
pub(crate) fn checked_before_effect(instructions: &[Instruction], index: usize) -> Result<bool> {
    Ok(guard_before_effect(instructions, index)?.is_some())
}

pub(crate) fn guard_before_effect(
    instructions: &[Instruction],
    index: usize,
) -> Result<Option<u32>> {
    let mut aliases = std::collections::BTreeSet::new();
    for next in &instructions[index + 1..] {
        match next.name.as_str() {
            "throw.undefinedifholewithname" => return Ok(Some(next.offset)),
            "throw.undefinedifhole" => {
                return Ok(aliases.contains(&next.operand(0)?).then_some(next.offset));
            }
            "nop" => {}
            "sta" => {
                aliases.insert(next.operand(0)?);
            }
            "mov" => {
                if aliases.contains(&next.operand(1)?) {
                    aliases.insert(next.operand(0)?);
                } else {
                    aliases.remove(&next.operand(0)?);
                }
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

fn scalar(value: &Literal, object: bool) -> Result<Expr> {
    Ok(match value {
        Literal::Bool(value) => Expr::Bool(*value),
        Literal::String(value) => Expr::String(value.clone()),
        Literal::Integer(value) => {
            let raw = *value as u32;
            ensure!(
                !object || raw <= i32::MAX as u32,
                "ambiguous_object_integer: high-bit INTEGER differs between runtime versions"
            );
            Expr::Number(f64::from(raw))
        }
        Literal::Double(value) => Expr::Number(*value),
        Literal::Null(_) => Expr::Null,
        _ => bail!("unsupported_literal_value: {value:?}"),
    })
}

#[derive(Clone)]
enum Buffer {
    Data(Expr),
    Object(Vec<(String, ObjectEntry)>),
}

#[derive(Clone)]
pub(crate) enum ObjectEntry {
    Data(Expr),
    Method { offset: u32, length: u32 },
    Accessor,
}

pub(crate) type ObjectMethods = BTreeMap<u32, Vec<(String, ObjectEntry)>>;

// A Method stores its target, then MethodAffiliate finishes the property
// with its JS length. It is not the key of the next data property.
fn object(mut values: &[Literal]) -> Result<Buffer> {
    use crate::metadata::LiteralMethodKind;
    if !values
        .iter()
        .any(|v| matches!(v, Literal::Method { .. } | Literal::Accessor(_)))
    {
        let (pairs, tail) = values.as_chunks::<2>();
        ensure!(
            tail.is_empty(),
            "invalid_object_buffer: expected key/value pairs"
        );
        let mut properties = Vec::with_capacity(pairs.len());
        for [key, value] in pairs {
            let Literal::String(key) = key else {
                bail!("unsupported_object_key: scalar string key required");
            };
            properties.push((key.clone(), scalar(value, true)?));
        }
        return Ok(Buffer::Data(Expr::Object(properties)));
    }
    let mut keys = BTreeSet::new();
    let mut entries = Vec::new();
    while !values.is_empty() {
        let [Literal::String(key), value, rest @ ..] = values else {
            bail!("invalid_object_buffer: missing property key or value");
        };
        ensure!(
            keys.insert(key),
            "invalid_object_buffer: duplicate method or data key"
        );
        values = rest;
        let entry = match value {
            Literal::Method {
                offset,
                kind: LiteralMethodKind::Method,
            } => {
                let [Literal::MethodAffiliate(length), tail @ ..] = rest else {
                    bail!("invalid_object_buffer: missing method affiliate");
                };
                values = tail;
                ObjectEntry::Method {
                    offset: *offset,
                    length: u32::from(*length),
                }
            }
            Literal::Accessor(0) => ObjectEntry::Accessor,
            _ => ObjectEntry::Data(scalar(value, true)?),
        };
        entries.push((key.clone(), entry));
    }
    Ok(Buffer::Object(entries))
}
/// Use the same key/affiliate grammar for structural discovery. A malformed
/// buffer retains its raw references but cannot establish a creation site.
pub(crate) fn object_method_layout(values: &[Literal]) -> bool {
    values.iter().any(|v| matches!(v, Literal::Method { .. }))
        && matches!(object(values), Ok(Buffer::Object(_)))
}

fn accessor_keys(entries: &[(String, ObjectEntry)]) -> BTreeSet<String> {
    entries
        .iter()
        .filter(|(_, v)| matches!(v, ObjectEntry::Accessor))
        .map(|(k, _)| k.clone())
        .collect()
}

/// Independent property queries must use the same buffer proof as lowering.
pub(crate) fn buffered_accessors(
    abc: &Abc,
    method: &Method,
    i: &Instruction,
) -> Result<BTreeSet<String>> {
    let id = i
        .operands
        .iter()
        .find(|o| o.kind == OperandKind::LiteralId)
        .context("literal buffer ID")?;
    let values = abc.literals(abc.resolve_id(method, u32::try_from(id.value)?)?)?;
    match object(&values)? {
        Buffer::Object(entries) => Ok(accessor_keys(&entries)),
        Buffer::Data(_) => Ok(BTreeSet::new()),
    }
}

pub(crate) fn assemble(
    entries: Vec<(String, ObjectEntry)>,
    mut lower: impl FnMut(u32, u32, &str) -> Result<Expr>,
) -> Result<Expr> {
    let mut properties = Vec::with_capacity(entries.len());
    for (key, entry) in entries {
        let value = match entry {
            ObjectEntry::Data(value) => value,
            ObjectEntry::Method { offset, length } => lower(offset, length, &key)?,
            // Reserve this insertion position. assign installs the actual
            // descriptor before the object is visible to any other instruction.
            ObjectEntry::Accessor => Expr::Undefined,
        };
        properties.push((key, value));
    }
    Ok(Expr::Object(properties))
}

impl Recovery {
    pub(crate) fn assign(&self, pc: u32, value: Expr) -> Vec<Statement> {
        let mut result = vec![Statement::at(
            pc,
            Stmt::Assign {
                target: Expr::name("__abc_acc"),
                value,
            },
        )];
        if let Some(keys) = self.accessors.get(&pc) {
            result.push(crate::properties::empty_accessors(pc, keys));
        }
        result
    }
}

fn array(values: &[Literal]) -> Result<Expr> {
    Ok(Expr::Array(
        values
            .iter()
            .map(|value| scalar(value, false))
            .collect::<Result<_>>()?,
    ))
}

#[cfg(test)]
mod tdz_range_tests {
    use super::*;
    use crate::isa::{AccEffect, Operand};

    fn instruction(offset: u32, name: &str, args: &[i64]) -> Instruction {
        Instruction {
            offset,
            size: 1,
            name: name.into(),
            acc: AccEffect::None,
            operands: args
                .iter()
                .map(|&value| Operand {
                    name: "test".into(),
                    kind: OperandKind::Register,
                    value,
                })
                .collect(),
        }
    }

    fn range_observes(i: &Instruction, modified: &std::collections::BTreeSet<i64>) -> bool {
        modified
            .iter()
            .any(|&r| crate::flow::reads_register(i, r, 65536).unwrap_or(true))
    }

    #[test]
    fn catch_ranges_must_not_observe_the_copies_skipped_by_a_tdz_throw() {
        for (name, args) in [
            ("callrange", vec![0, 4, 11]),
            ("callthisrange", vec![0, 4, 11]),
            ("newobjrange", vec![0, 4, 11]),
            ("wide.callthisrange", vec![4, 11]),
        ] {
            let mut instructions = vec![
                instruction(0, "ldexternalmodulevar", &[0]),
                instruction(1, "sta", &[8]),
                instruction(2, "throw.undefinedifholewithname", &[0]),
                instruction(3, "return", &[]),
                instruction(4, "lda", &[2]),
                instruction(5, name, &args),
                instruction(6, "return", &[]),
            ];
            let layout = crate::exception::ExceptionLayout {
                regions: vec![crate::exception::Region {
                    start: 0,
                    end: 3,
                    handler: 4,
                    handler_end: 7,
                }],
            };
            assert!(
                GuardTiming::new(None, &layout, &instructions).equivalent(0),
                "dead copy across {name}"
            );
            // The argument is not the encoded range-start operand, but is read.
            instructions[1].operands[0].value = 12;
            assert!(
                !GuardTiming::new(None, &layout, &instructions).equivalent(0),
                "live argument across {name}"
            );
            instructions[1].operands[0].value = 11;
            assert!(
                !GuardTiming::new(None, &layout, &instructions).equivalent(0),
                "live receiver/start across {name}"
            );
        }
        let modified = std::collections::BTreeSet::from([8]);
        assert!(range_observes(
            &instruction(0, "unknownrange", &[0, 4, 11]),
            &modified
        ));
        assert!(range_observes(
            &instruction(0, "callthisrange", &[0, i64::MAX, 11]),
            &modified
        ));
        let last = std::collections::BTreeSet::from([15]);
        assert!(range_observes(
            &instruction(0, "callthisrange", &[0, 4, 11]),
            &last
        ));
        assert!(range_observes(
            &instruction(0, "wide.callthisrange", &[4, 11]),
            &last
        ));
        assert!(!range_observes(
            &instruction(0, "callrange", &[0, 4, 11]),
            &last
        ));
        assert!(!range_observes(
            &instruction(0, "callthisrange", &[0, 4, 11]),
            &std::collections::BTreeSet::from([16])
        ));
    }
}

#[cfg(test)]
mod object_tests {
    use super::*;
    use crate::metadata::LiteralMethodKind;

    #[test]
    fn method_records_are_atomic() {
        let key = Literal::String("m".into());
        let method = Literal::Method {
            offset: 1,
            kind: LiteralMethodKind::Method,
        };
        let affiliate = Literal::MethodAffiliate(1);
        for values in [
            vec![key.clone(), Literal::Accessor(1)],
            vec![key.clone(), method.clone()],
            vec![key.clone(), affiliate.clone()],
            vec![key.clone(), method.clone(), Literal::Integer(1)],
            vec![key.clone(), method.clone(), affiliate.clone(), key.clone()],
            vec![
                key.clone(),
                method,
                affiliate.clone(),
                key.clone(),
                Literal::Bool(true),
            ],
            vec![
                key,
                Literal::Method {
                    offset: 1,
                    kind: LiteralMethodKind::Generator,
                },
                affiliate,
            ],
        ] {
            assert!(object(&values).is_err());
        }
    }
}
