//! Serialize an IR snapshot and its borrowed analyses directly to the writer.
//! A flow budget error leaves the recovered tree and lexical index available.
use abcde::{
    abc::Method,
    analysis::{Index, dataflow::DataFlow, values::CallOrigins},
    async_recovery::AsyncOrigin,
    bindings::BindingOrigin,
    cfg::Graph,
    context::{ContextFact, ContextTemplate, ModuleBindingRequirement},
    exception::ExceptionOrigin,
    ir::{Function, Import, Statement},
    lexical::Slot,
    lower::{ClassOrigin, ClosureOrigin, Lowered},
    metadata::ModuleRecord,
    module::{RecoveredModule, SlotOrigin},
};
use anyhow::Result;
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
#[serde(tag = "output_kind", rename_all = "snake_case")]
enum Subject<'a> {
    RecoveredModuleIr {
        record: &'a str,
        entry_method: u32,
        metadata: &'a ModuleRecord,
        body: &'a [Statement],
    },
    RecoveredMethodIr {
        method: serde_json::Value,
        function: &'a Function,
    },
    ContextualFunctionIrTemplate {
        standalone_callable: bool,
        context: &'a ContextFact,
        function: &'a Function,
        function_kind: u8,
        arrow: bool,
        runtime_name: &'a str,
        runtime_length: u32,
        required_lexical: &'a [Slot],
        required_module: &'a [ModuleBindingRequirement],
    },
}

#[derive(Serialize)]
struct Report<'a> {
    schema: u32,
    engine_version: &'static str,
    original_source_recovered: bool,
    entry: &'a str,
    abc_sha256: &'a str,
    #[serde(flatten)]
    subject: Subject<'a>,
    imports: &'a [Import],
    cfg: &'a Graph,
    state_machine: bool,
    diagnostics: &'a [String],
    classes: &'a [ClassOrigin],
    closures: &'a [ClosureOrigin],
    import_origins: &'a [BindingOrigin],
    module_origins: &'a [SlotOrigin],
    exception_origins: &'a [ExceptionOrigin],
    async_origins: &'a [AsyncOrigin],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    concurrent_origins: &'a [abcde::concurrent::ConcurrentOrigin],
    lexical_slots: &'a [Slot],
    analysis: &'a Index<'a>,
    dataflow: Option<&'a DataFlow>,
    dataflow_diagnostic: Option<String>,
    call_origins: Option<Vec<CallOrigins<'a>>>,
    call_origins_diagnostic: Option<String>,
    notes: &'static [&'static str],
}

pub(super) fn module(out: &Path, entry: &str, hash: &str, module: &RecoveredModule) -> Result<()> {
    let subject = Subject::RecoveredModuleIr {
        record: &module.record_name,
        entry_method: module.entry_method,
        metadata: &module.metadata,
        body: module.body(),
    };
    write(
        out,
        entry,
        hash,
        subject,
        &module.lowered,
        Index::module(module)?,
    )
}

pub(super) fn method(
    out: &Path,
    entry: &str,
    hash: &str,
    method: &Method,
    lowered: &Lowered,
) -> Result<()> {
    let subject = Subject::RecoveredMethodIr {
        method: crate::commands::metadata(method),
        function: &lowered.function,
    };
    let index = Index::method(lowered)?;
    write(out, entry, hash, subject, lowered, index)
}

pub(super) fn context(
    out: &Path,
    entry: &str,
    hash: &str,
    template: &ContextTemplate,
) -> Result<()> {
    let subject = Subject::ContextualFunctionIrTemplate {
        standalone_callable: false,
        context: &template.context,
        function: &template.lowered.function,
        function_kind: template.function_kind,
        arrow: template.arrow,
        runtime_name: &template.runtime_name,
        runtime_length: template.runtime_length,
        required_lexical: &template.required_lexical,
        required_module: &template.required_module,
    };
    write(
        out,
        entry,
        hash,
        subject,
        &template.lowered,
        Index::template(template)?,
    )
}

fn write(
    out: &Path,
    entry: &str,
    hash: &str,
    subject: Subject<'_>,
    lowered: &Lowered,
    index: Index<'_>,
) -> Result<()> {
    let values = index.values();
    let (dataflow, dataflow_diagnostic) = match &values {
        Ok(values) => (Some(values.dataflow()), None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    let (call_origins, call_origins_diagnostic) =
        match values.as_ref().ok().map(|v| v.call_origins()).transpose() {
            Ok(result) => (result, None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
    crate::output::write_json(
        out,
        &Report {
            schema: 2,
            engine_version: env!("CARGO_PKG_VERSION"),
            original_source_recovered: false,
            entry,
            abc_sha256: hash,
            subject,
            imports: &lowered.imports,
            cfg: &lowered.graph,
            state_machine: lowered.state_machine,
            diagnostics: &lowered.diagnostics,
            classes: &lowered.classes,
            closures: &lowered.closures,
            import_origins: &lowered.import_origins,
            module_origins: &lowered.module_origins,
            exception_origins: &lowered.exception_origins,
            async_origins: &lowered.async_origins,
            concurrent_origins: &lowered.concurrent_origins,
            lexical_slots: &lowered.lexical_slots,
            analysis: &index,
            dataflow,
            dataflow_diagnostic,
            call_origins,
            call_origins_diagnostic,
            notes: &[
                "IDs are zero-based positions in the corresponding index tables for this IR snapshot.",
                "Data flow is intraprocedural. Check tracking before interpreting empty reaching-definition lists.",
                "Calls include generated helpers. Use invocation for confirmed bytecode calls, then check control.reachable separately.",
                "Call origins follow local copies and property reads only. Check cycle, truncated, and dynamic keys.",
                "A binding's import_index refers to imports. Bytecode slot numbers are recorded in import_origins.",
                "Offsets are relative to the owning method. The bytecode CFG describes the root method only.",
                "Context templates require the selected creation path and shared external bindings.",
                "Context template imports are listed once in top-level imports (shared with binding import_index).",
                "analysis expressions/statements include kind (IR variant tag) and expressions include role (slot label).",
            ],
        },
    )
}
