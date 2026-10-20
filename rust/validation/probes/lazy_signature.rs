//! Standalone compiler round-trip probe; compile against the current abcde-core.
use abcde::{abc::Abc, isa::Isa};
use std::{collections::BTreeMap, fs};

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).expect("ABC path");
    let record = std::env::args().nth(2).expect("record name");
    let abc = Abc::parse(fs::read(path)?)?;
    let metadata = abc.module_record(&record)?.expect("module record");
    let requests: Vec<_> = metadata
        .module_requests
        .iter()
        .enumerate()
        .map(|(index, source)| Ok((source, metadata.request_phase(index as u32)?)))
        .collect::<anyhow::Result<_>>()?;
    let mut imports: Vec<_> = metadata
        .imports
        .iter()
        .map(|entry| {
            Ok((
                entry.module_request.clone(),
                format!(
                    "{:?}",
                    metadata.request_phase(u32::from(entry.module_request_index))?
                ),
                entry.import_name.clone(),
                entry.namespace,
            ))
        })
        .collect::<anyhow::Result<_>>()?;
    imports.sort();
    let isa = Isa::load()?;
    let mut reads = BTreeMap::<(String, String, String), usize>::new();
    for method in abc.methods.iter().filter(|m| m.class_name == record) {
        if let Some(code) = &method.code {
            for instruction in code.decode(&isa)? {
                if matches!(
                    instruction.name.as_str(),
                    "callruntime.ldlazymodulevar" | "callruntime.wideldlazymodulevar"
                ) {
                    let entry = &metadata.imports[usize::try_from(instruction.operand(0)?)?];
                    let phase = metadata.request_phase(u32::from(entry.module_request_index))?;
                    *reads
                        .entry((
                            entry.module_request.clone(),
                            format!("{phase:?}"),
                            entry.import_name.clone(),
                        ))
                        .or_default() += 1;
                }
            }
        }
    }
    let mut exports: Vec<_> = metadata
        .local_exports
        .iter()
        .map(|e| &e.export_name)
        .collect();
    exports.sort();
    println!(
        "{}",
        serde_json::json!({"version":abc.version,"requests":requests,"imports":imports,"lazy_reads":reads.into_iter().collect::<Vec<_>>(),"exports":exports})
    );
    Ok(())
}
