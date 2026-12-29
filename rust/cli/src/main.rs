mod input;
mod ir_report;
use abcde::{
    abc::{Abc, Method},
    isa::Isa,
    module::ModuleFormat,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    env,
    fs::{self, File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::Instant,
};

const USAGE: &str = "abcde — Ark ABC → CFG → source IR → Oxc AST → JavaScript

  abcde inspect <file.abc|file.hap> [--entry ets/modules.abc] [--filter text] [--limit 20]
  abcde disasm <input> --method 0xOFFSET [--entry name] [--out instructions.json]
  abcde decompile <input> --method 0xOFFSET [--entry name] [--out method.js] [--ir method.ir.json] [--format esm|arkts] [--view full|simplified]
  abcde method-ir <input> --method 0xOFFSET [--entry name] --out method.ir.json
  abcde module-ir <input> --record <exact-record-name> [--entry name] --out module.ir.json
  abcde module <input> --record <exact-record-name> [--entry name] [--out module.mjs] [--ir module.ir.json] [--format esm|arkts|commonjs] [--view full|simplified]
  abcde scan-modules <input> --out <new-report-directory> [--limit N] [--emit-all] [--format esm|arkts|commonjs]
  abcde scan <input> --out <new-report-directory> [--limit N] [--emit-all] [--format esm|arkts]
  abcde index-contexts <input> --out <new-report-directory>
  abcde context-ir <input> --context <explicit-context-id> [--entry name] --out <new-ir-file>

method-ir and module-ir export source IR, control flow, def-use and call origins without source generation.
--view defaults to full. --ir always records the original recovered IR before simplification.
context-ir produces IR with explicit external binding requirements, not standalone JavaScript.
index-contexts discovers relationships independently of whole-function generation.
scan processes every ABC entry and every method by default. It records failures explicitly.
Method output consists of reconstructed fragments. Module output preserves the verified record loader.
--emit-all writes each supported method/module. Scans normally retain 20 source/IR samples per ABC.
--format defaults to esm (.js methods, .mjs modules). arkts allows lazy imports in .ts fragments.
commonjs emits a verified module loader body (.cjs).
arkts requires the Ark compiler/runtime. scan-modules --format arkts keeps CommonJS records as .cjs alongside .ts files.
";

struct Args {
    command: String,
    input: PathBuf,
    options: BTreeMap<String, String>,
    emit_all: bool,
}
impl Args {
    fn parse() -> Result<Option<Self>> {
        let mut args = env::args().skip(1);
        let Some(command) = args.next() else {
            println!("{USAGE}");
            return Ok(None);
        };
        if command == "--help" || command == "-h" {
            println!("{USAGE}");
            return Ok(None);
        }
        ensure!(
            [
                "inspect",
                "disasm",
                "decompile",
                "method-ir",
                "module",
                "module-ir",
                "scan",
                "scan-modules",
                "index-contexts",
                "context-ir"
            ]
            .contains(&command.as_str()),
            "unknown command {command:?}\n{USAGE}"
        );
        let input = args.next().context("missing input path")?.into();
        let mut options = BTreeMap::new();
        let mut emit_all = false;
        while let Some(key) = args.next() {
            if key == "--emit-all" {
                ensure!(!emit_all, "duplicate --emit-all");
                emit_all = true;
                continue;
            }
            ensure!(
                [
                    "--entry",
                    "--filter",
                    "--limit",
                    "--method",
                    "--record",
                    "--out",
                    "--ir",
                    "--context",
                    "--view",
                    "--format"
                ]
                .contains(&key.as_str()),
                "unknown option {key:?}"
            );
            let value = args
                .next()
                .with_context(|| format!("missing value for {key}"))?;
            ensure!(!value.starts_with("--"), "missing value for {key}");
            ensure!(
                options.insert(key.clone(), value).is_none(),
                "duplicate option {key}"
            );
        }
        let allowed: &[&str] = match command.as_str() {
            "inspect" => &["--entry", "--filter", "--limit"],
            "disasm" => &["--entry", "--method", "--out"],
            "decompile" => &["--entry", "--method", "--out", "--ir", "--view", "--format"],
            "method-ir" => &["--entry", "--method", "--out"],
            "module-ir" => &["--entry", "--record", "--out"],
            "module" => &["--entry", "--record", "--out", "--ir", "--format", "--view"],
            "scan" => &["--out", "--limit", "--format"],
            "scan-modules" => &["--out", "--limit", "--format"],
            "index-contexts" => &["--out"],
            "context-ir" => &["--entry", "--context", "--out"],
            _ => unreachable!(),
        };
        for key in options.keys() {
            ensure!(
                allowed.contains(&key.as_str()),
                "{key} is not valid for {command}"
            );
        }
        ensure!(
            !emit_all || matches!(command.as_str(), "scan" | "scan-modules"),
            "--emit-all is only valid for scan or scan-modules"
        );
        if let Some(view) = options.get("--view") {
            ensure!(
                matches!(view.as_str(), "full" | "simplified"),
                "invalid --view: expected full or simplified"
            );
        }
        if let Some(format) = options.get("--format") {
            ensure!(
                !matches!(command.as_str(), "decompile" | "scan")
                    || matches!(format.as_str(), "esm" | "arkts"),
                "invalid method --format: expected esm or arkts"
            );
            ensure!(
                matches!(format.as_str(), "esm" | "arkts" | "commonjs"),
                "invalid --format: expected esm, arkts or commonjs"
            );
        }
        Ok(Some(Self {
            command,
            input,
            options,
            emit_all,
        }))
    }
    /// Write diagnostic sidecar IR (when requested) BEFORE computing the
    /// selected source view, so a failing simplified view never loses `--ir`.
    fn view_with_sidecar(
        &self,
        sidecar: Option<(&std::path::Path, serde_json::Value)>,
        full: &str,
        simplified: impl FnOnce() -> Result<String>,
    ) -> Result<String> {
        if let Some((path, value)) = sidecar {
            write_json(path, &value)?;
        }
        Ok(self.source_view(full, simplified)?.into_owned())
    }

    fn source_view<'a>(
        &self,
        full: &'a str,
        simplified: impl FnOnce() -> Result<String>,
    ) -> Result<std::borrow::Cow<'a, str>> {
        if self.get("--view") == Some("simplified") {
            Ok(std::borrow::Cow::Owned(
                simplified().context("simplified source unavailable")?,
            ))
        } else {
            Ok(std::borrow::Cow::Borrowed(full))
        }
    }
    fn method_format(&self) -> abcde::MethodFormat {
        if self.get("--format") == Some("arkts") {
            abcde::MethodFormat::ArkTs
        } else {
            abcde::MethodFormat::EcmaScript
        }
    }
    fn module_format(&self) -> ModuleFormat {
        match self.get("--format") {
            Some("arkts") => ModuleFormat::ArkTs,
            Some("commonjs") => ModuleFormat::CommonJs,
            _ => ModuleFormat::EcmaScript,
        }
    }
    fn scan_kind(&self) -> &'static str {
        if self.command != "scan-modules" {
            return match self.method_format() {
                abcde::MethodFormat::ArkTs => "arkts_method_fragments",
                abcde::MethodFormat::EcmaScript => "method_fragments",
            };
        }
        match self.module_format() {
            ModuleFormat::ArkTs => "recovered_arkts_modules",
            ModuleFormat::CommonJs => "recovered_commonjs_modules",
            ModuleFormat::EcmaScript => "recovered_es_modules",
        }
    }
    fn get(&self, key: &str) -> Option<&str> {
        self.options.get(key).map(String::as_str)
    }
    fn required(&self, key: &str) -> Result<&str> {
        self.get(key).with_context(|| format!("missing {key}"))
    }
    fn limit(&self, default: usize) -> Result<usize> {
        self.get("--limit")
            .map_or(Ok(default), |n| n.parse().context("invalid --limit"))
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let Some(args) = Args::parse()? else {
        return Ok(());
    };
    if !matches!(args.command.as_str(), "scan" | "scan-modules") {
        for key in ["--out", "--ir"] {
            if let Some(path) = args.get(key) {
                ensure!(
                    fs::symlink_metadata(path).is_err(),
                    "output already exists: {path}"
                );
            }
        }
        if let (Some(out), Some(ir)) = (args.get("--out"), args.get("--ir")) {
            let absolute = |p: &str| -> Result<PathBuf> {
                let p = Path::new(p);
                let parent = p
                    .parent()
                    .filter(|v| !v.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                Ok(parent
                    .canonicalize()?
                    .join(p.file_name().context("output must name a file")?))
            };
            ensure!(
                absolute(out)? != absolute(ir)?,
                "--out and --ir must use different files"
            );
        }
    }
    let isa = Isa::load()?;
    let entries = input::entries(&args.input)?;
    if matches!(args.command.as_str(), "scan" | "scan-modules") {
        return scan(&args, &isa, &entries);
    }
    if args.command == "index-contexts" {
        return index_contexts(&args, &isa, &entries);
    }
    let entry = if let Some(entry) = args.get("--entry") {
        ensure!(
            entries.iter().any(|e| e == entry),
            "entry not found; available: {entries:?}"
        );
        entry
    } else {
        ensure!(entries.len() == 1, "choose --entry from {entries:?}");
        &entries[0]
    };
    let bytes = input::read(&args.input, entry)?;
    let hash = input::digest(&bytes);
    let abc = Abc::parse(bytes)?;
    if args.command == "context-ir" {
        let id = args.required("--context")?;
        let out = args.required("--out")?;
        let index = abcde::context::ContextIndex::build(&abc, &isa)?;
        let template = index.lower_template(&abc, &isa, id)?;
        return ir_report::context(Path::new(out), entry, &hash, &template);
    }
    if args.command == "inspect" {
        let filtered: Vec<_> = abc
            .methods
            .iter()
            .filter(|m| {
                args.get("--filter")
                    .is_none_or(|s| m.name.contains(s) || m.class_name.contains(s))
            })
            .collect();
        let methods: Vec<_> = filtered
            .iter()
            .take(args.limit(20)?)
            .map(|m| metadata(m))
            .collect();
        return output(
            &serde_json::to_string_pretty(
                &json!({"entry":entry,"sha256":hash,"version":abc.version,"methods_total":abc.methods.len(),"methods_matching":filtered.len(),"methods":methods}),
            )?,
            None,
        );
    }
    if args.command == "module-ir" {
        let out = args.required("--out")?;
        let module = abcde::module::recover_module(&abc, args.required("--record")?, &isa)?;
        return ir_report::module(Path::new(out), entry, &hash, &module);
    }
    if args.command == "module" {
        let result = abcde::module::decompile_with_format(
            &abc,
            args.required("--record")?,
            &isa,
            args.module_format(),
        )?;
        for diagnostic in &result.lowered.diagnostics {
            eprintln!("note: {diagnostic}");
        }
        let sidecar = args
            .get("--ir")
            .map(|path| (Path::new(path), module_sidecar(&result, &abc)));
        let source =
            args.view_with_sidecar(sidecar, &result.source, || result.simplified_source())?;
        return output(&source, args.get("--out"));
    }
    let offset = args.required("--method")?;
    let offset = if let Some(hex) = offset.strip_prefix("0x") {
        u32::from_str_radix(hex, 16)?
    } else {
        offset.parse()?
    };
    let method = abc
        .methods
        .iter()
        .find(|m| m.offset == offset)
        .with_context(|| format!("method 0x{offset:x} not found"))?;
    if args.command == "method-ir" {
        let out = args.required("--out")?;
        let lowered = abcde::recover_method(&abc, method, &isa)?;
        return ir_report::method(Path::new(out), entry, &hash, method, &lowered);
    }
    if args.command == "disasm" {
        let instructions = method
            .code
            .as_ref()
            .context("method has no code")?
            .decode(&isa)?;
        return output(
            &serde_json::to_string_pretty(
                &json!({"method":metadata(method),"instructions":instructions}),
            )?,
            args.get("--out"),
        );
    }
    let result = abcde::recover_method(&abc, method, &isa)?.into_method(args.method_format())?;
    for diagnostic in &result.lowered.diagnostics {
        eprintln!("note: {diagnostic}");
    }
    let sidecar = args
        .get("--ir")
        .map(|path| (Path::new(path), sidecar(&result, method)));
    let source = args.view_with_sidecar(sidecar, &result.source, || result.simplified_source())?;
    output(&source, args.get("--out"))
}

fn metadata(method: &Method) -> serde_json::Value {
    json!({"offset":format!("0x{:x}",method.offset),"name":method.name,"class":method.class_name,
        "index_data":method.index_data,"function_kind":method.function_kind(),"debug_info_offset":method.debug_info_offset,
        "code_size":method.code.as_ref().map(|c|c.bytes.len()),"num_vregs":method.code.as_ref().map(|c|c.num_vregs),
        "num_args":method.code.as_ref().map(|c|c.num_args),"exception_regions":method.code.as_ref().map(|c|c.tries.len())})
}

fn sidecar(result: &abcde::Decompiled, method: &Method) -> serde_json::Value {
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

fn output(text: &str, path: Option<&str>) -> Result<()> {
    if let Some(path) = path {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| format!("create {path}"))?;
        file.write_all(text.as_bytes())?;
    } else {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{text}")?;
    }
    Ok(())
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut writer = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(path)?);
    serde_json::to_writer_pretty(&mut writer, value)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

fn write_jsonl<T: Serialize>(path: &Path, values: &[T]) -> Result<()> {
    let mut writer = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(path)?);
    for value in values {
        serde_json::to_writer(&mut writer, value)?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    Ok(())
}

fn index_contexts(args: &Args, isa: &Isa, entries: &[String]) -> Result<()> {
    let out = Path::new(args.required("--out")?);
    ensure!(
        fs::symlink_metadata(out).is_err(),
        "report directory already exists: {}",
        out.display()
    );
    fs::create_dir_all(out)?;
    let started = Instant::now();
    let input_sha = input::file_digest(&args.input)?;
    let mut reports = Vec::new();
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
        let index = match abcde::context::ContextIndex::build(&abc, isa) {
            Ok(index) => index,
            Err(error) => {
                reports.push(json!({"entry":entry,"sha256":sha,"size":size,"complete":false,"status":"index_failed","error":format!("{error:#}")}));
                continue;
            }
        };
        let directory = format!("abc-{entry_number}");
        let dir = out.join(&directory);
        fs::create_dir(&dir)?;
        write_jsonl(&dir.join("methods.jsonl"), &index.methods)?;
        write_jsonl(&dir.join("records.jsonl"), &index.records)?;
        write_jsonl(&dir.join("creations.jsonl"), &index.creations)?;
        write_jsonl(&dir.join("sendable-classes.jsonl"), &index.sendable_classes)?;
        write_jsonl(&dir.join("contexts.jsonl"), &index.contexts)?;
        write_jsonl(&dir.join("diagnostics.jsonl"), &index.diagnostics)?;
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
    write_json(&out.join("summary.json"), &report)?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"report":out.join("summary.json"),"entries":report["entries"],"complete":report["complete"]})
        )?
    );
    Ok(())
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

