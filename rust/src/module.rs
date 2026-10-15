//! Bounded module recovery: lexical declarations occur at actual first stores.
use crate::{
    abc::{Abc, Method},
    cfg::Graph,
    ir::{Expr, Import, Statement, Stmt},
    isa::{Instruction, Isa},
    lower::Lowered,
    metadata::ModuleRecord,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub(crate) struct State {
    pub entry: u32,
    pub slots: BTreeSet<u32>,
    pub initialized: BTreeSet<u32>,
}
#[derive(Clone, Debug, Serialize)]
pub struct SlotOrigin {
    pub owner_method: u32,
    pub instruction_offset: u32,
    pub slot: u32,
    pub binding: String,
    pub operation: &'static str,
}
#[derive(Default)]
pub(crate) struct Recovery {
    pub overrides: BTreeMap<u32, Vec<Statement>>,
    pub children: BTreeMap<u32, State>,
    pub origins: Vec<SlotOrigin>,
}
pub fn slot_name(slot: u32) -> String {
    format!("__abc_module_{slot}")
}

pub(crate) fn recover(
    method: &Method,
    instructions: &[Instruction],
    graph: &Graph,
    incoming: &State,
) -> Result<Recovery> {
    let root = method.offset == incoming.entry;
    if root {
        ensure!(
            graph.blocks.len() == 1,
            "unsupported_module_control_flow: initializer must be straight-line"
        );
    }
    let mut state = incoming.clone();
    let mut result = Recovery::default();
    for (index, i) in instructions.iter().enumerate() {
        let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
        if name == "definefunc" {
            result.children.insert(i.offset, state.clone());
        }
        if !matches!(name, "stmodulevar" | "ldlocalmodulevar") {
            continue;
        }
        let slot = u32::try_from(i.operand(0)?)?;
        ensure!(
            state.slots.contains(&slot),
            "invalid_local_module_slot: slot {slot} has no local export binding"
        );
        let binding = slot_name(slot);
        let (statement, operation) = if name == "ldlocalmodulevar" {
            ensure!(
                state.initialized.contains(&slot)
                    || crate::bindings::checked_before_effect(instructions, index)?,
                "unproven_local_module_tdz: slot {slot} may be Hole without an immediate effect-free guard"
            );
            (
                Stmt::Assign {
                    target: Expr::name("__abc_acc"),
                    value: Expr::name(&binding),
                },
                "read",
            )
        } else if root && state.initialized.insert(slot) {
            (
                Stmt::Let {
                    name: binding.clone(),
                    value: Some(Expr::name("__abc_acc")),
                },
                "initialize",
            )
        } else {
            ensure!(
                state.initialized.contains(&slot),
                "unsupported_module_early_write: child may store before root initializes slot {slot}"
            );
            (
                Stmt::Assign {
                    target: Expr::name(&binding),
                    value: Expr::name("__abc_acc"),
                },
                "write",
            )
        };
        result
            .overrides
            .insert(i.offset, vec![Statement::at(i.offset, statement)]);
        result.origins.push(SlotOrigin {
            owner_method: method.offset,
            instruction_offset: i.offset,
            slot,
            binding,
            operation,
        });
    }
    if root {
        ensure!(
            state.initialized == state.slots,
            "uninitialized_module_export: every local export slot needs an unconditional initializer store"
        );
    }
    Ok(result)
}

pub struct DecompiledModule {
    pub source: String,
    pub record_name: String,
    pub entry_method: u32,
    pub metadata: ModuleRecord,
    pub body: Vec<Statement>,
    pub lowered: Lowered,
}

fn check_record(abc: &Abc, record: &str) -> Result<()> {
    ensure!(
        abc.record_field(record, "isCommonjs")? == Some(0)
            && abc.record_field(record, "jsonFileContent")?.is_none(),
        "unsupported_module_kind: ordinary ESM record required"
    );
    ensure!(
        abc.record_field(record, "isSharedModule")?.unwrap_or(0) == 0,
        "unsupported_shared_module"
    );
    ensure!(
        abc.record_field(record, "hasTopLevelAwait")?.unwrap_or(0) == 0,
        "unsupported_module_top_level_await"
    );
    ensure!(
        abc.record_field(record, "moduleRequestPhaseIdx")?
            .unwrap_or(0)
            == 0,
        "unsupported_lazy_module_requests"
    );
    Ok(())
}

/// Restores a supported record as a real ES module, with live export aliases.
/// Dependencies retain serialized requests and must be linked by the caller.
pub fn decompile(abc: &Abc, record_name: &str, isa: &Isa) -> Result<DecompiledModule> {
    check_record(abc, record_name)?;
    let metadata = abc
        .module_record(record_name)?
        .context("missing_module_record")?;
    for request in &metadata.module_requests {
        ensure!(
            abc.is_esm_request(request)?,
            "unverified_module_dependency: request must resolve to same-ABC ESM"
        );
        let target = if request.starts_with("@normalized:N&&&") {
            &request[15..]
        } else {
            request.as_str()
        };
        check_record(abc, target)?;
    }
    let entry = abc.module_entry(record_name)?;
    ensure!(
        entry.function_kind() == 1,
        "unsupported_module_function_kind: ordinary initializer required"
    );
    let code = entry
        .code
        .as_ref()
        .context("module initializer has no code")?;
    ensure!(
        code.num_args == 3,
        "unsupported_module_parameters: initializer has explicit arguments"
    );
    let instructions = isa.decode(&code.bytes).context("decode_failed")?;
    ensure!(
        instructions
            .last()
            .is_some_and(|i| i.name == "returnundefined"),
        "unsupported_module_completion: initializer must end in returnundefined"
    );
    let state = State {
        entry: entry.offset,
        slots: metadata.local_exports.iter().map(|e| e.slot).collect(),
        initialized: BTreeSet::new(),
    };
    let mut lowered = crate::lower::lower_module(abc, entry, &instructions, isa, &state)?;
    // Instantiation resolves every static import, including bindings never read
    // by bytecode. Dropping these would hide missing/ambiguous export errors.
    for entry in &metadata.imports {
        let import = Import {
            source: entry.module_request.clone(),
            imported: (!entry.namespace).then(|| entry.import_name.clone()),
            local: if entry.namespace {
                format!("__abc_decl_namespace_{}", entry.slot)
            } else {
                format!("__abc_import_{}", entry.slot)
            },
        };
        if let Some(existing) = lowered.imports.iter().find(|i| i.local == import.local) {
            ensure!(existing == &import, "conflicting_module_import");
        } else {
            lowered.imports.push(import);
        }
    }
    let mut body = lowered.function.body.clone();
    ensure!(
        matches!(body.last().map(|s| &s.kind), Some(Stmt::Return(None))),
        "unsupported_module_completion: unexpected lowered completion"
    );
    body.pop();
    let source = crate::emit::emit_module(&body, &lowered.imports, &metadata)
        .context("ast_validation_failed")?;
    Ok(DecompiledModule {
        source,
        record_name: record_name.into(),
        entry_method: entry.offset,
        metadata,
        body,
        lowered,
    })
}
