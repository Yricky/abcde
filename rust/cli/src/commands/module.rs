use super::{module_sidecar, select_entry, view_with_sidecar};
use crate::{
    args::{ModuleArgs, ModuleIrArgs},
    input, ir_report, output,
};
use abcde::{abc::Abc, isa::Isa};
use anyhow::Result;

pub fn run(args: ModuleArgs) -> Result<()> {
    output::check_output_targets(args.out.as_deref(), args.ir.as_deref())?;
    let isa = Isa::load()?;
    let entries = input::entries(&args.input)?;
    let entry = select_entry(&entries, args.entry.as_deref())?;
    let bytes = input::read(&args.input, entry)?;
    let abc = Abc::parse(bytes)?;
    let result = abcde::module::decompile_with_format(&abc, &args.record, &isa, args.format)?;
    for diagnostic in &result.lowered.diagnostics {
        eprintln!("note: {diagnostic}");
    }
    let source = view_with_sidecar(
        args.view,
        args.ir.as_deref(),
        args.ir.as_ref().map(|_| module_sidecar(&result, &abc)),
        &result.source,
        || result.simplified_source(),
    )?;
    output::output(&source, args.out.as_deref())
}

pub fn run_ir(args: ModuleIrArgs) -> Result<()> {
    output::check_output_targets(Some(&args.out), None)?;
    let isa = Isa::load()?;
    let entries = input::entries(&args.input)?;
    let entry = select_entry(&entries, args.entry.as_deref())?;
    let bytes = input::read(&args.input, entry)?;
    let hash = input::digest(&bytes);
    let abc = Abc::parse(bytes)?;
    let module = abcde::module::recover_module(&abc, &args.record, &isa)?;
    ir_report::module(&args.out, entry, &hash, &module)
}
