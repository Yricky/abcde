//! Standalone real-module readability probe. Link against current abcde-core and
//! serde_json. Arguments: input.abc manifest.json new-output-directory.
//! Manifest entries: {record, format: "esm"|"arkts", baseline: source-path}.
//! Outputs private source samples only to the explicitly supplied new directory.
use abcde::{abc::Abc, isa::Isa, module::ModuleFormat};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, time::Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let abc = Abc::parse(fs::read(&args[1])?)?;
    let entries: Vec<Value> = serde_json::from_slice(&fs::read(&args[2])?)?;
    let out = PathBuf::from(&args[3]);
    fs::create_dir(&out)?;
    let isa = Isa::load()?;
    let mut rows = vec![];
    let start = Instant::now();
    for (index, entry) in entries.iter().enumerate() {
        let record = entry["record"].as_str().unwrap();
        let format = if entry["format"] == "arkts" {
            ModuleFormat::ArkTs
        } else {
            ModuleFormat::EcmaScript
        };
        let full = abcde::module::decompile_with_format(&abc, record, &isa, format)?;
        let simplified = full.simplified_source()?;
        let baseline = fs::read_to_string(entry["baseline"].as_str().unwrap())?;
        let unchanged = full.source == baseline;
        let ext = format.extension();
        fs::write(out.join(format!("{index}-full.{ext}")), &full.source)?;
        fs::write(out.join(format!("{index}-simplified.{ext}")), &simplified)?;
        rows.push(json!({"index":index,"format":entry["format"],"full_bytes":full.source.len(),"simplified_bytes":simplified.len(),"full_lines":full.source.lines().count(),"simplified_lines":simplified.lines().count(),"full_acc_assignments":full.source.matches("__abc_acc =").count(),"simplified_acc_assignments":simplified.matches("__abc_acc =").count(),"matches_saved_artifact":unchanged,"zero_requests":full.metadata.module_requests.is_empty()}));
    }
    let sum = |key: &str| rows.iter().map(|r| r[key].as_u64().unwrap()).sum::<u64>();
    let report = json!({"modules":rows.len(),"elapsed_seconds":start.elapsed().as_secs_f64(),"full_bytes":sum("full_bytes"),"simplified_bytes":sum("simplified_bytes"),"full_lines":sum("full_lines"),"simplified_lines":sum("simplified_lines"),"full_acc_assignments":sum("full_acc_assignments"),"simplified_acc_assignments":sum("simplified_acc_assignments"),"rows":rows});
    fs::write(out.join("report.json"), serde_json::to_vec_pretty(&report)?)?;
    println!(
        "{}",
        json!({"modules":rows.len(),"report":out.join("report.json")})
    );
    Ok(())
}
