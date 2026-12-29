use super::{metadata, method_module_kind, module_sidecar, sidecar};
use crate::{
    args::{ScanArgs, ScanModulesArgs, module_format_name},
    input, output,
};
use abcde::{MethodFormat, module::ModuleFormat};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::Instant,
};

pub fn run_methods(args: ScanArgs) -> Result<()> {
    scan(ScanJob {
        input: args.input,
        out: args.out,
        limit: args.limit,
        emit_all: args.emit_all,
        kind: ScanKind::Methods(args.format),
    })
}

pub fn run_modules(args: ScanModulesArgs) -> Result<()> {
    scan(ScanJob {
        input: args.input,
        out: args.out,
        limit: args.limit,
        emit_all: args.emit_all,
        kind: ScanKind::Modules(args.format),
    })
}

enum ScanKind {
    Methods(MethodFormat),
    Modules(ModuleFormat),
}

impl ScanKind {
    fn is_modules(&self) -> bool {
        matches!(self, Self::Modules(_))
    }
    fn output_kind(&self) -> &'static str {
        match self {
            Self::Methods(MethodFormat::ArkTs) => "arkts_method_fragments",
            Self::Methods(MethodFormat::EcmaScript) => "method_fragments",
            Self::Modules(format) => method_module_kind(*format),
        }
    }
}

struct ScanJob {
    input: PathBuf,
    out: PathBuf,
    limit: Option<usize>,
    emit_all: bool,
    kind: ScanKind,
}

#[derive(Default, Serialize)]
struct Counts {
    methods_total: usize,
    methods_scanned: usize,
    no_code: usize,
    decoded: usize,
    instructions: usize,
    decode_failed: usize,
    emitted: usize,
    structured: usize,
    state_machine: usize,
    lowering_failed: usize,
    ast_validation_failed: usize,
    emitted_with_imports: usize,
    emitted_with_lazy_imports: usize,
    emitted_with_lexical_environments: usize,
    emitted_with_literal_buffers: usize,
    emitted_with_closures: usize,
    emitted_with_method_creations: usize,
    recovered_method_creations: usize,
    recovered_nested_functions: usize,
    emitted_with_property_definitions: usize,
    emitted_with_classes: usize,
    emitted_with_class_self_captures: usize,
    recovered_class_self_bindings: usize,
    recovered_class_instances: usize,
    emitted_with_derived_classes: usize,
    recovered_derived_class_instances: usize,
    emitted_with_exception_regions: usize,
    recovered_catch_regions: usize,
}

fn failure_key(message: &str) -> String {
    for body in ["closure_body", "class_body"] {
        if message.starts_with(&format!("{body} at "))
            && let Some((_, cause)) = message.split_once(": ")
        {
            let key = failure_key(cause);
            return if key.starts_with(&format!("{body}: ")) {
                key
            } else {
                format!("{body}: {key}")
            };
        }
    }
    if (message.starts_with("lexical_analysis at ")
        || message.starts_with("lexical_recovery at ")
        || message.starts_with("invalid_literal_buffer at "))
        && let Some((_, cause)) = message.split_once(": ")
    {
        return failure_key(cause);
    }
    if message.starts_with("unsupported_instruction: ") {
        return message.split(" at ").next().unwrap_or(message).into();
    }
    if let Some((prefix, _)) = message.split_once(':') {
        return prefix.into();
    }
    message.into()
}

