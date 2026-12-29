pub mod context;
pub mod decompile;
pub mod disasm;
pub mod inspect;
pub mod module;
pub mod scan;

use crate::{
    args::{Command, View},
    output,
};
use abcde::{abc::Method, module::ModuleFormat};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

pub fn run(command: Command) -> Result<()> {
    match command {
        Command::Inspect(args) => inspect::run(args),
        Command::Disasm(args) => disasm::run(args),
        Command::Decompile(args) => decompile::run(args),
        Command::MethodIr(args) => decompile::run_ir(args),
        Command::Module(args) => module::run(args),
        Command::ModuleIr(args) => module::run_ir(args),
        Command::Scan(args) => scan::run_methods(args),
        Command::ScanModules(args) => scan::run_modules(args),
        Command::IndexContexts(args) => context::run_index(args),
        Command::ContextIr(args) => context::run_ir(args),
    }
}

pub(crate) fn select_entry<'a>(entries: &'a [String], entry: Option<&'a str>) -> Result<&'a str> {
    if let Some(entry) = entry {
        ensure!(
            entries.iter().any(|e| e == entry),
            "entry not found; available: {entries:?}"
        );
        Ok(entry)
    } else {
        ensure!(entries.len() == 1, "choose --entry from {entries:?}");
        Ok(&entries[0])
    }
}

pub(crate) fn method_offset(abc: &abcde::abc::Abc, offset: u32) -> Result<&abcde::abc::Method> {
    abc.methods
        .iter()
        .find(|m| m.offset == offset)
        .with_context(|| format!("method 0x{offset:x} not found"))
}

pub(crate) fn metadata(method: &Method) -> Value {
    json!({"offset":format!("0x{:x}",method.offset),"name":method.name,"class":method.class_name,
        "index_data":method.index_data,"function_kind":method.function_kind(),"debug_info_offset":method.debug_info_offset,
        "code_size":method.code.as_ref().map(|c|c.bytes.len()),"num_vregs":method.code.as_ref().map(|c|c.num_vregs),
        "num_args":method.code.as_ref().map(|c|c.num_args),"exception_regions":method.code.as_ref().map(|c|c.tries.len())})
}

pub(crate) fn sidecar(result: &abcde::Decompiled, method: &Method) -> Value {
    json!({"method":metadata(method),"function":result.lowered.function,"cfg":result.lowered.graph,
        "state_machine":result.lowered.state_machine,"diagnostics":result.lowered.diagnostics,
        "elided_dead_hidden_copy_offsets":result.lowered.elided_offsets,
        "imports":result.lowered.imports,"import_origins":result.lowered.import_origins,
        "async_origins":result.lowered.async_origins,
        "exception_origins":result.lowered.exception_origins,"property_definitions":result.lowered.property_definitions,"module_origins":result.lowered.module_origins,"classes":result.lowered.classes,"closures":result.lowered.closures,"lexical_slots":result.lowered.lexical_slots,"lexical_environments":result.lowered.lexical_environments,"literal_buffers":result.lowered.literal_buffers,
        "elided_lexical_offsets":result.lowered.elided_lexical_offsets,
        "origin_unit":"byte offset relative to method code; synthetic nodes have empty offsets",
        "output_kind":result.output_kind(),"source_format":result.format.name(),"source_validation":result.format.validation(),"original_source_recovered":false})
}

pub(crate) fn module_sidecar(
    result: &abcde::module::DecompiledModule,
    abc: &abcde::abc::Abc,
) -> Value {
    json!({"schema":1,"output_kind":result.format.output_kind(),"source_extension":result.format.extension(),"validation":result.format.validation(),"original_source_recovered":false,
        "record":result.record_name,"initializer":metadata(abc.method(result.entry_method).expect("parsed module method")),
        "metadata":result.metadata,"body":result.body,"cfg":result.lowered.graph,
        "exception_origins":result.lowered.exception_origins,
        "async_origins":result.lowered.async_origins,
        "concurrent_origins":result.lowered.concurrent_origins,
        "module_origins":result.lowered.module_origins,"classes":result.lowered.classes,"closures":result.lowered.closures,
        "import_origins":result.lowered.import_origins,"imports":result.lowered.imports,
        "lexical_slots":result.lowered.lexical_slots,"property_definitions":result.lowered.property_definitions,
        "diagnostics":result.lowered.diagnostics,
        "origin_unit":"byte offset relative to owner method code; synthetic nodes have empty offsets"})
}

/// Write the diagnostic sidecar IR (when requested) BEFORE computing the
/// selected source view, so a failing simplified view never loses `--ir`.
pub(crate) fn view_with_sidecar(
    view: View,
    ir: Option<&Path>,
    sidecar_value: Option<Value>,
    full: &str,
    simplified: impl FnOnce() -> Result<String>,
) -> Result<String> {
    if let (Some(path), Some(sidecar_value)) = (ir, sidecar_value) {
        output::write_json(path, &sidecar_value)?;
    }
    match view {
        View::Simplified => simplified().context("simplified source unavailable"),
        View::Full => Ok(full.to_owned()),
    }
}

pub(crate) fn method_module_kind(module_format: ModuleFormat) -> &'static str {
    match module_format {
        ModuleFormat::EcmaScript => "recovered_es_modules",
        ModuleFormat::ArkTs => "recovered_arkts_modules",
        ModuleFormat::CommonJs => "recovered_commonjs_modules",
    }
}
