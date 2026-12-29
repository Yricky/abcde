#[allow(dead_code)]
mod common;

use abcde::abc::Abc;
use common::fixture;
use serde_json::Value;
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "abcde-cli-{}-{timestamp}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn abc(&self, name: &str, code: &[u8]) -> (PathBuf, String, Vec<u8>) {
        let bytes = fixture(code, 0, 3, &[], false);
        let abc = Abc::parse(bytes.clone()).unwrap();
        let offset = format!("0x{:x}", abc.methods[0].offset);
        let path = self.path(name);
        fs::write(&path, &bytes).unwrap();
        (path, offset, bytes)
    }
    fn archive(&self, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = self.path(name);
        let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
        for (entry, bytes) in entries {
            writer
                .start_file(*entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
        path
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}
fn invoke(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_abcde"))
        .args(args)
        .output()
        .unwrap()
}
fn success(args: &[&str]) -> Output {
    let output = invoke(args);
    assert!(
        output.status.success(),
        "CLI failed for {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}
fn json(args: &[&str]) -> Value {
    serde_json::from_slice(&success(args).stdout).unwrap()
}
fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
fn failure(args: &[&str], message: &str) {
    let output = invoke(args);
    assert!(
        !output.status.success(),
        "CLI unexpectedly succeeded for {args:?}"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(message),
        "CLI error for {args:?} did not contain {message:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn inspect_handles_standalone_abc_and_hap_entries() {
    let temp = Workspace::new();
    let (abc, _, bytes) = temp.abc("sample.abc", &[101]);
    let standalone = json(&["inspect", path(&abc)]);
    assert_eq!(standalone["version"], serde_json::json!([13, 0, 1, 0]));
    assert_eq!(standalone["methods_total"], 1);
    assert_eq!(standalone["methods"][0]["name"], "fixture");
    assert_eq!(standalone["sha256"], abcde_cli::input::digest(&bytes));
    let hap = temp.archive(
        "sample.hap",
        &[
            ("ets/modules.abc", &bytes),
            ("resources/raw.txt", b"resource"),
        ],
    );
    let packaged = json(&["inspect", path(&hap), "--entry", "ets/modules.abc"]);
    assert_eq!(packaged["entry"], "ets/modules.abc");
    assert_eq!(packaged["sha256"], standalone["sha256"]);
    assert_eq!(
        json(&["inspect", path(&abc), "--filter", "missing"])["methods_matching"],
        0
    );
    assert_eq!(
        json(&["inspect", path(&abc), "--limit", "0"])["methods"],
        serde_json::json!([])
    );
    failure(
        &["inspect", path(&hap), "--entry", "missing.abc"],
        "entry not found",
    );
    assert_eq!(fs::read(&abc).unwrap(), bytes);
}

#[test]
fn disasm_and_decompile_write_real_source_and_ir() {
    let temp = Workspace::new();
    let (abc, offset, bytes) = temp.abc("sample.abc", &[98, 42, 0, 0, 0, 100]);
    let disassembly = json(&["disasm", path(&abc), "--method", &offset]);
    assert_eq!(disassembly["instructions"][0]["name"], "ldai");
    assert_eq!(disassembly["instructions"][0]["operands"][0]["value"], 42);
    assert_eq!(disassembly["instructions"][1]["offset"], 5);
    let asm_out = temp.path("instructions.json");
    success(&[
        "disasm",
        path(&abc),
        "--method",
        &offset,
        "--out",
        path(&asm_out),
    ]);
    assert_eq!(read_json(&asm_out), disassembly);
    let js = temp.path("method.js");
    let ir = temp.path("method.ir.json");
    success(&[
        "decompile",
        path(&abc),
        "--method",
        &offset,
        "--out",
        path(&js),
        "--ir",
        path(&ir),
    ]);
    let source = fs::read_to_string(&js).unwrap();
    assert!(source.contains("function fn_fixture_"));
    assert!(source.contains("return 42"));
    let sidecar = read_json(&ir);
    assert_eq!(sidecar["output_kind"], "strict_callable_method_body");
    assert_eq!(sidecar["original_source_recovered"], false);
    assert_eq!(sidecar["state_machine"], false);
    assert_eq!(sidecar["exception_origins"], serde_json::json!([]));
    assert!(!sidecar["cfg"]["blocks"].as_array().unwrap().is_empty());
    assert!(!sidecar["function"]["body"].as_array().unwrap().is_empty());
    let stdout = success(&["decompile", path(&abc), "--method", &offset]);
    assert_eq!(
        String::from_utf8(stdout.stdout).unwrap().trim(),
        source.trim()
    );
    assert_eq!(fs::read(&abc).unwrap(), bytes);
}

#[test]
fn scan_reports_supported_and_unsupported_entries_with_jsonl_records() {
    let temp = Workspace::new();
    let supported = fixture(&[101], 0, 3, &[], false);
    let unsupported = fixture(&[0, 103, 0, 100], 0, 3, &[], false);
    let hap = temp.archive(
        "multi.hap",
        &[("a.abc", &supported), ("b.abc", &unsupported)],
    );
    failure(&["inspect", path(&hap)], "choose --entry");
    let out = temp.path("report");
    let stdout = json(&["scan", path(&hap), "--out", path(&out), "--emit-all"]);
    assert_eq!(stdout["entries"].as_array().unwrap().len(), 2);
    let summary = read_json(&out.join("summary.json"));
    assert_eq!(summary["original_source_recovered"], false);
    let entries = summary["entries"].as_array().unwrap();
    for (index, entry) in entries.iter().enumerate() {
        assert_eq!(entry["complete"], true);
        assert_eq!(entry["counts"]["methods_total"], 1);
        assert_eq!(entry["counts"]["methods_scanned"], 1);
        assert_eq!(entry["counts"]["decoded"], 1);
        assert_eq!(entry["counts"]["decode_failed"], 0);
        assert_eq!(entry["counts"]["emitted_with_exception_regions"], 0);
        assert_eq!(entry["counts"]["recovered_catch_regions"], 0);
        assert_eq!(entry["counts"]["emitted_with_derived_classes"], 0);
        assert_eq!(entry["counts"]["recovered_derived_class_instances"], 0);
        assert_eq!(entry["counts"]["emitted_with_class_self_captures"], 0);
        assert_eq!(entry["counts"]["recovered_class_self_bindings"], 0);
        assert_eq!(entry["counts"]["emitted_with_method_creations"], 0);
        assert_eq!(entry["counts"]["recovered_method_creations"], 0);
        let records =
            fs::read_to_string(out.join(entry["method_records"].as_str().unwrap())).unwrap();
        let lines: Vec<Value> = records
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 1);
        if index == 0 {
            assert_eq!(entry["counts"]["emitted"], 1);
            assert_eq!(entry["counts"]["lowering_failed"], 0);
            assert_eq!(lines[0]["status"], "emitted");
            let source_file = lines[0]["source_file"].as_str().unwrap();
            assert!(out.join("abc-0").join(source_file).exists());
        } else {
            assert_eq!(entry["counts"]["emitted"], 0);
            assert_eq!(entry["counts"]["lowering_failed"], 1);
            assert_eq!(
                entry["failures_by_first_reason"]["unsupported_instruction: getiterator"],
                1
            );
            assert_eq!(lines[0]["status"], "lowering_failed");
            assert!(lines[0]["error"].as_str().unwrap().contains("getiterator"));
            assert!(lines[0].get("source_file").is_none());
        }
    }
    let limited = temp.path("limited");
    success(&["scan", path(&hap), "--out", path(&limited), "--limit", "0"]);
    let limited = read_json(&limited.join("summary.json"));
    assert_eq!(limited["entries"][0]["complete"], false);
    assert_eq!(limited["entries"][0]["counts"]["methods_scanned"], 0);
}

#[test]
fn cli_rejects_unsupported_methods_and_invalid_arguments_explicitly() {
    let temp = Workspace::new();
    let (abc, offset, _) = temp.abc("unsupported.abc", &[0, 103, 0, 100]);
    failure(
        &["decompile", path(&abc), "--method", &offset],
        "unsupported_instruction: getiterator",
    );
    failure(&["disasm", path(&abc)], "--method <OFFSET>");
    failure(
        &["inspect", path(&abc), "--ir", "ignored.json"],
        "unexpected argument '--ir'",
    );
    failure(
        &["inspect", path(&abc), "--limit", "1", "--limit", "2"],
        "cannot be used multiple times",
    );
    failure(&["inspect", path(&abc), "--limit"], "a value is required");
    failure(
        &["inspect", path(&abc), "--limit", "invalid"],
        "invalid --limit",
    );
    failure(
        &["inspect", path(&abc), "--unknown", "x"],
        "unexpected argument '--unknown'",
    );
    failure(
        &["inspect", path(&abc), "--emit-all"],
        "unexpected argument '--emit-all'",
    );
    failure(
        &["decompile", path(&abc), "--method", "0x0"],
        "method 0x0 not found",
    );
    failure(
        &["unknown", path(&abc)],
        "unrecognized subcommand 'unknown'",
    );
    success(&["--help"]);
}

#[test]
fn existing_files_input_and_report_directories_are_preserved() {
    let temp = Workspace::new();
    let (abc, offset, bytes) = temp.abc("input.abc", &[101]);
    for flag in ["--out", "--ir"] {
        let output = invoke(&[
            "decompile",
            path(&abc),
            "--method",
            &offset,
            flag,
            path(&abc),
        ]);
        assert!(!output.status.success(), "{flag} must not overwrite input");
        assert_eq!(fs::read(&abc).unwrap(), bytes);
    }
    let existing = temp.path("existing.js");
    fs::write(&existing, b"keep existing output").unwrap();
    for command in ["decompile", "disasm"] {
        let output = invoke(&[
            command,
            path(&abc),
            "--method",
            &offset,
            "--out",
            path(&existing),
        ]);
        assert!(
            !output.status.success(),
            "must not overwrite existing output"
        );
        assert_eq!(fs::read(&existing).unwrap(), b"keep existing output");
    }
    let report = temp.path("existing-report");
    fs::create_dir(&report).unwrap();
    let marker = report.join("marker");
    fs::write(&marker, b"keep existing report").unwrap();
    failure(
        &["scan", path(&abc), "--out", path(&report)],
        "already exists",
    );
    assert_eq!(fs::read(&marker).unwrap(), b"keep existing report");
    assert_eq!(fs::read(&abc).unwrap(), bytes);
    let same = temp.path("same-output");
    failure(
        &[
            "decompile",
            path(&abc),
            "--method",
            &offset,
            "--out",
            path(&same),
            "--ir",
            path(&same),
        ],
        "different files",
    );
    assert!(!same.exists());
}

#[test]
fn malformed_abc_entry_does_not_hide_later_valid_entries() {
    let temp = Workspace::new();
    let valid = fixture(&[101], 0, 3, &[], false);
    let hap = temp.archive(
        "partial.hap",
        &[("a.abc", b"invalid ABC"), ("b.abc", &valid)],
    );
    let out = temp.path("report");
    success(&["scan", path(&hap), "--out", path(&out)]);
    let summary = read_json(&out.join("summary.json"));
    assert_eq!(summary["complete"], false);
    assert_eq!(summary["entries"][0]["status"], "parse_failed");
    assert_eq!(summary["entries"][0]["complete"], false);
    assert_eq!(summary["entries"][1]["counts"]["emitted"], 1);
}

#[test]
fn scan_reports_recovered_catch_regions_and_owner_offsets() {
    let temp = Workspace::new();
    // try { throw arg3 } catch (e) { return e }; handler code_size is metadata.
    let bytes = common::fixture_with_tries(
        &[0x60, 4, 0xfe, 0, 0x61, 0, 0x60, 0, 0x64],
        1,
        4,
        &[],
        &[(0, 4, 0, 4, 5)],
    );
    let abc = Abc::parse(bytes.clone()).unwrap();
    let owner = abc.methods[0].offset;
    let input = temp.path("catch.abc");
    fs::write(&input, bytes).unwrap();
    let out = temp.path("catch-report");
    success(&["scan", path(&input), "--out", path(&out), "--emit-all"]);
    let summary = read_json(&out.join("summary.json"));
    let entry = &summary["entries"][0];
    assert_eq!(entry["counts"]["emitted"], 1);
    assert_eq!(entry["counts"]["emitted_with_exception_regions"], 1);
    assert_eq!(entry["counts"]["recovered_catch_regions"], 1);
    assert_eq!(entry["counts"]["ast_validation_failed"], 0);
    let lines = fs::read_to_string(out.join("abc-0/methods.jsonl")).unwrap();
    let record: Value = serde_json::from_str(lines.trim()).unwrap();
    let origin = &record["exception_origins"][0];
    assert_eq!(origin["owner_method"], owner);
    assert_eq!(origin["start"], 0);
    assert_eq!(origin["end"], 4);
    assert_eq!(origin["handler"], 4);
    assert_eq!(origin["throw_offsets"], serde_json::json!([2]));
    assert_eq!(record["state_machine"], false);
    let sidecar = read_json(&out.join(format!("abc-0/method-{owner:x}.ir.json")));
    assert_eq!(sidecar["exception_origins"], record["exception_origins"]);
    let source = fs::read_to_string(
        out.join("abc-0")
            .join(record["source_file"].as_str().unwrap()),
    )
    .unwrap();
    assert!(source.contains("try {") && source.contains("catch ("));
}

#[test]
fn context_index_scans_all_entries_without_claiming_source_coverage() {
    let temp = Workspace::new();
    let bytes = fixture(&[101], 0, 3, &[], false);
    let hap = temp.archive("contexts.hap", &[("a.abc", &bytes), ("b.abc", &bytes)]);
    let out = temp.path("contexts");
    let stdout = json(&["index-contexts", path(&hap), "--out", path(&out)]);
    let summary = read_json(&out.join("summary.json"));
    assert_eq!(stdout["entries"], summary["entries"]);
    assert_eq!(summary["output_kind"], "whole_abc_context_index");
    assert_eq!(summary["original_source_recovered"], false);
    assert_eq!(
        summary["input_sha256"],
        abcde_cli::input::file_digest(&hap).unwrap()
    );
    assert_eq!(summary["entries"].as_array().unwrap().len(), 2);
    for entry in summary["entries"].as_array().unwrap() {
        assert_eq!(entry["sha256"], abcde_cli::input::digest(&bytes));
        assert_eq!(entry["counts"]["methods"], 1);
        assert_eq!(entry["counts"]["records"], 1);
        assert!(entry["counts"].get("emitted").is_none());
        for (records, count) in [
            ("method_records", "methods"),
            ("record_records", "records"),
            ("creation_records", "creation_relationships"),
            ("context_records", "context_instances"),
            ("diagnostic_records", "diagnostics"),
        ] {
            let lines = fs::read_to_string(out.join(entry[records].as_str().unwrap())).unwrap();
            let rows: Vec<Value> = lines
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(rows.len() as u64, entry["counts"][count].as_u64().unwrap());
        }
    }
    let before = fs::read(out.join("summary.json")).unwrap();
    failure(
        &["index-contexts", path(&hap), "--out", path(&out)],
        "already exists",
    );
    assert_eq!(fs::read(out.join("summary.json")).unwrap(), before);
    failure(
        &["index-contexts", path(&hap), "--limit", "1"],
        "unexpected argument",
    );
    failure(
        &["index-contexts", path(&hap), "--emit-all"],
        "unexpected argument",
    );
    failure(
        &[
            "context-ir",
            path(&hap),
            "--context",
            "missing",
            "--out",
            path(&temp.path("missing.json")),
        ],
        "choose --entry",
    );
    failure(
        &[
            "context-ir",
            path(&hap),
            "--entry",
            "a.abc",
            "--out",
            path(&temp.path("missing.json")),
        ],
        "--context",
    );
    assert!(!temp.path("missing.json").exists());
}

#[test]
fn context_index_keeps_other_entries_when_one_abc_is_invalid() {
    let temp = Workspace::new();
    let bytes = fixture(&[101], 0, 3, &[], false);
    let hap = temp.archive("partial.hap", &[("a.abc", b"invalid!"), ("b.abc", &bytes)]);
    let out = temp.path("partial");
    success(&["index-contexts", path(&hap), "--out", path(&out)]);
    let summary = read_json(&out.join("summary.json"));
    assert_eq!(summary["complete"], false);
    assert_eq!(summary["entries"][0]["status"], "parse_failed");
    assert_eq!(summary["entries"][1]["status"], "indexed");
    assert_eq!(summary["entries"][1]["counts"]["methods"], 1);
}

#[test]
fn module_ir_is_independent_of_source_format_and_preserves_existing_output() {
    let temp = Workspace::new();
    let abc = temp.path("lazy.abc");
    fs::write(&abc, include_bytes!("fixtures/lazy-import.abc")).unwrap();
    let out = temp.path("module.ir.json");
    let args = [
        "module-ir",
        path(&abc),
        "--record",
        "&lazy_probe&1",
        "--out",
        path(&out),
    ];
    success(&args);
    let result = read_json(&out);
    assert_eq!(result["output_kind"], "recovered_module_ir");
    assert_eq!(result["schema"], 2);
    assert!(
        result["analysis"]["statements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["kind"].is_string())
    );
    assert!(
        result["analysis"]["expressions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["kind"].is_string() && e["role"].is_string())
    );
    assert!(result["dataflow_diagnostic"].is_null());
    assert!(result["call_origins_diagnostic"].is_null());
    assert_eq!(
        result["call_origins"].as_array().unwrap().len(),
        result["analysis"]["calls"].as_array().unwrap().len()
    );
    assert!(result["analysis"]["properties"].is_array());
    assert!(
        result["import_origins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["opcode"].as_str().unwrap().contains("lazy"))
    );
    assert_eq!(
        result["dataflow"]["liveness"].as_array().unwrap().len(),
        result["analysis"]["statements"].as_array().unwrap().len()
    );
    assert!(
        result["dataflow"]["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| !d["uses"].as_array().unwrap().is_empty())
    );
    assert!(result.get("source").is_none());
    assert!(result["body"].is_array());
    assert!(
        result["imports"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["phase"] == "Lazy")
    );
    assert!(
        result["analysis"]["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "__abc_import_0" && r["binding"].is_number())
    );
    failure(&args, "output already exists");
    assert_eq!(result, read_json(&out));
}

#[test]
fn context_index_exports_the_same_shared_layout_as_ark_source() {
    let temp = Workspace::new();
    let abc = temp.path("shared.abc");
    fs::write(
        &abc,
        include_bytes!("../../core/tests/fixtures/sendable/o2.abc"),
    )
    .unwrap();
    let out = temp.path("shared-index");
    let report = json(&["index-contexts", path(&abc), "--out", path(&out)]);
    let entry = &report["entries"][0];
    assert_eq!(entry["counts"]["sendable_classes"], 1);
    let rows =
        fs::read_to_string(out.join(entry["sendable_class_records"].as_str().unwrap())).unwrap();
    let class: serde_json::Value = serde_json::from_str(rows.trim()).unwrap();
    assert_eq!(class["name"], "Message");
    assert_eq!(class["members"][0]["key"], "read");
    assert_eq!(class["fields"][0]["type_mask"], 1);
}

#[test]
fn method_ir_reports_lazy_origins_when_a_standalone_js_fragment_is_unavailable() {
    let temp = Workspace::new();
    let bytes = include_bytes!("fixtures/lazy-import.abc");
    let parsed = Abc::parse(bytes.to_vec()).unwrap();
    let method = parsed
        .methods
        .iter()
        .find(|m| m.name.ends_with("#change"))
        .unwrap();
    let offset = format!("0x{:x}", method.offset);
    let hap = temp.archive("lazy.hap", &[("ets/modules.abc", bytes), ("b.abc", bytes)]);
    let out = temp.path("method.json");
    let args = [
        "method-ir",
        path(&hap),
        "--entry",
        "ets/modules.abc",
        "--method",
        &offset,
        "--out",
        path(&out),
    ];
    failure(
        &[
            "decompile",
            path(&hap),
            "--entry",
            "ets/modules.abc",
            "--method",
            &offset,
        ],
        "unsupported_lazy_module_requests",
    );
    success(&args);
    let result = read_json(&out);
    assert_eq!(result["schema"], 2);
    assert_eq!(result["entry"], "ets/modules.abc");
    assert_eq!(result["method"]["offset"], offset);
    assert_eq!(result["output_kind"], "recovered_method_ir");
    assert_eq!(result["abc_sha256"], abcde_cli::input::digest(bytes));
    assert!(result.get("source").is_none());
    assert!(result["dataflow_diagnostic"].is_null() && result["call_origins_diagnostic"].is_null());
    let invocation = &result["analysis"]["calls"][0]["invocation"];
    assert_eq!(invocation["method"], method.offset);
    assert_eq!(invocation["pc"], 11);
    assert_eq!(invocation["opcode"], "callarg0");
    let call = &result["call_origins"][0];
    let origin = &call["callee"]["origins"][0];
    assert_eq!(origin["root"], "Import");
    let binding = &result["analysis"]["bindings"][origin["binding"].as_u64().unwrap() as usize];
    let import = &result["imports"][binding["import_index"].as_u64().unwrap() as usize];
    assert_eq!(import["phase"], "Lazy");
    let site = &result["analysis"]["expressions"][call["expression"].as_u64().unwrap() as usize];
    let stmt = &result["analysis"]["statements"][site["statement"].as_u64().unwrap() as usize];
    assert_eq!(stmt["owner_method"], method.offset);
    assert!(
        stmt["offsets"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!(11))
    );
    failure(&args, "output already exists");
    assert_eq!(result, read_json(&out));
    failure(&args[..6], "--out");
    failure(
        &["method-ir", path(&hap), "--view", "simplified"],
        "unexpected argument",
    );
}

#[test]
fn source_view_is_opt_in_and_keeps_pre_simplification_ir_for_methods_and_modules() {
    let temp = Workspace::new();
    let abc = temp.path("array.abc");
    let bytes = include_bytes!("../../core/tests/fixtures/array-flow/o2.abc");
    fs::write(&abc, bytes).unwrap();
    let parsed = Abc::parse(bytes.to_vec()).unwrap();
    let method = parsed
        .methods
        .iter()
        .find(|m| m.name.ends_with("#create"))
        .unwrap();
    let offset = method.offset.to_string();
    for (cmd, key, selector) in [
        ("module", "--record", "&arrayflow&1"),
        ("decompile", "--method", offset.as_str()),
    ] {
        let output = temp.path(&format!("{cmd}.js"));
        let sidecar = temp.path(&format!("{cmd}.json"));
        let simplified = temp.path(&format!("{cmd}-simple.json"));
        let original = success(&[cmd, path(&abc), key, selector]);
        let full = success(&[
            cmd,
            path(&abc),
            key,
            selector,
            "--view",
            "full",
            "--ir",
            path(&sidecar),
        ]);
        assert_eq!(original.stdout, full.stdout);
        success(&[
            cmd,
            path(&abc),
            key,
            selector,
            "--view",
            "simplified",
            "--ir",
            path(&simplified),
            "--out",
            path(&output),
        ]);
        let readable = fs::read_to_string(&output).unwrap();
        assert!(
            String::from_utf8(full.stdout)
                .unwrap()
                .contains("defineProperty")
        );
        assert!(
            readable.contains("arg2 ? arg0.left() : arg0.right()"),
            "{readable}"
        );
        assert!(!readable.contains("defineProperty"));
        assert_eq!(read_json(&sidecar), read_json(&simplified));
    }
    failure(&["module", path(&abc), "--view", "short"], "invalid --view");
    failure(
        &["module-ir", path(&abc), "--view", "full"],
        "unexpected argument",
    );
    failure(
        &[
            "decompile",
            path(&abc),
            "--view",
            "full",
            "--view",
            "simplified",
        ],
        "cannot be used multiple times",
    );
}

#[test]
fn ark_method_fragments_preserve_lazy_bindings_without_relaxing_default_js() {
    let temp = Workspace::new();
    let bytes = include_bytes!("fixtures/lazy-import.abc");
    let abc = Abc::parse(bytes.to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#change"))
        .unwrap();
    let offset = format!("0x{:x}", method.offset);
    let input = temp.path("lazy.abc");
    fs::write(&input, bytes).unwrap();
    let mut full = None;
    for mode in ["full", "simplified"] {
        let ir = temp.path(&format!("{mode}.json"));
        let result = success(&[
            "decompile",
            path(&input),
            "--method",
            &offset,
            "--format",
            "arkts",
            "--view",
            mode,
            "--ir",
            path(&ir),
        ]);
        let text = String::from_utf8(result.stdout).unwrap();
        assert_eq!(text.matches("import lazy ").count(), 2);
        let metadata = read_json(&ir);
        assert_eq!(metadata["output_kind"], "arkts_method_fragment");
        assert_eq!(metadata["source_format"], "arkts");
        assert_eq!(
            metadata["source_validation"],
            "oxc_projection_ark_imports_unchecked"
        );
        assert!(
            metadata["imports"]
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["phase"] == "Lazy")
        );
        if mode == "full" {
            assert!(text.contains("update as __abc_import_"));
            full = Some(metadata);
        } else {
            assert!(
                text.contains("update();")
                    && text.contains("return value;")
                    && !text.contains("__abc_import_"),
                "{text}"
            );
            assert_eq!(Some(metadata), full);
        }
    }
    let out = temp.path("ark");
    success(&[
        "scan",
        path(&input),
        "--out",
        path(&out),
        "--format",
        "arkts",
        "--emit-all",
    ]);
    let info = read_json(&out.join("summary.json"));
    assert_eq!(info["method_format"], "arkts");
    assert_eq!(info["output_kind"], "arkts_method_fragments");
    assert_eq!(info["entries"][0]["counts"]["emitted_with_lazy_imports"], 3);
    assert_eq!(info["entries"][0]["counts"]["ast_validation_failed"], 0);
    let source =
        fs::read_to_string(out.join(format!("abc-0/method-{:x}.ts", method.offset))).unwrap();
    assert!(source.contains("import lazy"));
    for cmd in ["decompile", "scan"] {
        failure(
            &[cmd, path(&input), "--format", "commonjs"],
            "invalid method --format",
        );
    }
    failure(
        &[
            "decompile",
            path(&input),
            "--method",
            &offset,
            "--format",
            "esm",
        ],
        "unsupported_lazy_module_requests",
    );
}