fn scan(job: ScanJob) -> Result<()> {
    let out: &Path = &job.out;
    ensure!(
        !out.exists(),
        "report directory already exists: {}; choose a new directory",
        out.display()
    );
    fs::create_dir_all(out)?;
    let isa = abcde::isa::Isa::load()?;
    let entries = input::entries(&job.input)?;
    let started = Instant::now();
    let input_sha = input::file_digest(&job.input)?;
    let limit = job.limit.unwrap_or(usize::MAX);
    let limit_str = job.limit.map(|n| n.to_string());
    let mut reports = Vec::new();
    for (entry_index, entry) in entries.iter().enumerate() {
        eprintln!("reading ABC {}/{}: {entry}", entry_index + 1, entries.len());
        let bytes = match input::read(&job.input, entry) {
            Ok(bytes) => bytes,
            Err(error) => {
                reports.push(json!({"entry":entry,"complete":false,"status":"read_failed","error":format!("{error:#}")}));
                continue;
            }
        };
        let abc_size = bytes.len();
        let abc_sha = input::digest(&bytes);
        let abc = match abcde::abc::Abc::parse(bytes) {
            Ok(abc) => abc,
            Err(error) => {
                reports.push(json!({"entry":entry,"sha256":abc_sha,"size":abc_size,"complete":false,"status":"parse_failed","error":format!("{error:#}")}));
                continue;
            }
        };
        let dir = out.join(format!("abc-{entry_index}"));
        fs::create_dir(&dir)?;
        if let ScanKind::Modules(format) = job.kind {
            let (counts, failures, samples) = scan_module_records(&job, format, &isa, &abc, &dir)?;
            reports.push(json!({"entry":entry,"sha256":abc_sha,"size":abc_size,"version":abc.version,
                "status":"scanned","complete":counts.records_scanned==counts.records_total,"counts":counts,
                "failures_by_first_reason":failures,"samples":samples,"module_records":format!("abc-{entry_index}/modules.jsonl")}));
            continue;
        }
        let method_format = match job.kind {
            ScanKind::Methods(format) => format,
            ScanKind::Modules(_) => unreachable!(),
        };
        let mut records = BufWriter::new(File::create(dir.join("methods.jsonl"))?);
        let mut counts = Counts {
            methods_total: abc.methods.len(),
            ..Counts::default()
        };
        let mut failures = BTreeMap::<String, usize>::new();
        let mut opcode_counts = BTreeMap::<String, usize>::new();
        let mut samples = Vec::new();
        for method in abc.methods.iter().take(limit) {
            counts.methods_scanned += 1;
            let mut record = metadata(method);
            match &method.code {
                None => {
                    counts.no_code += 1;
                    record["status"] = "no_code".into();
                }
                Some(code) => match code.decode(&isa) {
                    Err(error) => {
                        counts.decode_failed += 1;
                        record["status"] = "decode_failed".into();
                        record["error"] = format!("{error:#}").into();
                    }
                    Ok(instructions) => {
                        counts.decoded += 1;
                        counts.instructions += instructions.len();
                        for i in &instructions {
                            *opcode_counts.entry(i.name.clone()).or_default() += 1;
                        }
                        match abcde::lower::lower_with_isa(&abc, method, &instructions, &isa)
                            .and_then(|lowered| lowered.into_method(method_format))
                        {
                            Err(error) => {
                                let text = format!("{error:#}");
                                let status = if text.starts_with("ast_validation_failed") {
                                    counts.ast_validation_failed += 1;
                                    "ast_validation_failed"
                                } else {
                                    counts.lowering_failed += 1;
                                    "lowering_failed"
                                };
                                *failures.entry(failure_key(&text)).or_default() += 1;
                                record["status"] = status.into();
                                record["error"] = text.into();
                            }
                            Ok(result) => {
                                counts.emitted += 1;
                                counts.emitted_with_exception_regions +=
                                    usize::from(!result.lowered.exception_origins.is_empty());
                                counts.recovered_catch_regions +=
                                    result.lowered.exception_origins.len();
                                counts.emitted_with_classes +=
                                    usize::from(!result.lowered.classes.is_empty());
                                counts.recovered_class_instances += result.lowered.classes.len();
                                let self_bindings = result
                                    .lowered
                                    .classes
                                    .iter()
                                    .map(|class| class.self_bindings.len())
                                    .sum::<usize>();
                                counts.emitted_with_class_self_captures +=
                                    usize::from(self_bindings != 0);
                                counts.recovered_class_self_bindings += self_bindings;
                                let derived = result
                                    .lowered
                                    .classes
                                    .iter()
                                    .filter(|class| class.derived)
                                    .count();
                                counts.emitted_with_derived_classes += usize::from(derived != 0);
                                counts.recovered_derived_class_instances += derived;
                                counts.emitted_with_property_definitions +=
                                    usize::from(result.lowered.property_definitions != 0);
                                counts.emitted_with_closures +=
                                    usize::from(!result.lowered.closures.is_empty());
                                counts.recovered_nested_functions += result.lowered.closures.len();
                                let method_creations = result
                                    .lowered
                                    .closures
                                    .iter()
                                    .filter(|creation| creation.creation_opcode == "definemethod")
                                    .count();
                                counts.emitted_with_method_creations +=
                                    usize::from(method_creations != 0);
                                counts.recovered_method_creations += method_creations;
                                counts.emitted_with_imports +=
                                    usize::from(!result.lowered.imports.is_empty());
                                counts.emitted_with_lexical_environments +=
                                    usize::from(result.lowered.lexical_environments != 0);
                                counts.emitted_with_literal_buffers +=
                                    usize::from(result.lowered.literal_buffers != 0);
                                if result.lowered.state_machine {
                                    counts.state_machine += 1;
                                } else {
                                    counts.structured += 1;
                                }
                                record["status"] = "emitted".into();
                                counts.emitted_with_lazy_imports += usize::from(
                                    result.lowered.method_format() == abcde::MethodFormat::ArkTs,
                                );
                                record["output_kind"] = result.output_kind().into();
                                record["source_format"] = result.format.name().into();
                                record["source_validation"] = result.format.validation().into();
                                record["state_machine"] = result.lowered.state_machine.into();
                                record["function_name"] =
                                    result.lowered.function.name.clone().into();
                                record["diagnostics"] = json!(result.lowered.diagnostics);
                                record["import_count"] = result.lowered.imports.len().into();
                                record["lexical_environments"] =
                                    result.lowered.lexical_environments.into();
                                record["property_definitions"] =
                                    result.lowered.property_definitions.into();
                                record["exception_origins"] =
                                    json!(result.lowered.exception_origins);
                                record["classes"] = json!(result.lowered.classes);
                                record["closures"] = json!(result.lowered.closures);
                                record["literal_buffers"] = result.lowered.literal_buffers.into();
                                if job.emit_all || samples.len() < 20 {
                                    let base = format!("method-{:x}", method.offset);
                                    let file = format!("{base}.{}", result.format.extension());
                                    fs::write(dir.join(&file), &result.source)?;
                                    output::write_json(
                                        &dir.join(format!("{base}.ir.json")),
                                        &sidecar(&result, method),
                                    )?;
                                    record["source_file"] = file.into();
                                    if samples.len() < 20 {
                                        samples.push(record.clone());
                                    }
                                }
                            }
                        }
                    }
                },
            }
            serde_json::to_writer(&mut records, &record)?;
            records.write_all(b"\n")?;
            if counts.methods_scanned.is_multiple_of(25_000) {
                eprintln!(
                    "{entry}: {}/{} methods, {} fragments emitted",
                    counts.methods_scanned, counts.methods_total, counts.emitted
                );
            }
        }
        records.flush()?;
        reports.push(json!({"entry":entry,"sha256":abc_sha,"size":abc_size,"version":abc.version,
            "status":"scanned","complete":counts.methods_scanned==counts.methods_total,"counts":counts,"failures_by_first_reason":failures,
            "opcodes":opcode_counts,"samples":samples,"method_records":format!("abc-{entry_index}/methods.jsonl")}));
    }
    let notes = if let ScanKind::Modules(format) = job.kind {
        vec![
            if format == ModuleFormat::ArkTs {
                "Ark output validates its ECMAScript projection with Oxc; import lazy syntax requires separate Ark compiler validation. It is not ordinary executable ESM and no eager conversion is applied."
            } else {
                "Every emitted module passed Oxc parsing and semantic early-error validation; this is not proof of equivalence to the original program."
            },
            "Counts cover all ABC records. Unsupported records retain diagnostics. Method coverage is reported separately.",
            "records_with_code counts scanned records with any method code. records_with_entry_code requires a unique func_main_0 with code, including entries that failed recovery.",
            "emitted counts validated module sources and module_files_written counts actual files. Use --emit-all to materialize every success. Ark scans keep verified CommonJS bodies as .cjs alongside .ts files.",
            "Ark output preserves verified shared and lazy bindings. Namespace imports require same-ABC ESM. Unverified named dependencies keep their original requests and produce warnings. Top-level await and ambiguous initialization or captures are rejected.",
            "CommonJS sources validate in the five-parameter loader scope. CFG and initializer metrics describe the wrapper body. Dynamic require calls are excluded from the static dependency counts.",
            "Async recovery covers proven FunctionKind 4 compiler wrappers and ordinary await/resume sequences, including supported branches and user catches. recovered_async_instances counts expanded function instances; recovered_async_awaits counts verified await sites. Other async/generator protocols and original TypeScript types remain unsupported.",
        ]
    } else {
        let is_arkts = matches!(job.kind, ScanKind::Methods(MethodFormat::ArkTs));
        vec![
            if is_arkts {
                "Oxc validates each ordinary-import projection. Lazy imports require an Ark compiler and the original loader for execution."
            } else {
                "Every emitted function passed Oxc parsing and semantic early-error validation; this is not proof of equivalence to the original program."
            },
            "Counts distinguish decode coverage from source lowering coverage. Unsupported methods have no generated stubs.",
            "Method fragments preserve resolved imports; module initialization requires the separate module command. Unresolved outer closures, unproven exception regions and original TypeScript types are not reconstructed.",
            "Root methods remain callable projections requiring the original invocation environment. Supported nested definefunc bodies retain normal/arrow kind or proven async kind with ordinary awaits and lexical captures; other kinds and ambiguous environments are rejected.",
        ]
    };
    let method_format_name = match job.kind {
        ScanKind::Methods(format) => Some(format.name()),
        ScanKind::Modules(_) => None,
    };
    let module_format_str = match job.kind {
        ScanKind::Modules(format) => Some(module_format_name(format)),
        ScanKind::Methods(_) => None,
    };
    let report = json!({"schema":2,"engine_version":env!("CARGO_PKG_VERSION"),"oxc_version":"0.137.0",
        "isa_schema_version":isa.version,"input":job.input,"input_sha256":input_sha,
        "elapsed_seconds":started.elapsed().as_secs_f64(),
        "method_limit_per_abc":if job.kind.is_modules() { None } else { limit_str.clone() },
        "record_limit_per_abc":if job.kind.is_modules() { limit_str } else { None },
        "output_kind":job.kind.output_kind(),
        "method_format":method_format_name,
        "module_format":module_format_str,"original_source_recovered":false,"complete":reports.iter().all(|e|e["complete"]==true),
        "notes":notes,"entries":reports});
    output::write_json(&out.join("summary.json"), &report)?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"report":out.join("summary.json"),"elapsed_seconds":started.elapsed().as_secs_f64(),"entries":report["entries"].as_array().unwrap().iter().map(|e|json!({"entry":e["entry"],"counts":e["counts"]})).collect::<Vec<_>>()})
        )?
    );
    Ok(())
}

