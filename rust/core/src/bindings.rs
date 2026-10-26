//! Convert verified serialized bindings and literal buffers to source IR.
use crate::{
    abc::{Abc, Method},
    ir::{Expr, Import, Statement, Stmt},
    isa::{Instruction, OperandKind},
    metadata::{Literal, ModuleRecord, RequestPhase},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize)]
pub struct BindingOrigin {
    pub owner_method: u32,
    pub instruction_offset: u32,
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
}

pub fn recover(abc: &Abc, method: &Method, instructions: &[Instruction]) -> Result<Recovery> {
    let layout = crate::exception::ExceptionLayout::new(
        method.code.as_ref().context("no code")?,
        instructions,
    )?;
    recover_with_layout(abc, method, instructions, &layout)
}

pub(crate) fn recover_with_layout(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    layout: &crate::exception::ExceptionLayout,
) -> Result<Recovery> {
    let mut result = Recovery::default();
    let mut module: Option<ModuleRecord> = None;
    let mut buffers = BTreeMap::new();
    for (instruction_index, i) in instructions.iter().enumerate() {
        let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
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
                        array(&values)?
                    };
                    entry.insert(value);
                }
                result.literal_buffers += 1;
                buffers[&key].clone()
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
                            && exception_tdz_timing(layout, instructions, instruction_index),
                        "unproven_import_tdz: external load at 0x{:x} is not checked before an observable operation",
                        i.offset
                    );
                    (
                        Import {
                            phase,
                            module_request_index: u32::from(entry.module_request_index),
                            source: entry.module_request.clone(),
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
                            source: source.clone(),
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
                    module_slot: slot,
                    original_local_name: original_name,
                    import,
                });
                expression
            }
            _ => continue,
        };
        result.overrides.insert(
            i.offset,
            vec![Statement::at(
                i.offset,
                Stmt::Assign {
                    target: Expr::name("__abc_acc"),
                    value: expression,
                },
            )],
        );
    }
    Ok(result)
}

/// Import reads throw on load in JS, while Ark throws on its explicit guard.
/// Within exception-bearing methods no intervening copy may be observed by a
/// catch, and both instructions must dispatch to the same handler.
pub(crate) fn exception_tdz_timing(
    layout: &crate::exception::ExceptionLayout,
    instructions: &[Instruction],
    index: usize,
) -> bool {
    if layout.regions.is_empty() {
        return true;
    }
    let dispatch = layout.dispatch(instructions[index].offset);
    let mut modified = std::collections::BTreeSet::new();
    for next in instructions[index + 1..].iter().take(4096) {
        match next.name.as_str() {
            "nop" => {}
            "sta" | "mov" => {
                let Ok(register) = next.operand(0) else {
                    return false;
                };
                modified.insert(register);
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
                let Some(start) = instructions.iter().position(|i| i.offset == handler) else {
                    return false;
                };
                // O2 commonly saves the import in a temporary before its guard.
                // Prove that the handler cannot observe those copies, including
                // through a later throw, before moving the TDZ throw to the load.
                // Branching handlers require a separate dataflow proof.
                for i in instructions[start..].iter().take(4096) {
                    let effect = crate::effects::effect(i);
                    if crate::cfg::is_jump(&i.name)
                        || effect == crate::effects::Effect::Unproven
                        // A propagated throw discards this frame, so its local
                        // copies cannot be observed. A second local handler
                        // needs a separate proof for its exceptional prestate.
                        || (effect == crate::effects::Effect::MayThrow
                            && layout.dispatch(i.offset) != crate::exception::Dispatch::Propagate)
                        || range_observes(i, &modified)
                    {
                        return false;
                    }
                    let writes_first = matches!(i.name.as_str(), "sta" | "mov");
                    if i.operands.iter().enumerate().any(|(index, operand)| {
                        operand.kind == OperandKind::Register
                            && !(writes_first && index == 0)
                            && modified.contains(&operand.value)
                    }) {
                        return false;
                    }
                    if writes_first {
                        let Ok(register) = i.operand(0) else {
                            return false;
                        };
                        modified.remove(&register);
                    }
                    if modified.is_empty()
                        || matches!(i.name.as_str(), "return" | "returnundefined" | "throw")
                    {
                        return true;
                    }
                }
                return false;
            }
            _ => return false,
        }
    }
    false
}

// Known call/new ranges only read their register operands. The start register
// alone is not enough: prove that none of the skipped TDZ copies is any actual
// argument or explicit receiver. Unknown or malformed ranges stay barriers.
fn range_observes(i: &Instruction, modified: &std::collections::BTreeSet<i64>) -> bool {
    let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
    if !name.contains("range") {
        return false;
    }
    if !matches!(
        name,
        "callrange" | "callthisrange" | "newobjrange" | "supercallthisrange"
    ) {
        return true;
    }
    let Ok(count) = i.operand(usize::from(!i.name.starts_with("wide."))) else {
        return true;
    };
    let Some(start) = i.operands.last().map(|o| o.value) else {
        return true;
    };
    let Some(end) = count
        .checked_add(i64::from(name == "callthisrange"))
        .and_then(|count| start.checked_add(count))
    else {
        return true;
    };
    count < 0
        || start < 0
        || end < start
        || end > 65536
        || modified.range(start..end).next().is_some()
}

/// Ark may load Hole and only throw at the subsequent explicit check. An ES
/// import read throws immediately, so permit moving that throw only across
/// effect-free register copies, never across calls, branches, stores or returns.
pub(crate) fn checked_before_effect(instructions: &[Instruction], index: usize) -> Result<bool> {
    let mut aliases = std::collections::BTreeSet::new();
    for next in &instructions[index + 1..] {
        match next.name.as_str() {
            "throw.undefinedifholewithname" => return Ok(true),
            "throw.undefinedifhole" => return Ok(aliases.contains(&next.operand(0)?)),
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
            _ => return Ok(false),
        }
    }
    Ok(false)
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

fn object(values: &[Literal]) -> Result<Expr> {
    ensure!(
        values.len().is_multiple_of(2),
        "invalid_object_buffer: expected key/value pairs"
    );
    let mut properties = Vec::with_capacity(values.len() / 2);
    for pair in values.chunks_exact(2) {
        // Ark separates numeric elements from named properties; scalar string keys
        // reproduce ordinary own-data-property creation, including __proto__.
        let Literal::String(key) = &pair[0] else {
            bail!("unsupported_object_key: scalar string key required");
        };
        properties.push((key.clone(), scalar(&pair[1], true)?));
    }
    Ok(Expr::Object(properties))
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
                exception_tdz_timing(&layout, &instructions, 0),
                "dead copy across {name}"
            );
            // The argument is not the encoded range-start operand, but is read.
            instructions[1].operands[0].value = 12;
            assert!(
                !exception_tdz_timing(&layout, &instructions, 0),
                "live argument across {name}"
            );
            instructions[1].operands[0].value = 11;
            assert!(
                !exception_tdz_timing(&layout, &instructions, 0),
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
