use super::{method_offset, select_entry, sidecar, view_with_sidecar};
use crate::{
    args::{DecompileArgs, MethodIrArgs},
    input, ir_report, output,
};
use abcde::{abc::Abc, isa::Isa};
use anyhow::Result;

pub fn run(args: DecompileArgs) -> Result<()> {
    output::check_output_targets(args.out.as_deref(), args.ir.as_deref())?;
    let isa = Isa::load()?;
    let entries = input::entries(&args.selector.input)?;
    let entry = select_entry(&entries, args.selector.entry.as_deref())?;
    let bytes = input::read(&args.selector.input, entry)?;
    let abc = Abc::parse(bytes)?;
    let method = method_offset(&abc, args.selector.method)?;
    let result = abcde::recover_method(&abc, method, &isa)?.into_method(args.format)?;
    for diagnostic in &result.lowered.diagnostics {
        eprintln!("note: {diagnostic}");
    }
    let source = view_with_sidecar(
        args.view,
        args.ir.as_deref(),
        args.ir.as_ref().map(|_| sidecar(&result, method)),
        &result.source,
        || result.simplified_source(),
    )?;
    output::output(&source, args.out.as_deref())
}

pub fn run_ir(args: MethodIrArgs) -> Result<()> {
    output::check_output_targets(Some(&args.out), None)?;
    let isa = Isa::load()?;
    let entries = input::entries(&args.selector.input)?;
    let entry = select_entry(&entries, args.selector.entry.as_deref())?;
    let bytes = input::read(&args.selector.input, entry)?;
    let hash = input::digest(&bytes);
    let abc = Abc::parse(bytes)?;
    let method = method_offset(&abc, args.selector.method)?;
    let lowered = abcde::recover_method(&abc, method, &isa)?;
    ir_report::method(&args.out, entry, &hash, method, &lowered)
}