#[derive(Default, Serialize)]
struct ModuleCounts {
    records_total: usize,
    records_scanned: usize,
    records_with_code: usize,
    records_with_entry_code: usize,
    emitted: usize,
    module_files_written: usize,
    emitted_commonjs: usize,
    emitted_with_initializer_control_flow: usize,
    emitted_with_initializer_exception_regions: usize,
    recovery_failed: usize,
    ast_validation_failed: usize,
    emitted_with_closures: usize,
    emitted_with_method_creations: usize,
    recovered_method_creations: usize,
    emitted_with_dependencies: usize,
    emitted_with_property_definitions: usize,
    emitted_with_classes: usize,
    emitted_with_class_self_captures: usize,
    recovered_class_self_bindings: usize,
    recovered_class_instances: usize,
    emitted_with_derived_classes: usize,
    recovered_derived_class_instances: usize,
    emitted_with_exception_regions: usize,
    recovered_catch_regions: usize,
    emitted_with_lazy_requests: usize,
    recovered_lazy_requests: usize,
    emitted_with_async: usize,
    recovered_async_instances: usize,
    recovered_async_awaits: usize,
    local_export_entries: usize,
}
type ModuleScan = (
    ModuleCounts,
    BTreeMap<String, usize>,
    Vec<serde_json::Value>,
);

