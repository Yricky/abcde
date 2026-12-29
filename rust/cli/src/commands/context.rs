use super::select_entry;
use crate::{
    args::{ContextIrArgs, IndexContextsArgs},
    input, ir_report, output,
};
use abcde::{abc::Abc, isa::Isa};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    time::Instant,
};

pub fn run_ir(args: ContextIrArgs) -> Result<()> {
    output::check_output_targets(Some(&args.out), None)?;
    let isa = Isa::load()?;
    let entries = input::entries(&args.input)?;
    let entry = select_entry(&entries, args.entry.as_deref())?;
    let bytes = input::read(&args.input, entry)?;
    let hash = input::digest(&bytes);
    let abc = Abc::parse(bytes)?;
    let index = abcde::context::ContextIndex::build(&abc, &isa)?;
    let template = index.lower_template(&abc, &isa, &args.context)?;
    ir_report::context(&args.out, entry, &hash, &template)
}

pub fn run_index(args: IndexContextsArgs) -> Result<()> {
    let out: &Path = &args.out;
    ensure!(
        fs::symlink_metadata(out).is_err(),
        "report directory already exists: {}",
        out.display()
    );
    fs::create_dir_all(out)?;
    let isa = Isa::load()?;
    let entries = input::entries(&args.input)?;
    let started = Instant::now();
    let input_sha = input::file_digest(&args.input)?;
    let mut reports: Vec<Value> = Vec::new();
    for (entry_number, entry) in entries.iter().enumerate() {
        eprintln!(
            "indexing ABC {}/{}: {entry}",
            entry_number + 1,
            entries.len()
        );
        let bytes = match input::read(&args.input, entry) {
            Ok(bytes) => bytes,
            Err(error) => {
                reports.push(json!({"entry":entry,"complete":false,"status":"read_failed","error":format!("{error:#}")}));
                continue;
            }
        };
        let sha = input::digest(&bytes);
        let size = bytes.len();
        let abc = match Abc::parse(bytes) {
            Ok(abc) => abc,
            Err(error) => {
                reports.push(json!({"entry":entry,"sha256":sha,"size":size,"complete":false,"status":"parse_failed","error":format!("{error:#}")}));
                continue;
            }
        };
        let index = match abcde::context::ContextIndex::build(&abc, &isa) {
            Ok(index) => index,
            Err(error) => {
                reports.push(json!({"entry":entry,"sha256":sha,"size":size,"complete":false,"status":"index_failed","error":format!("{error:#}")}));
                continue;
            }
        };
        let directory = format!("abc-{entry_number}");
        let dir = out.join(&directory);
        fs::create_dir(&dir)?;
        output::write_jsonl(&dir.join("methods.jsonl"), &index.methods)?;
        output::write_jsonl(&dir.join("records.jsonl"), &index.records)?;
        output::write_jsonl(&dir.join("creations.jsonl"), &index.creations)?;
        output::write_jsonl(&dir.join("sendable-classes.jsonl"), &index.sendable_classes)?;
        output::write_jsonl(&dir.join("contexts.jsonl"), &index.contexts)?;
        output::write_jsonl(&dir.join("diagnostics.jsonl"), &index.diagnostics)?;
        let unique_methods: BTreeSet<_> = index
            .contexts
            .iter()
            .map(|context| context.method)
            .collect();
        let mut roles = BTreeMap::<&str, usize>::new();
        for context in &index.contexts {
            *roles.entry(&context.role).or_default() += 1;
        }
        let mut creation_opcodes = BTreeMap::<&str, usize>::new();
        let mut creation_roles = BTreeMap::<&str, usize>::new();
        let mut targets = BTreeSet::new();
        for edge in &index.creations {
            *creation_opcodes.entry(&edge.opcode).or_default() += 1;
            *creation_roles.entry(&edge.role).or_default() += 1;
            if edge.valid_local_target {
                targets.extend(edge.target_method);
            }
        }
        reports.push(json!({
            "entry":entry,"sha256":sha,"size":size,"version":abc.version,
            "abc_fingerprint":index.abc_fingerprint,"status":"indexed", "complete":!index.truncated,
            "truncated":index.truncated, "structural_truncated":index.structural_truncated,
            "diagnostics_truncated":index.diagnostics_truncated,
            "counts":{"methods":index.methods.len(),"records":index.records.len(),
                "sendable_classes":index.sendable_classes.len(),
                "creation_relationships":index.creations.len(),"context_instances":index.contexts.len(),
                "unique_context_methods":unique_methods.len(),"diagnostics":index.diagnostics.len(),"context_roles":roles,
                "unique_referenced_methods":targets.len(),"creation_opcodes":creation_opcodes,"creation_roles":creation_roles,
                "decoded_methods":index.methods.iter().filter(|m|m.decoded).count(),
                "ownership_proven_relationships":index.creations.iter().filter(|edge|edge.ownership_proven).count(),
                "parsed_module_records":index.records.iter().filter(|record|record.metadata.is_some()).count(),
                "verified_commonjs_roots":index.records.iter().filter(|record|record.commonjs.is_some()).count(),
                "verified_module_roots":index.records.iter().filter(|record|record.verified_root).count()},
            "method_records":format!("{directory}/methods.jsonl"),
            "record_records":format!("{directory}/records.jsonl"),
            "creation_records":format!("{directory}/creations.jsonl"),
            "sendable_class_records":format!("{directory}/sendable-classes.jsonl"),
            "context_records":format!("{directory}/contexts.jsonl"),
            "diagnostic_records":format!("{directory}/diagnostics.jsonl")
        }));
        eprintln!(
            "{entry}: {} relationships, {} context instances ({} unique methods)",
            index.creations.len(),
            index.contexts.len(),
            unique_methods.len()
        );
    }
    let report = json!({"schema":1,"engine_version":env!("CARGO_PKG_VERSION"),
        "isa_schema_version":isa.version,"input":args.input,"input_sha256":input_sha,
        "elapsed_seconds":started.elapsed().as_secs_f64(),"output_kind":"whole_abc_context_index",
        "original_source_recovered":false,"complete":reports.iter().all(|entry|entry["complete"]==true),
        "notes":["Structural relationships and certified contexts are separate from whole-function source generation.",
            "Complete means discovery was not budget-truncated; diagnostics and unknown contexts remain explicit.",
            "Context instances are creation paths, not additional independently emitted methods.",
            "Private method, record and binding names are retained in the per-ABC JSONL files."],
        "entries":reports});
    output::write_json(&out.join("summary.json"), &report)?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"report":out.join("summary.json"),"entries":report["entries"],"complete":report["complete"]})
        )?
    );
    Ok(())
}
