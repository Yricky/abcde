//! Real ABC module metadata plus executable ESM linkage, mutation, and TDZ checks.
use abcde::{
    abc::Abc,
    isa::Isa,
    module::{self, DecompiledModule},
};
use std::process::Command;

const RECORD: &str = "&module&1";
struct Method<'a> {
    name: &'a str,
    kind: u8,
    registers: u32,
    args: u32,
    code: Vec<u8>,
}
fn method<'a>(name: &'a str, registers: u32, args: u32, code: &[u8]) -> Method<'a> {
    Method {
        name,
        kind: 1,
        registers,
        args,
        code: code.to_vec(),
    }
}
fn root(code: &[u8]) -> Method<'_> {
    method("func_main_0", 1, 0, code)
}
#[derive(Default)]
struct Metadata<'a> {
    requests: Vec<&'a str>,
    imports: Vec<(&'a str, &'a str, u16)>,
    locals: Vec<(&'a str, &'a str)>,
    indirect: Vec<(&'a str, &'a str, u16)>,
    stars: Vec<u16>,
    flags: Vec<(&'a str, u32)>,
    dependency_flags: Vec<(&'a str, u32)>,
    omit_dependencies: bool,
}
fn exports<'a>(names: &'a [&'a str]) -> Metadata<'a> {
    Metadata {
        locals: names.iter().map(|&n| (n, n)).collect(),
        ..Default::default()
    }
}
fn uleb(bytes: &mut Vec<u8>, mut value: u32) {
    loop {
        let byte = (value & 127) as u8;
        value >>= 7;
        bytes.push(byte | if value == 0 { 0 } else { 128 });
        if value == 0 {
            break;
        }
    }
}
fn word(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}
fn string(bytes: &mut Vec<u8>, text: &str) -> u32 {
    assert!(text.is_ascii());
    let offset = bytes.len() as u32;
    uleb(bytes, (text.len() as u32) << 1);
    bytes.extend_from_slice(text.as_bytes());
    bytes.push(0);
    offset
}
fn patch(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn module_record(bytes: &mut Vec<u8>, meta: &Metadata<'_>) -> u32 {
    let requests: Vec<_> = meta.requests.iter().map(|s| string(bytes, s)).collect();
    let imports: Vec<_> = meta
        .imports
        .iter()
        .map(|(a, b, c)| (string(bytes, a), string(bytes, b), *c))
        .collect();
    let locals: Vec<_> = meta
        .locals
        .iter()
        .map(|(a, b)| (string(bytes, a), string(bytes, b)))
        .collect();
    let indirect: Vec<_> = meta
        .indirect
        .iter()
        .map(|(a, b, c)| (string(bytes, a), string(bytes, b), *c))
        .collect();
    let start = bytes.len() as u32;
    word(bytes, 0);
    word(bytes, requests.len() as u32);
    for r in requests {
        word(bytes, r);
    }
    word(bytes, imports.len() as u32);
    for (a, b, c) in imports {
        word(bytes, a);
        word(bytes, b);
        bytes.extend_from_slice(&c.to_le_bytes());
    }
    word(bytes, 0); // namespace import count
    word(bytes, locals.len() as u32);
    for (a, b) in locals {
        word(bytes, a);
        word(bytes, b);
    }
    word(bytes, indirect.len() as u32);
    for (a, b, c) in indirect {
        word(bytes, a);
        word(bytes, b);
        bytes.extend_from_slice(&c.to_le_bytes());
    }
    word(bytes, meta.stars.len() as u32);
    for s in &meta.stars {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    start
}
/// Each requested dependency gets a real ESM class and empty ModuleRecord.
/// Method IDs precede string IDs in the shared index, matching closure fixtures.
fn fixture(methods: &[Method<'_>], strings: &[&str], meta: &Metadata<'_>) -> Abc {
    Abc::parse(fixture_bytes(methods, strings, meta)).unwrap()
}
fn fixture_bytes(methods: &[Method<'_>], strings: &[&str], meta: &Metadata<'_>) -> Vec<u8> {
    let deps = if meta.omit_dependencies {
        vec![]
    } else {
        meta.requests.clone()
    };
    let class_count = 1 + deps.len();
    let msl_start = 100 + class_count * 4;
    let msl_count = methods.len() + strings.len();
    let mut bytes = vec![0; msl_start + msl_count * 4];
    bytes[..8].copy_from_slice(b"PANDA\0\0\0");
    bytes[12..16].copy_from_slice(&[13, 0, 1, 0]);
    let mut headers = vec![];
    let mut field_sets = vec![];
    for (ci, record) in std::iter::once(RECORD)
        .chain(deps.iter().copied())
        .enumerate()
    {
        let class = string(&mut bytes, &format!("L{record};"));
        patch(&mut bytes, 100 + ci * 4, class);
        word(&mut bytes, 0);
        uleb(&mut bytes, 0);
        let extra = if ci == 0 {
            &meta.flags
        } else {
            &meta.dependency_flags
        };
        let mut fields = vec![("moduleRecordIdx", 0), ("isCommonjs", 0)];
        fields.extend(extra.iter().copied());
        uleb(&mut bytes, fields.len() as u32);
        uleb(&mut bytes, if ci == 0 { methods.len() as u32 } else { 0 });
        bytes.push(0);
        let mut locations = vec![];
        for &(name, value) in &fields {
            let at = bytes.len();
            bytes.extend_from_slice(&[0; 8]);
            bytes.extend_from_slice(&[0, 2]);
            word(&mut bytes, value);
            bytes.push(0);
            locations.push((at, name));
        }
        field_sets.push(locations);
        if ci == 0 {
            for (mi, m) in methods.iter().enumerate() {
                let at = bytes.len();
                patch(&mut bytes, msl_start + mi * 4, at as u32);
                bytes.extend_from_slice(&[0; 8]);
                uleb(&mut bytes, u32::from(m.kind) << 8);
                bytes.push(1);
                let cp = bytes.len();
                word(&mut bytes, 0);
                bytes.push(0);
                headers.push((at, cp));
            }
        }
    }
    for (m, &(at, cp)) in methods.iter().zip(&headers) {
        let offset = bytes.len() as u32;
        patch(&mut bytes, cp, offset);
        uleb(&mut bytes, m.registers);
        uleb(&mut bytes, m.args + 3);
        uleb(&mut bytes, m.code.len() as u32);
        uleb(&mut bytes, 0);
        bytes.extend_from_slice(&m.code);
        let name = string(&mut bytes, m.name);
        patch(&mut bytes, at + 4, name);
    }
    for (si, s) in strings.iter().enumerate() {
        let at = string(&mut bytes, s);
        patch(&mut bytes, msl_start + (methods.len() + si) * 4, at);
    }
    for (ci, fields) in field_sets.iter().enumerate() {
        for &(at, name) in fields {
            let offset = string(&mut bytes, name);
            patch(&mut bytes, at + 4, offset);
        }
        let empty = Metadata::default();
        let offset = module_record(&mut bytes, if ci == 0 { meta } else { &empty });
        patch(&mut bytes, fields[0].0 + 10, offset);
    }
    bytes.resize(bytes.len() + methods.len() * 256 + class_count * 256, 0);
    let size = bytes.len() as u32;
    let first_class = u32::from_le_bytes(bytes[100..104].try_into().unwrap());
    for (at, value) in [
        (16, size),
        (28, class_count as u32),
        (32, 100),
        (52, 1),
        (56, 60),
        (60, first_class),
        (64, size),
        (76, msl_count as u32),
        (80, msl_start as u32),
    ] {
        patch(&mut bytes, at, value);
    }
    bytes[44..52].fill(0xff);
    bytes[84..100].fill(0xff);
    bytes
}
fn recover(
    methods: &[Method<'_>],
    strings: &[&str],
    meta: &Metadata<'_>,
) -> anyhow::Result<DecompiledModule> {
    module::decompile(
        &fixture(methods, strings, meta),
        RECORD,
        &Isa::load().unwrap(),
    )
}
fn rejects(methods: &[Method<'_>], strings: &[&str], meta: &Metadata<'_>, expected: &str) {
    let e = recover(methods, strings, meta)
        .err()
        .expect("module must be rejected");
    assert!(
        format!("{e:#}").contains(expected),
        "expected {expected}: {e:#}"
    );
}
fn execute(result: &DecompiledModule, deps: &[(&str, &str)], assertions: &str) {
    let script = format!(
        r#"
const vm=require('node:vm'), assert=require('node:assert/strict');
const context=vm.createContext({{assert, order:[]}});
const deps=new Map({}.map(([name,source]) => [name,new vm.SourceTextModule(source,{{context,identifier:name}})]));
const subject=new vm.SourceTextModule({},{{context,identifier:'subject'}});
const deadline=setTimeout(()=>{{console.error('module test timed out');process.exit(1)}},3000);
(async()=>{{
 await subject.link(name=>{{assert.ok(deps.has(name),name);return deps.get(name)}});
 const ns=subject.namespace;
 {}
}})().then(()=>clearTimeout(deadline),e=>{{console.error(e);process.exit(1)}});
"#,
        serde_json::to_string(deps).unwrap(),
        serde_json::to_string(&result.source).unwrap(),
        assertions
    );
    let node = std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into());
    let output = Command::new(&node)
        .args(["--experimental-vm-modules", "-e", &script])
        .output()
        .unwrap_or_else(|e| panic!("Node is required ({node:?}): {e}"));
    assert!(
        output.status.success(),
        "{}\nGenerated source:\n{}",
        String::from_utf8_lossy(&output.stderr),
        result.source
    );
}

#[test]
fn unused_named_and_default_imports_still_validate_exports_at_link_time() {
    for imported in ["missing", "default"] {
        let result = recover(
            &[root(&[101])],
            &[],
            &Metadata {
                requests: vec!["&dep&1"],
                imports: vec![("unused", imported, 0)],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.lowered.imports.len(), 1);
        let script = format!(
            r#"
const vm=require('node:vm'), assert=require('node:assert/strict');
const context=vm.createContext({{}});
const subject=new vm.SourceTextModule({},{{context}});
const dep=new vm.SourceTextModule('export const present=1;',{{context}});
(async()=>{{ await assert.rejects(subject.link(()=>dep),{{name:'SyntaxError'}}); }})()
 .catch(e=>{{console.error(e);process.exit(1)}});
"#,
            serde_json::to_string(&result.source).unwrap()
        );
        let output = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
            .args(["--experimental-vm-modules", "-e", &script])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn scalar_undefined_initialization_and_namespace_tdz() {
    let result = recover(
        &[root(&[
            98, 7, 0, 0, 0, 124, 0, 0, 124, 1, 98, 9, 0, 0, 0, 124, 0, 101,
        ])],
        &[],
        &exports(&["value", "empty"]),
    )
    .unwrap();
    execute(
        &result,
        &[],
        "assert.throws(()=>ns.value,{name:'ReferenceError'}); assert.throws(()=>ns.empty,{name:'ReferenceError'}); await subject.evaluate({timeout:2000}); assert.equal(ns.value,9); assert.equal(ns.empty,undefined);",
    );
    assert_eq!(result.metadata.local_exports.len(), 2);
    assert_eq!(result.record_name, RECORD);
}
#[test]
fn aliases_default_and_string_exports_share_child_mutations() {
    let meta = Metadata {
        locals: vec![
            ("value", "value"),
            ("value", "alias"),
            ("value", "default"),
            ("value", "not an identifier"),
            ("get", "get"),
            ("set", "set"),
        ],
        ..Default::default()
    };
    let result = recover(
        &[
            root(&[
                98, 3, 0, 0, 0, 124, 0, 51, 0, 1, 0, 0, 124, 1, 51, 0, 2, 0, 1, 124, 2, 101,
            ]),
            method("get", 0, 0, &[125, 0, 100]),
            method("set", 0, 1, &[96, 3, 124, 0, 125, 0, 100]),
        ],
        &[],
        &meta,
    )
    .unwrap();
    execute(
        &result,
        &[],
        "await subject.evaluate({timeout:2000}); assert.equal(ns.get(),3); assert.equal(ns.set(27),27); for(const key of ['value','alias','default','not an identifier']) assert.equal(ns[key],27); assert.equal(ns.get(),27); ns.set(undefined); assert.equal(ns.alias,undefined);",
    );
    assert_eq!(
        result
            .metadata
            .local_exports
            .iter()
            .map(|e| e.slot)
            .collect::<Vec<_>>(),
        vec![0, 0, 0, 0, 1, 2]
    );
}
#[test]
fn nested_child_captures_module_and_lexical_bindings() {
    let result = recover(
        &[
            root(&[98, 10, 0, 0, 0, 124, 0, 51, 0, 1, 0, 0, 124, 1, 101]),
            method(
                "middle",
                0,
                0,
                &[9, 1, 98, 20, 0, 0, 0, 61, 0, 51, 0, 2, 0, 0, 100],
            ),
            method("leaf", 1, 0, &[125, 0, 97, 0, 60, 0, 10, 0, 0, 100]),
        ],
        &[],
        &exports(&["value", "middle"]),
    )
    .unwrap();
    execute(
        &result,
        &[],
        "await subject.evaluate({timeout:2000}); assert.equal(ns.middle()(),30);",
    );
}
#[test]
fn early_callback_preserves_tdz_before_later_initializer() {
    let meta = Metadata {
        requests: vec!["&dep&1"],
        imports: vec![("invoke", "invoke", 0)],
        locals: vec![("value", "value")],
        ..Default::default()
    };
    let result = recover(
        &[
            root(&[
                51, 0, 1, 0, 0, 97, 0, 126, 0, 254, 9, 2, 0, 42, 0, 0, 98, 8, 0, 0, 0, 124, 0, 101,
            ]),
            method("early", 0, 0, &[125, 0, 254, 9, 2, 0, 100]),
        ],
        &["value"],
        &meta,
    )
    .unwrap();
    execute(
        &result,
        &[(
            "&dep&1",
            "export function invoke(f) { assert.throws(f,{name:'ReferenceError'}); globalThis.saved=f; }",
        )],
        "await subject.evaluate({timeout:2000}); assert.equal(ns.value,8); assert.equal(context.saved(),8);",
    );
}
#[test]
fn import_and_reexports_remain_live_and_requests_keep_evaluation_order() {
    let meta = Metadata {
        requests: vec!["&side&1", "&live&1", "&star&1"],
        imports: vec![("value", "value", 1)],
        locals: vec![("getter", "getter")],
        indirect: vec![("renamed", "value", 1)],
        stars: vec![2],
        ..Default::default()
    };
    let result = recover(
        &[
            root(&[51, 0, 1, 0, 0, 124, 0, 101]),
            method("getter", 0, 0, &[126, 0, 254, 9, 2, 0, 100]),
        ],
        &["value"],
        &meta,
    )
    .unwrap();
    execute(
        &result,
        &[
            ("&side&1", "order.push('side');"),
            (
                "&live&1",
                "order.push('live'); export let value=5; export function update(){value=19;}",
            ),
            ("&star&1", "order.push('star'); export const star=42;"),
        ],
        "await subject.evaluate({timeout:2000}); assert.deepEqual(Array.from(context.order),['side','live','star']); assert.equal(ns.getter(),5); assert.equal(ns.renamed,5); assert.equal(ns.star,42); deps.get('&live&1').namespace.update(); assert.equal(ns.getter(),19); assert.equal(ns.renamed,19);",
    );
}
#[test]
fn unknown_slots_and_missing_initializer_are_rejected() {
    rejects(
        &[root(&[0, 124, 1, 101])],
        &[],
        &exports(&["x"]),
        "invalid_local_module_slot",
    );
    rejects(
        &[root(&[101])],
        &[],
        &exports(&["x"]),
        "uninitialized_module_export",
    );
}
#[test]
fn conditional_initializer_is_rejected() {
    rejects(
        &[root(&[0, 79, 4, 124, 0, 101])],
        &[],
        &exports(&["x"]),
        "unsupported_module_control_flow",
    );
}
#[test]
fn child_write_before_root_initialization_is_rejected() {
    rejects(
        &[
            root(&[51, 0, 1, 0, 0, 0, 124, 0, 101]),
            method("write", 0, 0, &[0, 124, 0, 100]),
        ],
        &[],
        &exports(&["x"]),
        "unsupported_module_early_write",
    );
}
#[test]
fn unguarded_early_child_read_and_effect_before_guard_are_rejected() {
    for code in [vec![125, 0, 100], vec![125, 0, 41, 0, 254, 9, 2, 0, 100]] {
        rejects(
            &[
                root(&[51, 0, 1, 0, 0, 0, 124, 0, 101]),
                method("read", 0, 0, &code),
            ],
            &["x"],
            &exports(&["x"]),
            "unproven_local_module_tdz",
        );
    }
}
#[test]
fn root_implicit_runtime_arguments_are_rejected() {
    for arg in 1..=3 {
        rejects(
            &[root(&[96, arg, 124, 0, 101])],
            &[],
            &exports(&["x"]),
            "unsupported_module_implicit:",
        );
    }
}
#[test]
fn native_and_unresolved_dependencies_are_rejected() {
    for request in ["@ohos:hilog", "&absent&1"] {
        let meta = Metadata {
            requests: vec![request],
            omit_dependencies: true,
            ..Default::default()
        };
        rejects(&[root(&[101])], &[], &meta, "unverified_module_dependency");
    }
}
#[test]
fn shared_top_level_await_and_lazy_flags_are_rejected_on_root_and_dependency() {
    for (flag, error) in [
        ("isSharedModule", "unsupported_shared_module"),
        ("hasTopLevelAwait", "unsupported_module_top_level_await"),
        ("moduleRequestPhaseIdx", "unsupported_lazy_module_requests"),
    ] {
        for dependency in [false, true] {
            let mut meta = Metadata::default();
            if dependency {
                meta.requests.push("&dep&1");
                meta.dependency_flags.push((flag, 1));
            } else {
                meta.flags.push((flag, 1));
            }
            rejects(&[root(&[101])], &[], &meta, error);
        }
    }
}
#[test]
fn standalone_decompile_does_not_accept_module_slots() {
    let abc = fixture(&[root(&[0, 124, 0, 101])], &[], &exports(&["x"]));
    let e = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
        .err()
        .expect("standalone module operation must reject");
    assert!(format!("{e:#}").contains("module"), "{e:#}");
}

#[test]
fn cli_module_source_ir_scan_limits_and_unknown_record() {
    struct Temp(std::path::PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let temp =
        Temp(std::env::temp_dir().join(format!("abcde-modules-{}-{unique}", std::process::id())));
    std::fs::create_dir(&temp.0).unwrap();
    let abc = temp.0.join("subject.abc");
    let out = temp.0.join("subject.mjs");
    let ir = temp.0.join("subject.ir.json");
    let meta = Metadata {
        requests: vec!["&dep&1"],
        locals: vec![("x", "x")],
        ..Default::default()
    };
    let methods = [root(&[98, 42, 0, 0, 0, 124, 0, 101])];
    let bytes = fixture_bytes(&methods, &[], &meta);
    std::fs::write(&abc, &bytes).unwrap();
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_abcde"))
            .args(args)
            .output()
            .unwrap()
    };
    let output = invoke(&[
        "module",
        abc.to_str().unwrap(),
        "--record",
        RECORD,
        "--out",
        out.to_str().unwrap(),
        "--ir",
        ir.to_str().unwrap(),
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        recover(&methods, &[], &meta).unwrap().source
    );
    let sidecar: serde_json::Value = serde_json::from_slice(&std::fs::read(&ir).unwrap()).unwrap();
    assert_eq!(sidecar["output_kind"], "recovered_es_module");
    assert_eq!(sidecar["record"], RECORD);
    assert_eq!(sidecar["module_origins"][0]["operation"], "initialize");
    for limit in [0, 1, 2] {
        let report = temp.0.join(format!("report-{limit}"));
        let output = invoke(&[
            "scan-modules",
            abc.to_str().unwrap(),
            "--out",
            report.to_str().unwrap(),
            "--limit",
            &limit.to_string(),
            "--emit-all",
        ]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let summary: serde_json::Value =
            serde_json::from_slice(&std::fs::read(report.join("summary.json")).unwrap()).unwrap();
        assert_eq!(summary["entries"][0]["counts"]["records_total"], 2);
        assert_eq!(summary["entries"][0]["counts"]["records_scanned"], limit);
        assert_eq!(
            summary["entries"][0]["counts"]["emitted"],
            usize::from(limit > 0)
        );
        assert_eq!(summary["complete"], limit == 2);
        let records = std::fs::read_to_string(report.join("abc-0/modules.jsonl")).unwrap();
        assert_eq!(records.lines().count(), limit);
        if limit > 0 {
            assert!(report.join("abc-0/module-0.mjs").exists());
        }
    }
    let output = invoke(&["module", abc.to_str().unwrap(), "--record", "&missing&1"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(std::fs::read(&abc).unwrap(), bytes);
}