fn scan_module_records(
    job: &ScanJob,
    format: ModuleFormat,
    isa: &abcde::isa::Isa,
    abc: &abcde::abc::Abc,
    dir: &Path,
) -> Result<ModuleScan> {
    let mut counts = ModuleCounts {
        records_total: abc.classes.len(),
        ..Default::default()
    };
    let mut failures = BTreeMap::new();
    let mut samples = Vec::new();
    let mut records = BufWriter::new(File::create(dir.join("modules.jsonl"))?);
    // A record can own methods even if its initializer is missing or ambiguous.
    // Count code independently of recovery so failed entries remain in coverage.
    let with_code: HashSet<_> = abc
        .methods
        .iter()
        .filter(|m| m.code.is_some())
        .map(|m| m.class_name.as_str())
        .collect();
    for (index, class) in abc
        .classes
        .iter()
        .take(job.limit.unwrap_or(usize::MAX))
        .enumerate()
    {
        let has_code = with_code.contains(class.name.as_str());
        let has_entry_code = abc
            .module_entry(&class.name)
            .is_ok_and(|entry| entry.code.is_some());
        counts.records_scanned += 1;
        counts.records_with_code += usize::from(has_code);
        counts.records_with_entry_code += usize::from(has_entry_code);
        let mut record = json!({
            "record":class.name, "has_code":has_code, "has_entry_code":has_entry_code
        });
        let result = (|| {
            let mut format = format;
            if format == ModuleFormat::ArkTs && abc.is_commonjs(&class.name)? {
                format = ModuleFormat::CommonJs;
            }
            abcde::module::decompile_with_format(abc, &class.name, isa, format)
        })();
        match result {
            Ok(result) => {
                counts.emitted += 1;
                let body = if let Some(origin) = &result.metadata.commonjs {
                    counts.emitted_commonjs += 1;
                    record["commonjs"] = json!(origin);
                    origin.body_method
                } else {
                    result.entry_method
                };
                counts.emitted_with_lazy_requests +=
                    usize::from(result.metadata.has_lazy_requests());
                counts.recovered_lazy_requests += result
                    .metadata
                    .request_phases
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .filter(|&&p| p == abcde::metadata::RequestPhase::Lazy)
                    .count();
                counts.emitted_with_initializer_control_flow +=
                    usize::from(result.lowered.graph.blocks.len() > 1);
                counts.emitted_with_initializer_exception_regions += usize::from(
                    result
                        .lowered
                        .exception_origins
                        .iter()
                        .any(|origin| origin.owner_method == body),
                );
                counts.emitted_with_exception_regions +=
                    usize::from(!result.lowered.exception_origins.is_empty());
                counts.recovered_catch_regions += result.lowered.exception_origins.len();
                counts.emitted_with_async += usize::from(!result.lowered.async_origins.is_empty());
                counts.recovered_async_instances += result.lowered.async_origins.len();
                counts.recovered_async_awaits += result
                    .lowered
                    .async_origins
                    .iter()
                    .map(|origin| origin.await_offsets.len())
                    .sum::<usize>();
                counts.emitted_with_classes += usize::from(!result.lowered.classes.is_empty());
                counts.recovered_class_instances += result.lowered.classes.len();
                let self_bindings = result
                    .lowered
                    .classes
                    .iter()
                    .map(|class| class.self_bindings.len())
                    .sum::<usize>();
                counts.emitted_with_class_self_captures += usize::from(self_bindings != 0);
                counts.recovered_class_self_bindings += self_bindings;
                let derived = result
                    .lowered
                    .classes
                    .iter()
                    .filter(|class| class.derived)
                    .count();
                counts.emitted_with_derived_classes += usize::from(derived != 0);
                counts.recovered_derived_class_instances += derived;
                counts.emitted_with_closures += usize::from(!result.lowered.closures.is_empty());
                let method_creations = result
                    .lowered
                    .closures
                    .iter()
                    .filter(|creation| creation.creation_opcode == "definemethod")
                    .count();
                counts.emitted_with_method_creations += usize::from(method_creations != 0);
                counts.recovered_method_creations += method_creations;
                counts.emitted_with_dependencies +=
                    usize::from(!result.metadata.module_requests.is_empty());
                counts.emitted_with_property_definitions +=
                    usize::from(result.lowered.property_definitions != 0);
                counts.local_export_entries += result.metadata.local_exports.len();
                record["status"] = "emitted".into();
                record["entry_method"] = result.entry_method.into();
                record["local_exports"] = result.metadata.local_exports.len().into();
                record["exception_origins"] = json!(result.lowered.exception_origins);
                record["async_origins"] = json!(result.lowered.async_origins);
                record["classes"] = json!(result.lowered.classes);
                record["closures"] = result.lowered.closures.len().into();
                record["module_accesses"] = result.lowered.module_origins.len().into();
                record["output_kind"] = result.format.output_kind().into();
                record["validation"] = result.format.validation().into();
                record["request_phases"] = json!(result.metadata.request_phases);
                if job.emit_all || samples.len() < 20 {
                    let base = format!("module-{index}");
                    let filename = format!("{base}.{}", result.format.extension());
                    fs::write(dir.join(&filename), &result.source)?;
                    output::write_json(
                        &dir.join(format!("{base}.ir.json")),
                        &module_sidecar(&result, abc),
                    )?;
                    counts.module_files_written += 1;
                    record["source_file"] = filename.into();
                    if samples.len() < 20 {
                        samples.push(record.clone());
                    }
                }
            }
            Err(error) => {
                let error = format!("{error:#}");
                let status = if error.starts_with("ast_validation_failed") {
                    counts.ast_validation_failed += 1;
                    "ast_validation_failed"
                } else {
                    counts.recovery_failed += 1;
                    "recovery_failed"
                };
                *failures.entry(failure_key(&error)).or_default() += 1;
                record["status"] = status.into();
                record["error"] = error.into();
            }
        }
        serde_json::to_writer(&mut records, &record)?;
        records.write_all(b"\n")?;
        if counts.records_scanned.is_multiple_of(5000) {
            eprintln!(
                "{}/{} records, {} modules emitted",
                counts.records_scanned, counts.records_total, counts.emitted
            );
        }
    }
    records.flush()?;
    Ok((counts, failures, samples))
}

