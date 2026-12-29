use super::{metadata, select_entry};
use crate::{args::InspectArgs, input, output};
use abcde::abc::Abc;
use anyhow::Result;
use serde_json::json;

pub fn run(args: InspectArgs) -> Result<()> {
    let entries = input::entries(&args.input)?;
    let entry = select_entry(&entries, args.entry.as_deref())?;
    let bytes = input::read(&args.input, entry)?;
    let hash = input::digest(&bytes);
    let abc = Abc::parse(bytes)?;
    let filtered: Vec<_> = abc
        .methods
        .iter()
        .filter(|m| {
            args.filter
                .as_deref()
                .is_none_or(|s| m.name.contains(s) || m.class_name.contains(s))
        })
        .collect();
    let methods: Vec<_> = filtered
        .iter()
        .take(args.limit.unwrap_or(20))
        .map(|m| metadata(m))
        .collect();
    output::output(
        &serde_json::to_string_pretty(&json!({
            "entry":entry,
            "sha256":hash,
            "version":abc.version,
            "methods_total":abc.methods.len(),
            "methods_matching":filtered.len(),
            "methods":methods
        }))?,
        None,
    )
}
