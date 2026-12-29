use super::{metadata, method_offset, select_entry};
use crate::{args::DisasmArgs, input, output};
use abcde::{abc::Abc, isa::Isa};
use anyhow::{Context, Result};
use serde_json::json;

pub fn run(args: DisasmArgs) -> Result<()> {
    let isa = Isa::load()?;
    let entries = input::entries(&args.selector.input)?;
    let entry = select_entry(&entries, args.selector.entry.as_deref())?;
    let bytes = input::read(&args.selector.input, entry)?;
    let abc = Abc::parse(bytes)?;
    let method = method_offset(&abc, args.selector.method)?;
    let instructions = method
        .code
        .as_ref()
        .context("method has no code")?
        .decode(&isa)?;
    output::output(
        &serde_json::to_string_pretty(
            &json!({"method":metadata(method),"instructions":instructions}),
        )?,
        args.out.as_deref(),
    )
}