#[cfg(test)]
mod report_tests {
    #[test]
    fn nested_failure_groups_do_not_embed_private_method_offsets() {
        let first = "closure_body at 0x12 -> 0x456: closure_body at 0x9 -> 0xabc: lexical_recovery at 0x2: unresolved_outer_lexical: depth reaches outer environment";
        let second = "closure_body at 0x77 -> 0x888: lexical_analysis at 0x1: unresolved_outer_lexical: different method";
        assert_eq!(
            super::failure_key(first),
            "closure_body: unresolved_outer_lexical"
        );
        assert_eq!(super::failure_key(first), super::failure_key(second));
        assert_eq!(
            super::failure_key(
                "class_body at 0x123 -> 0x456: class_body at 0x55 -> 0x777: unsupported_instruction: ldglobal at 0x13: not verified"
            ),
            "class_body: unsupported_instruction: ldglobal"
        );
    }

    #[test]
    fn failure_key_matches_shared_python_golden_vectors() {
        let raw = include_str!("../../../validation/probes/failure_key_cases.json");
        let cases: serde_json::Value = serde_json::from_str(raw).unwrap();
        let cases = cases.as_array().unwrap();
        assert!(cases.len() >= 50);
        for case in cases {
            let error = case["error"].as_str().unwrap();
            let expected = case["key"].as_str().unwrap();
            assert_eq!(super::failure_key(error), expected, "input {error:?}");
        }
    }

    #[test]
    fn sidecar_ir_is_written_even_when_simplified_view_fails() {
        let dir = std::env::temp_dir().join(format!(
            "abcde-sidecar-order-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let ir_path = dir.join("method.json");
        let result = crate::commands::view_with_sidecar(
            crate::args::View::Simplified,
            Some(&ir_path),
            Some(serde_json::json!({"schema": 1, "keep": true})),
            "function full() {}",
            || anyhow::bail!("simulated simplified emitter failure"),
        );
        let error = result.unwrap_err().to_string();
        assert!(error.contains("simplified source unavailable"), "{error}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&ir_path).unwrap())
                .unwrap(),
            serde_json::json!({"schema": 1, "keep": true})
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