fn scan(args: &Args, isa: &Isa, entries: &[String]) -> Result<()> {
    let out = Path::new(args.required("--out")?);
    ensure!(
        !out.exists(),
        "report directory already exists: {}; choose a new directory",
        out.display()
    );
    fs::create_dir_all(out)?;
    let started = Instant::now();
    let input_sha = input::file_digest(&args.input)?;
    let limit = args.limit(usize::MAX)?;
    let mut reports = Vec::new();
    for (entry_index, entry) in entries.iter().enumerate() {
        eprintln!("reading ABC {}/{}: {entry}", entry_index + 1, entries.len());
        let bytes = match input::read(&args.input, entry) {
            Ok(bytes) => bytes,
            Err(error) => {
                reports.push(json!({"entry":entry,"complete":false,"status":"read_failed","error":format!("{error:#}")}));
                continue;
            }
        };
        let abc_size = bytes.len();
        let abc_sha = input::digest(&bytes);
        let abc = match Abc::parse(bytes) {
            Ok(abc) => abc,
            Err(error) => {
                reports.push(json!({"entry":entry,"sha256":abc_sha,"size":abc_size,"complete":false,"status":"parse_failed","error":format!("{error:#}")}));
                continue;
            }
        };
        let dir = out.join(format!("abc-{entry_index}"));
        fs::create_dir(&dir)?;
        if args.command == "scan-modules" {
            let (counts, failures, samples) = scan_module_records(args, isa, &abc, &dir)?;
            reports.push(json!({"entry":entry,"sha256":abc_sha,"size":abc_size,"version":abc.version,
                "status":"scanned","complete":counts.records_scanned==counts.records_total,"counts":counts,
                "failures_by_first_reason":failures,"samples":samples,"module_records":format!("abc-{entry_index}/modules.jsonl")}));
            continue;
        }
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
                Some(code) => match code.decode(isa) {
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
                        match abcde::lower::lower_with_isa(&abc, method, &instructions, isa)
                            .and_then(|lowered| lowered.into_method(args.method_format()))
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
                                if args.emit_all || samples.len() < 20 {
                                    let base = format!("method-{:x}", method.offset);
                                    let file = format!("{base}.{}", result.format.extension());
                                    fs::write(dir.join(&file), &result.source)?;
                                    write_json(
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
    let notes = if args.command == "scan-modules" {
        vec![
            if args.module_format() == abcde::module::ModuleFormat::ArkTs {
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
        vec![
            if args.method_format() == abcde::MethodFormat::ArkTs {
                "Oxc validates each ordinary-import projection. Lazy imports require an Ark compiler and the original loader for execution."
            } else {
                "Every emitted function passed Oxc parsing and semantic early-error validation; this is not proof of equivalence to the original program."
            },
            "Counts distinguish decode coverage from source lowering coverage. Unsupported methods have no generated stubs.",
            "Method fragments preserve resolved imports; module initialization requires the separate module command. Unresolved outer closures, unproven exception regions and original TypeScript types are not reconstructed.",
            "Root methods remain callable projections requiring the original invocation environment. Supported nested definefunc bodies retain normal/arrow kind or proven async kind with ordinary awaits and lexical captures; other kinds and ambiguous environments are rejected.",
        ]
    };
    let report = json!({"schema":2,"engine_version":env!("CARGO_PKG_VERSION"),"oxc_version":"0.137.0",
        "isa_schema_version":isa.version,"input":args.input,"input_sha256":input_sha,
        "elapsed_seconds":started.elapsed().as_secs_f64(),"method_limit_per_abc":if args.command=="scan" {args.get("--limit")} else {None},
        "record_limit_per_abc":if args.command=="scan-modules" {args.get("--limit")} else {None},
        "output_kind":args.scan_kind(),
        "method_format":if args.command == "scan" {Some(args.method_format().name())} else {None},
        "module_format":if args.command == "scan-modules" {Some(args.get("--format").unwrap_or("esm"))} else {None},"original_source_recovered":false,"complete":reports.iter().all(|e|e["complete"]==true),
        "notes":notes,"entries":reports});
    write_json(&out.join("summary.json"), &report)?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"report":out.join("summary.json"),"elapsed_seconds":started.elapsed().as_secs_f64(),"entries":report["entries"].as_array().unwrap().iter().map(|e|json!({"entry":e["entry"],"counts":e["counts"]})).collect::<Vec<_>>()})
        )?
    );
    Ok(())
}

fn module_sidecar(result: &abcde::module::DecompiledModule, abc: &Abc) -> serde_json::Value {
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
fn scan_module_records(args: &Args, isa: &Isa, abc: &Abc, dir: &Path) -> Result<ModuleScan> {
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
    for (index, class) in abc.classes.iter().take(args.limit(usize::MAX)?).enumerate() {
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
            let mut format = args.module_format();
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
                if args.emit_all || samples.len() < 20 {
                    let base = format!("module-{index}");
                    let filename = format!("{base}.{}", result.format.extension());
                    fs::write(dir.join(&filename), &result.source)?;
                    write_json(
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
        let raw = include_str!("../../validation/probes/failure_key_cases.json");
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
        let mut options = std::collections::BTreeMap::new();
        options.insert("--view".to_string(), "simplified".to_string());
        let args = super::Args {
            command: "decompile".into(),
            input: dir.join("input.abc"),
            options,
            emit_all: false,
        };
        let result = args.view_with_sidecar(
            Some((&ir_path, serde_json::json!({"schema": 1, "keep": true}))),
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
