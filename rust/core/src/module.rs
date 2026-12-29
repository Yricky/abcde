//! Bounded module recovery: lexical declarations occur at actual first stores.
use crate::{
    abc::{Abc, Method},
    cfg::Graph,
    ir::{Expr, Import, Statement, Stmt},
    isa::{Instruction, Isa},
    lower::Lowered,
    metadata::{ModuleRecord, RequestPhase},
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug)]
pub(crate) struct State {
    pub entry: u32,
    /// The export layout is immutable and identical at every creation site.
    pub slots: std::sync::Arc<BTreeSet<u32>>,
    pub initialized: BTreeSet<u32>,
    pub before_call: BTreeMap<u32, u32>,
}

impl State {
    pub fn initialized_on_entry(&self, method: u32) -> BTreeSet<u32> {
        if method == self.entry {
            return BTreeSet::new();
        }
        self.initialized
            .iter()
            .chain(self.before_call.keys())
            .copied()
            .collect()
    }

    pub fn child(
        &self,
        method: u32,
        initialized: &BTreeSet<u32>,
        stores: &crate::bindings::HoistedStores,
    ) -> Self {
        // Only the module entry establishes the first store. Descendants see
        // the parent's proven entry state through normal forward dataflow.
        let mut child = Self {
            entry: self.entry,
            slots: self.slots.clone(),
            initialized: initialized.clone(),
            before_call: BTreeMap::new(),
        };
        if method == self.entry {
            for (&slot, &pc) in &stores.module {
                if self.slots.contains(&slot) && !initialized.contains(&slot) {
                    child.before_call.insert(slot, pc);
                }
            }
        }
        child
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct SlotOrigin {
    pub owner_method: u32,
    pub instruction_offset: u32,
    pub slot: u32,
    pub binding: String,
    pub operation: &'static str,
    /// Explicit guard PC that proves this read successful on its normal edge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guard_offset: Option<u32>,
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

/// Normal stores commit initialization only on the successful edge. The two
/// sets distinguish an ordinary reassignment from a path-dependent first store.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Initialization {
    definite: BTreeSet<u32>,
    possible: BTreeSet<u32>,
}
impl Initialization {
    fn join(&mut self, other: &Self) -> bool {
        let old = self.clone();
        self.definite.retain(|slot| other.definite.contains(slot));
        self.possible.extend(&other.possible);
        *self != old
    }
    fn store(&mut self, slot: u32) {
        self.definite.insert(slot);
        self.possible.insert(slot);
    }
}

/// A guarded read can refine a descendant's knowledge of a live export.
/// A branch or handler entering the copy/guard suffix could supply another
/// value. Reject that proof even if the instruction sequence is identical.
pub(crate) fn guarded_slots(
    instructions: &[Instruction],
    layout: &crate::exception::ExceptionLayout,
) -> Result<BTreeMap<u32, u32>> {
    let mut guards = BTreeMap::new();
    if !instructions
        .iter()
        .any(|op| op.name.strip_prefix("wide.").unwrap_or(&op.name) == "ldlocalmodulevar")
    {
        return Ok(guards);
    }
    let mut entries = layout
        .regions
        .iter()
        .map(|r| r.handler)
        .collect::<BTreeSet<_>>();
    for op in instructions
        .iter()
        .filter(|op| crate::cfg::is_jump(&op.name))
    {
        entries.insert(crate::cfg::jump_target(op)?);
    }
    for (n, load) in instructions.iter().enumerate() {
        if load.name.strip_prefix("wide.").unwrap_or(&load.name) == "ldlocalmodulevar"
            && let Some(pc) = crate::bindings::guard_before_effect(instructions, n)?
            && entries
                .range((
                    std::ops::Bound::Excluded(load.offset),
                    std::ops::Bound::Included(pc),
                ))
                .next()
                .is_none()
        {
            guards.insert(pc, u32::try_from(load.operand(0)?)?);
        }
    }
    Ok(guards)
}

pub(crate) fn recover(
    method: &Method,
    instructions: &[Instruction],
    graph: &Graph,
    incoming: &State,
    object_sites: &std::collections::BTreeSet<u32>,
    layout: &crate::exception::ExceptionLayout,
) -> Result<Recovery> {
    let timing = crate::bindings::GuardTiming::for_method(method, layout, instructions);
    let root = method.offset == incoming.entry;
    // Only the entry may declare a binding. Descendants can refine their
    // existing bindings after the guard, never on its exceptional edge.
    let guards = if root || incoming.slots.is_empty() {
        BTreeMap::new()
    } else {
        guarded_slots(instructions, layout)?
    };
    ensure!(
        graph
            .blocks
            .len()
            .saturating_mul(incoming.slots.len().max(1))
            <= 1_000_000,
        "module_dataflow_limit: block/slot budget"
    );
    let block_at: BTreeMap<_, _> = graph
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (block.offset, index))
        .collect();
    let targets: BTreeMap<_, _> = graph
        .throw_sites
        .iter()
        .map(|site| (site.origin_pc, site.target))
        .collect();
    let initial = incoming.initialized_on_entry(method.offset);
    let mut entries = vec![None; graph.blocks.len()];
    entries[0] = Some(Initialization {
        definite: initial.clone(),
        possible: initial,
    });
    let mut queue = VecDeque::from([0]);
    let mut queued = BTreeSet::from([0]);
    let mut cost = 0usize;
    while let Some(index) = queue.pop_front() {
        queued.remove(&index);
        let mut state = entries[index].clone().unwrap();
        let mut propagate = |next: usize, state: &Initialization| {
            let changed = if let Some(entry) = &mut entries[next] {
                entry.join(state)
            } else {
                entries[next] = Some(state.clone());
                true
            };
            if changed && queued.insert(next) {
                queue.push_back(next);
            }
        };
        for i in &instructions[graph.blocks[index].instructions.clone()] {
            cost = cost.saturating_add(state.possible.len().max(1));
            ensure!(cost <= 4_000_000, "module_dataflow_limit: analysis budget");
            if let Some(crate::exception::Dispatch::Handler(pc)) = targets.get(&i.offset) {
                // A throwing RHS does not initialize the later module store.
                propagate(
                    *block_at.get(pc).context("module exception handler block")?,
                    &state,
                );
            }
            if let Some(&slot) = guards.get(&i.offset) {
                state.store(slot);
            }
            if root && i.name.strip_prefix("wide.").unwrap_or(&i.name) == "stmodulevar" {
                let slot = u32::try_from(i.operand(0)?)?;
                ensure!(
                    incoming.slots.contains(&slot),
                    "invalid_local_module_slot: slot {slot} has no local export binding"
                );
                state.store(slot);
            }
        }
        for &next in &graph.blocks[index].successors {
            propagate(next, &state);
        }
    }
    let mut result = Recovery::default();
    let mut first_sites = BTreeMap::new();
    let mut snapshot_cost = 0usize;
    let mut hoist_budget = 1_000_000;
    for (block_index, block) in graph.blocks.iter().enumerate() {
        let Some(mut state) = entries[block_index].clone() else {
            ensure!(
                !instructions[block.instructions.clone()]
                    .iter()
                    .any(|i| object_sites.contains(&i.offset)
                        || matches!(
                            i.name.strip_prefix("wide.").unwrap_or(&i.name),
                            "stmodulevar"
                                | "ldlocalmodulevar"
                                | "definefunc"
                                | "definemethod"
                                | "defineclasswithbuffer"
                                | crate::sendable::DEFINE
                        )),
                "unreachable_module_operation: no entry state"
            );
            continue;
        };
        for index in block.instructions.clone() {
            let i = &instructions[index];
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            if let Some(&slot) = guards.get(&i.offset) {
                state.store(slot);
            }
            if matches!(
                name,
                "definefunc" | "definemethod" | "defineclasswithbuffer" | crate::sendable::DEFINE
            ) || object_sites.contains(&i.offset)
            {
                snapshot_cost = snapshot_cost.saturating_add(incoming.slots.len().max(1));
                ensure!(
                    snapshot_cost <= 1_000_000,
                    "module_dataflow_limit: child snapshot budget"
                );
                let stores = if root {
                    crate::bindings::HoistedStores::scan(
                        &instructions[index..block.instructions.end],
                        &mut hoist_budget,
                    )?
                } else {
                    Default::default()
                };
                result.children.insert(
                    i.offset,
                    incoming.child(method.offset, &state.definite, &stores),
                );
            }
            if root && matches!(name, "return" | "returnundefined") {
                ensure!(
                    state.definite == *incoming.slots,
                    "uninitialized_module_export: every normal completion needs all local export slots initialized"
                );
            }
            if !matches!(name, "stmodulevar" | "ldlocalmodulevar") {
                continue;
            }
            let slot = u32::try_from(i.operand(0)?)?;
            ensure!(
                incoming.slots.contains(&slot),
                "invalid_local_module_slot: slot {slot} has no local export binding"
            );
            let binding = slot_name(slot);
            let mut guard_offset = None;
            let (statement, operation) = if name == "ldlocalmodulevar" {
                if !state.definite.contains(&slot) {
                    guard_offset = crate::bindings::guard_before_effect(instructions, index)?;
                    ensure!(
                        guard_offset.is_some() && timing.equivalent(index),
                        "unproven_local_module_tdz: slot {slot} may be Hole without an immediate effect-free guard"
                    );
                }
                (
                    Stmt::Assign {
                        target: Expr::name("__abc_acc"),
                        value: Expr::name(&binding),
                    },
                    "read",
                )
            } else if state.definite.contains(&slot) {
                (
                    Stmt::Assign {
                        target: Expr::name(&binding),
                        value: Expr::name("__abc_acc"),
                    },
                    "write",
                )
            } else {
                ensure!(
                    root,
                    "unsupported_module_early_write: child may store before root initializes slot {slot}"
                );
                ensure!(
                    !state.possible.contains(&slot),
                    "ambiguous_module_initialization: slot {slot} is initialized on only some incoming paths"
                );
                ensure!(
                    first_sites.insert(slot, i.offset).is_none(),
                    "multiple_module_initializers: slot {slot} has multiple first-store sites"
                );
                state.store(slot);
                (
                    Stmt::Let {
                        name: binding.clone(),
                        value: Some(Expr::name("__abc_acc")),
                    },
                    "initialize",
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
                guard_offset,
            });
        }
    }
    Ok(result)
}

/// Module exports require one native lexical declaration in module scope.
/// Recurse through statement scopes only: returns inside restored functions and
/// class methods belong to those functions, not to the initializer.
fn validate_body(body: &[Statement], slots: &BTreeSet<u32>) -> Result<()> {
    fn visit(
        body: &[Statement],
        depth: usize,
        names: &BTreeSet<String>,
        found: &mut BTreeSet<String>,
    ) -> Result<()> {
        for statement in body {
            match &statement.kind {
                Stmt::Return(_) => anyhow::bail!(
                    "unsupported_module_completion: initializer contains a remaining return"
                ),
                Stmt::Let { name, value } if names.contains(name) => {
                    ensure!(
                        depth == 0 && value.is_some() && found.insert(name.clone()),
                        "unsupported_module_export_scope: export initialization must be a unique top-level declaration"
                    );
                }
                Stmt::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    visit(then_body, depth + 1, names, found)?;
                    visit(else_body, depth + 1, names, found)?;
                }
                Stmt::Try {
                    body,
                    catch,
                    finally,
                } => {
                    visit(body, depth + 1, names, found)?;
                    if let Some(catch) = catch {
                        visit(&catch.body, depth + 1, names, found)?;
                    }
                    visit(finally, depth + 1, names, found)?;
                }
                Stmt::ForOf { body, .. } | Stmt::ForIn { body, .. } | Stmt::While { body, .. } => {
                    visit(body, depth + 1, names, found)?
                }
                Stmt::Switch { cases, .. } => {
                    for (_, body) in cases {
                        visit(body, depth + 1, names, found)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    let names = slots.iter().map(|&slot| slot_name(slot)).collect();
    let mut found = BTreeSet::new();
    visit(body, 0, &names, &mut found)?;
    ensure!(
        found == names,
        "uninitialized_module_export: every local export needs one top-level initializer"
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ModuleFormat {
    EcmaScript,
    ArkTs,
    CommonJs,
}
impl ModuleFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::EcmaScript => "mjs",
            Self::ArkTs => "ts",
            Self::CommonJs => "cjs",
        }
    }
    pub fn output_kind(self) -> &'static str {
        match self {
            Self::EcmaScript => "recovered_es_module",
            Self::ArkTs => "recovered_arkts_module",
            Self::CommonJs => "recovered_commonjs_module",
        }
    }
    /// Oxc has no Ark lazy-import AST/parser support. Ark output validates a
    /// normal-import projection; an Ark compiler must validate the dialect.
    pub fn validation(self) -> &'static str {
        match self {
            Self::EcmaScript => "oxc_parse_and_semantic",
            Self::ArkTs => "oxc_projection_ark_imports_unchecked",
            Self::CommonJs => "oxc_commonjs_wrapper",
        }
    }
}

/// Recovered initializer and module bindings, independent of an output dialect.
/// The original function retains its bytecode CFG and terminal return.
pub struct RecoveredModule {
    pub record_name: String,
    pub entry_method: u32,
    pub metadata: ModuleRecord,
    pub lowered: Lowered,
}

impl RecoveredModule {
    /// Preserve each verified record's actual loader in mixed Ark archives.
    pub fn archive_format(&self) -> ModuleFormat {
        if self.metadata.commonjs.is_some() {
            ModuleFormat::CommonJs
        } else {
            ModuleFormat::ArkTs
        }
    }

    /// The module body excludes the initializer's implicit terminal return.
    pub fn body(&self) -> &[Statement] {
        let body = &self.lowered.function.body;
        match body.split_last() {
            Some((
                Statement {
                    kind: Stmt::Return(None),
                    ..
                },
                rest,
            )) => rest,
            _ => body,
        }
    }

    pub fn emit(&self, format: ModuleFormat) -> Result<String> {
        crate::emit::emit_module_with_format(
            self.body(),
            &self.lowered.imports,
            &self.metadata,
            format,
        )
    }

    pub fn simplified_source(&self, format: ModuleFormat) -> Result<String> {
        crate::emit::emit_simplified_module(
            self.body(),
            &self.lowered.imports,
            &self.metadata,
            format,
        )
    }
}

pub struct DecompiledModule {
    pub format: ModuleFormat,
    pub source: String,
    pub record_name: String,
    pub entry_method: u32,
    pub metadata: ModuleRecord,
    pub body: Vec<Statement>,
    pub lowered: Lowered,
}

impl DecompiledModule {
    /// Produce an independently validated readable view without changing source or IR.
    pub fn simplified_source(&self) -> Result<String> {
        crate::emit::emit_simplified_module(
            &self.body,
            &self.lowered.imports,
            &self.metadata,
            self.format,
        )
    }
}

pub(crate) fn check_flags(abc: &Abc, record: &str, arkts: bool) -> Result<()> {
    ensure!(
        abc.record_field(record, "isCommonjs")? == Some(0)
            && abc.record_field(record, "jsonFileContent")?.is_none(),
        "unsupported_module_kind: ordinary ESM record required"
    );
    let shared = abc.record_field(record, "isSharedModule")?.unwrap_or(0);
    ensure!(
        shared == 0 || (arkts && shared == 1),
        "unsupported_shared_module"
    );
    ensure!(
        abc.record_field(record, "hasTopLevelAwait")?.unwrap_or(0) == 0,
        "unsupported_module_top_level_await"
    );
    Ok(())
}

/// A named import preserves the target's own initialization and runtime
/// identity. Never infer a binding from an unresolved re-export or a
/// namespace object whose loader-specific shape has not been proved.
fn check_shared_request(abc: &Abc, metadata: &ModuleRecord, target: &str, id: usize) -> Result<()> {
    let target_metadata = abc
        .module_record(target)?
        .context("missing shared module metadata")?;
    let entry = abc.module_entry(target)?;
    abc.check_default_call_type(entry)?;
    let at = |index: u16| usize::from(index) == id;
    ensure!(
        entry.function_kind() == 1
            && entry.code.as_ref().is_some_and(|c| c.num_args == 3)
            // A lazy re-export has already been matched to an import.
            // Verify that import against the target's local binding below.
            && (metadata.request_phase(id as u32)? == RequestPhase::Lazy
                || !metadata.indirect_exports.iter().any(|e| at(e.module_request_index)))
            && !metadata
                .star_exports
                .iter()
                .any(|e| at(e.module_request_index)),
        "unsupported_shared_module: invalid entry or re-export"
    );
    let mut found = false;
    for binding in metadata
        .imports
        .iter()
        .filter(|i| at(i.module_request_index))
    {
        ensure!(
            !binding.namespace
                && target_metadata
                    .local_exports
                    .iter()
                    .filter(|e| e.export_name == binding.import_name)
                    .count()
                    == 1
                && !target_metadata
                    .indirect_exports
                    .iter()
                    .any(|e| e.export_name == binding.import_name),
            "unsupported_shared_module: missing or ambiguous local export"
        );
        found = true;
    }
    ensure!(
        found,
        "unsupported_shared_module: expected a named dependency"
    );
    Ok(())
}

/// Restores a supported record as a real ES module, with live export aliases.
/// Dependencies retain serialized requests and must be linked by the caller.
/// Dependencies not verified as same-ABC ESM are reported as diagnostics.
pub fn decompile(abc: &Abc, record_name: &str, isa: &Isa) -> Result<DecompiledModule> {
    decompile_with_format(abc, record_name, isa, ModuleFormat::EcmaScript)
}

pub fn decompile_with_format(
    abc: &Abc,
    record_name: &str,
    isa: &Isa,
    format: ModuleFormat,
) -> Result<DecompiledModule> {
    let module = match format {
        ModuleFormat::CommonJs => crate::commonjs::recover(abc, record_name, isa)?,
        _ => recover_inner(abc, record_name, isa, format == ModuleFormat::ArkTs)?,
    };
    let source = module.emit(format).context("ast_validation_failed")?;
    Ok(DecompiledModule {
        format,
        source,
        body: module.body().to_vec(),
        record_name: module.record_name,
        entry_method: module.entry_method,
        metadata: module.metadata,
        lowered: module.lowered,
    })
}

/// Recover module IR without constructing an Oxc program or generating source.
/// Lazy imports are retained. Choose an appropriate dialect when emitting.
pub fn recover_module(abc: &Abc, record_name: &str, isa: &Isa) -> Result<RecoveredModule> {
    if abc.is_commonjs(record_name)? {
        return crate::commonjs::recover(abc, record_name, isa);
    }
    recover_inner(abc, record_name, isa, true)
}

fn recover_inner(abc: &Abc, record_name: &str, isa: &Isa, arkts: bool) -> Result<RecoveredModule> {
    check_flags(abc, record_name, arkts)?;
    let mut metadata = abc
        .module_record(record_name)?
        .context("missing_module_record")?;
    ensure!(
        arkts || !metadata.has_lazy_requests(),
        "unsupported_lazy_module_requests: select ArkTs output for import lazy declarations"
    );
    for entry in &metadata.imports {
        ensure!(
            !entry.namespace
                || metadata.request_phase(u32::from(entry.module_request_index))?
                    == RequestPhase::Eager,
            "unsupported_lazy_namespace_import"
        );
    }
    if !metadata.indirect_exports.is_empty() && metadata.has_lazy_requests() {
        // A lazy indirect entry must be backed by a real named import of
        // the same phase-specific request. A URL alone is insufficient.
        let named = metadata
            .imports
            .iter()
            .filter(|i| !i.namespace)
            .map(|i| (i.module_request_index, i.import_name.as_str()))
            .collect::<BTreeSet<_>>();
        for entry in &metadata.indirect_exports {
            ensure!(
                metadata.request_phase(u32::from(entry.module_request_index))?
                    == RequestPhase::Eager
                    || named.contains(&(entry.module_request_index, entry.import_name.as_str())),
                "unsupported_lazy_indirect_export: missing matching live binding"
            );
        }
    }
    for entry in &metadata.star_exports {
        ensure!(
            metadata.request_phase(u32::from(entry.module_request_index))? == RequestPhase::Eager,
            "unsupported_lazy_star_export"
        );
    }
    if metadata.shared {
        let bound = metadata
            .imports
            .iter()
            .map(|i| usize::from(i.module_request_index))
            .collect::<BTreeSet<_>>();
        ensure!(
            bound.len() == metadata.module_requests.len(),
            "unsupported_shared_module: side-effect-only request"
        );
    }
    let mut dependency_diagnostics = Vec::new();
    for (id, request) in metadata.module_requests.iter().enumerate() {
        if !abc.is_esm_request(request)? {
            dependency_diagnostics.push(format!(
                "warning: unverified_module_dependency: request {request:?} could not be verified as same-ABC ESM; original request retained, dependency linking and runtime semantics must be supplied by the caller"
            ));
            continue;
        }
        let target = abc
            .local_request_name(request)
            .context("missing local dependency")?;
        check_flags(abc, target, arkts)?;
        if abc.record_field(target, "isSharedModule")? == Some(1) {
            check_shared_request(abc, &metadata, target, id)?;
            metadata.shared_requests.push(u32::try_from(id)?);
        }
    }
    if !metadata.shared_requests.is_empty() {
        dependency_diagnostics.push("Named imports from shared records require the original Ark module graph and shared loader.".into());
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
    let instructions = code.decode(isa).context("decode_failed")?;
    let state = State {
        entry: entry.offset,
        slots: metadata
            .local_exports
            .iter()
            .map(|e| e.slot)
            .collect::<BTreeSet<_>>()
            .into(),
        initialized: BTreeSet::new(),
        before_call: BTreeMap::new(),
    };
    let mut lowered = crate::lower::lower_module(abc, entry, &instructions, isa, &state, arkts)?;
    lowered.diagnostics.extend(dependency_diagnostics);
    // Instantiation resolves every static import, including bindings never read
    // by bytecode. Dropping these would hide missing/ambiguous export errors.
    for entry in &metadata.imports {
        let import = Import {
            phase: metadata.request_phase(u32::from(entry.module_request_index))?,
            module_request_index: u32::from(entry.module_request_index),
            source: entry.module_request.to_string(),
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
    ensure!(
        !lowered.state_machine,
        "unsupported_module_completion: initializer state machine"
    );
    let module = RecoveredModule {
        record_name: record_name.into(),
        entry_method: entry.offset,
        metadata,
        lowered,
    };
    validate_body(module.body(), &state.slots)?;
    Ok(module)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn method() -> Method {
        Method {
            offset: 1,
            name: "entry".into(),
            class_name: "module".into(),
            index_data: 0,
            debug_info_offset: None,
            annotations: vec![],
            code: None,
        }
    }
    fn state() -> State {
        State {
            entry: 1,
            slots: BTreeSet::from([0]).into(),
            initialized: BTreeSet::new(),
            before_call: BTreeMap::new(),
        }
    }
    #[test]
    fn child_snapshots_use_creation_path_not_linear_file_order() {
        // First path initializes x before its child. The other path creates a
        // child with x still Hole and throws. Source scope validation separately
        // rejects exporting the branch-local declaration.
        let instructions = Isa::load()
            .unwrap()
            .decode(&[
                2, 79, 16, 98, 1, 0, 0, 0, 124, 0, 51, 0, 1, 0, 0, 77, 10, 51, 0, 1, 0, 0, 1, 254,
                0, 101,
            ])
            .unwrap();
        let graph = Graph::build(&instructions).unwrap();
        let recovery = recover(
            &method(),
            &instructions,
            &graph,
            &state(),
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
        assert_eq!(recovery.children[&10].initialized, BTreeSet::from([0]));
        assert!(recovery.children[&17].initialized.is_empty());
    }
    #[test]
    fn exception_child_snapshot_precedes_successful_initializer_store() {
        // A call may throw before the store; its handler-created child must see
        // the uninitialized state even though the store precedes it in the file.
        let instructions = Isa::load()
            .unwrap()
            .decode(&[0, 41, 0, 124, 0, 77, 10, 51, 0, 1, 0, 0, 1, 254, 0, 101])
            .unwrap();
        let layout = crate::exception::ExceptionLayout {
            regions: vec![crate::exception::Region {
                start: 1,
                end: 3,
                handler: 7,
                handler_end: 15,
            }],
        };
        let graph = Graph::build_with_layout(&instructions, &layout).unwrap();
        let recovery = recover(
            &method(),
            &instructions,
            &graph,
            &state(),
            &Default::default(),
            &layout,
        )
        .unwrap();
        assert!(recovery.children[&7].initialized.is_empty());
        assert_eq!(recovery.origins[0].operation, "initialize");
    }
    #[test]
    fn module_entry_does_not_inherit_child_initialization_assumptions() {
        let instructions = Isa::load().unwrap().decode(&[0, 124, 0, 101]).unwrap();
        let graph = Graph::build(&instructions).unwrap();
        let mut incoming = state();
        incoming.initialized.insert(0);
        let recovery = recover(
            &method(),
            &instructions,
            &graph,
            &incoming,
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
        assert_eq!(recovery.origins[0].operation, "initialize");
    }
}
