//! Real ABC module metadata plus executable ESM linkage, mutation, and TDZ checks.
use abcde::{
    abc::Abc,
    isa::Isa,
    module::{self, DecompiledModule, ModuleFormat},
};
use std::process::Command;

const RECORD: &str = "&module&1";
struct Method<'a> {
    name: &'a str,
    kind: u8,
    registers: u32,
    args: u32,
    code: Vec<u8>,
    tries: Vec<(u32, u32, u32, u32, u32)>,
}
fn method<'a>(name: &'a str, registers: u32, args: u32, code: &[u8]) -> Method<'a> {
    Method {
        name,
        kind: 1,
        registers,
        args,
        code: code.to_vec(),
        tries: vec![],
    }
}
fn root(code: &[u8]) -> Method<'static> {
    method("func_main_0", 1, 0, code)
}
#[derive(Default)]
struct Metadata<'a> {
    requests: Vec<&'a str>,
    imports: Vec<(&'a str, &'a str, u16)>,
    namespaces: Vec<(&'a str, u16)>,
    phases: Option<Vec<u8>>,
    dependency_phases: Option<Vec<u8>>,
    locals: Vec<(&'a str, &'a str)>,
    indirect: Vec<(&'a str, &'a str, u16)>,
    stars: Vec<u16>,
    flags: Vec<(&'a str, u32)>,
    dependency_flags: Vec<(&'a str, u32)>,
    omit_dependencies: bool,
    class_buffers: Vec<Vec<ClassLiteral<'a>>>,
}
enum ClassLiteral<'a> {
    Key(&'a str),
    Method(usize, u8),
    Length(u16),
    Count(i32),
    Accessor,
}
fn class_buffer<'a>(members: &[(&'a str, usize, u16)], instances: i32) -> Vec<ClassLiteral<'a>> {
    let mut values = Vec::new();
    for &(key, method, length) in members {
        values.extend([
            ClassLiteral::Key(key),
            ClassLiteral::Method(method, 6),
            ClassLiteral::Length(length),
        ]);
    }
    values.push(ClassLiteral::Count(instances));
    values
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
    let namespaces: Vec<_> = meta
        .namespaces
        .iter()
        .map(|(n, r)| (string(bytes, n), *r))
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
    word(bytes, namespaces.len() as u32);
    for (name, request) in namespaces {
        word(bytes, name);
        bytes.extend_from_slice(&request.to_le_bytes());
    }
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
        let mut deps = meta.requests.clone();
        let mut seen = std::collections::BTreeSet::new();
        deps.retain(|request| seen.insert(*request));
        deps
    };
    let class_count = 1 + deps.len();
    let msl_start = 100 + class_count * 4;
    let msl_count = methods.len() + strings.len() + meta.class_buffers.len();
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
        if (if ci == 0 {
            &meta.phases
        } else {
            &meta.dependency_phases
        })
        .is_some()
        {
            fields.push(("moduleRequestPhaseIdx", 0));
        }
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
        uleb(&mut bytes, m.tries.len() as u32);
        bytes.extend_from_slice(&m.code);
        for &(start, length, type_index, handler, size) in &m.tries {
            for value in [start, length, 1, type_index, handler, size] {
                uleb(&mut bytes, value);
            }
        }
        let name = string(&mut bytes, m.name);
        patch(&mut bytes, at + 4, name);
    }
    for (si, s) in strings.iter().enumerate() {
        let at = string(&mut bytes, s);
        patch(&mut bytes, msl_start + (methods.len() + si) * 4, at);
    }
    for (bi, values) in meta.class_buffers.iter().enumerate() {
        let keys: Vec<_> = values
            .iter()
            .map(|value| {
                if let ClassLiteral::Key(key) = value {
                    Some(string(&mut bytes, key))
                } else {
                    None
                }
            })
            .collect();
        let offset = bytes.len() as u32;
        patch(
            &mut bytes,
            msl_start + (methods.len() + strings.len() + bi) * 4,
            offset,
        );
        word(&mut bytes, values.len() as u32 * 2);
        for (value, key) in values.iter().zip(keys) {
            match value {
                ClassLiteral::Key(_) => {
                    bytes.push(5);
                    word(&mut bytes, key.unwrap());
                }
                ClassLiteral::Method(mi, tag) => {
                    bytes.push(*tag);
                    word(&mut bytes, headers[*mi].0 as u32);
                }
                ClassLiteral::Length(length) => {
                    bytes.push(9);
                    bytes.extend_from_slice(&length.to_le_bytes());
                }
                ClassLiteral::Count(count) => {
                    bytes.push(2);
                    word(&mut bytes, *count as u32);
                }
                ClassLiteral::Accessor => {
                    bytes.extend_from_slice(&[8, 0]);
                }
            }
        }
    }
    for (ci, fields) in field_sets.iter().enumerate() {
        for &(at, name) in fields {
            let offset = string(&mut bytes, name);
            patch(&mut bytes, at + 4, offset);
        }
        let empty = Metadata {
            requests: vec!["external-dep"; meta.dependency_phases.as_ref().map_or(0, Vec::len)],
            ..Default::default()
        };
        let offset = module_record(&mut bytes, if ci == 0 { meta } else { &empty });
        patch(&mut bytes, fields[0].0 + 10, offset);
        if let Some(phases) = if ci == 0 {
            &meta.phases
        } else {
            &meta.dependency_phases
        } {
            let offset = bytes.len() as u32;
            word(&mut bytes, phases.len() as u32);
            bytes.extend_from_slice(phases);
            let field = fields
                .iter()
                .find(|(_, name)| *name == "moduleRequestPhaseIdx")
                .unwrap();
            patch(&mut bytes, field.0 + 10, offset);
        }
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
    // Exercise both source modes in independent realms. Shared state or
    // mutations of builtins in one run must not affect the other.
    let simplified = result.simplified_source().unwrap();
    execute_source(&result.source, deps, assertions);
    if simplified != result.source {
        execute_source(&simplified, deps, assertions);
    }
}

fn execute_source(source: &str, deps: &[(&str, &str)], assertions: &str) {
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
        serde_json::to_string(source).unwrap(),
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
        source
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
        "uninitialized_module_export",
    );
}
#[test]
fn a_checked_write_keeps_the_native_tdz_before_module_initialization() {
    let meta = Metadata {
        requests: vec!["&dep&1"],
        imports: vec![("invoke", "invoke", 0)],
        locals: vec![("value", "value"), ("value", "alias")],
        ..Default::default()
    };
    // Create the writer, publish it through a dependency and only then
    // initialize the export. The same function must work after evaluation.
    let result = recover(
        &[
            root(&[
                51, 0, 1, 0, 1, 97, 0, 126, 0, 254, 9, 2, 0, 42, 0, 0, 98, 8, 0, 0, 0, 124, 0, 101,
            ]),
            method(
                "writer",
                0,
                1,
                &[125, 0, 254, 9, 2, 0, 96, 3, 124, 0, 125, 0, 100],
            ),
        ],
        &["value"],
        &meta,
    )
    .unwrap();
    let origin = result
        .lowered
        .module_origins
        .iter()
        .find(|o| {
            o.owner_method != result.entry_method
                && o.operation == "read"
                && o.instruction_offset == 0
        })
        .unwrap();
    assert_eq!(origin.guard_offset, Some(2));
    execute(
        &result,
        &[(
            "&dep&1",
            "export function invoke(f) { assert.throws(()=>f(1),{name:'ReferenceError'}); globalThis.saved=f; }",
        )],
        "await subject.evaluate({timeout:2000}); assert.equal(ns.value,8); assert.equal(context.saved(33),33); assert.equal(ns.alias,33); context.saved(undefined); assert.equal(ns.value,undefined);",
    );
}

#[test]
fn checked_module_write_requires_the_same_slot_on_every_normal_path() {
    let entry = || root(&[51, 0, 1, 0, 1, 124, 0, 0, 124, 1, 0, 124, 2, 101]);
    let exports = exports(&["set", "first", "second"]);
    let good = method(
        "set",
        1,
        1,
        &[125, 1, 97, 0, 254, 6, 0, 4, 96, 4, 124, 1, 101],
    );
    let result = recover(&[entry(), good], &["first"], &exports).unwrap();
    execute(
        &result,
        &[],
        "await subject.evaluate();ns.set(19);assert.equal(ns.first,19);assert.equal(ns.second,undefined);",
    );
    for code in [
        // Guard a different export.
        vec![125, 1, 254, 9, 2, 0, 96, 4, 124, 2, 101],
        // A direct edge to the guard supplies an unrelated accumulator.
        vec![96, 4, 79, 4, 125, 1, 254, 9, 2, 0, 96, 4, 124, 1, 101],
        // The taken path bypasses the check and joins before the store.
        vec![96, 4, 79, 8, 125, 1, 254, 9, 2, 0, 96, 4, 124, 1, 101],
    ] {
        rejects(
            &[entry(), method("set", 1, 1, &code)],
            &["first"],
            &exports,
            "unsupported_module_early_write",
        );
    }
    // The exceptional successor of the guard knows nothing about readiness.
    let mut caught = method(
        "set",
        1,
        1,
        &[125, 1, 254, 9, 2, 0, 101, 96, 4, 124, 1, 101],
    );
    caught.tries = vec![(0, 6, 0, 7, 0)];
    rejects(
        &[entry(), caught],
        &["first"],
        &exports,
        "unsupported_module_early_write",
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
fn native_and_unresolved_dependencies_warn_and_preserve_imports() {
    for request in ["@ohos:hilog", "&absent&1"] {
        let meta = Metadata {
            requests: vec![request, "&side&1"],
            imports: vec![("value", "value", 0)],
            locals: vec![("value", "value")],
            omit_dependencies: true,
            ..Default::default()
        };
        let result = recover(
            &[root(&[126, 0, 254, 9, 1, 0, 124, 0, 101])],
            &["value"],
            &meta,
        )
        .unwrap();
        let warnings: Vec<_> = result
            .lowered
            .diagnostics
            .iter()
            .filter(|d| d.contains("unverified_module_dependency"))
            .collect();
        assert_eq!(warnings.len(), 2);
        for request in &meta.requests {
            assert!(warnings.iter().any(|d| d.contains(request)));
        }
        execute(
            &result,
            &[
                (request, "order.push('value'); export const value=42;"),
                ("&side&1", "order.push('side');"),
            ],
            "await subject.evaluate({timeout:2000}); assert.equal(ns.value,42); assert.deepEqual(Array.from(context.order),['value','side']);",
        );
    }
}

#[test]
fn verified_dependencies_do_not_warn() {
    let meta = Metadata {
        requests: vec!["&dep&1"],
        ..Default::default()
    };
    let result = recover(&[root(&[101])], &[], &meta).unwrap();
    assert!(
        !result
            .lowered
            .diagnostics
            .iter()
            .any(|d| d.contains("unverified_module_dependency"))
    );
}
#[test]
fn shared_and_top_level_await_flags_are_rejected_on_root_and_dependency() {
    for (flag, error) in [
        ("isSharedModule", "unsupported_shared_module"),
        ("hasTopLevelAwait", "unsupported_module_top_level_await"),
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
        for field in ["records_with_code", "records_with_entry_code"] {
            assert_eq!(
                summary["entries"][0]["counts"][field],
                usize::from(limit > 0)
            );
        }
        assert_eq!(
            summary["entries"][0]["counts"]["emitted"],
            usize::from(limit > 0)
        );
        assert_eq!(
            summary["entries"][0]["counts"]["module_files_written"],
            usize::from(limit > 0)
        );
        assert_eq!(
            summary["entries"][0]["counts"]["emitted_with_initializer_control_flow"],
            0
        );
        assert_eq!(
            summary["entries"][0]["counts"]["emitted_with_initializer_exception_regions"],
            0
        );
        assert_eq!(summary["complete"], limit == 2);
        let records = std::fs::read_to_string(report.join("abc-0/modules.jsonl")).unwrap();
        assert_eq!(records.lines().count(), limit);
        for (index, line) in records.lines().enumerate() {
            let row: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(row["has_code"], index == 0);
            assert_eq!(row["has_entry_code"], index == 0);
        }
        if limit > 0 {
            assert!(report.join("abc-0/module-0.mjs").exists());
            let row: serde_json::Value =
                serde_json::from_str(records.lines().next().unwrap()).unwrap();
            assert_eq!(row["source_file"], "module-0.mjs");
            assert!(
                report
                    .join("abc-0")
                    .join(row["source_file"].as_str().unwrap())
                    .exists()
            );
        }
        let mut existing = vec![
            report.join("summary.json"),
            report.join("abc-0/modules.jsonl"),
        ];
        if limit > 0 {
            existing.push(report.join("abc-0/module-0.mjs"));
            existing.push(report.join("abc-0/module-0.ir.json"));
        }
        let snapshots: Vec<_> = existing
            .iter()
            .map(|path| std::fs::read(path).unwrap())
            .collect();
        let collision = invoke(&[
            "scan-modules",
            abc.to_str().unwrap(),
            "--out",
            report.to_str().unwrap(),
            "--emit-all",
        ]);
        assert!(
            !collision.status.success(),
            "existing module report must not be overwritten"
        );
        for (path, before) in existing.iter().zip(snapshots) {
            assert_eq!(
                std::fs::read(path).unwrap(),
                before,
                "{} was modified",
                path.display()
            );
        }
    }
    let output = invoke(&["module", abc.to_str().unwrap(), "--record", "&missing&1"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(std::fs::read(&abc).unwrap(), bytes);
}

#[test]
fn scan_uses_method_code_before_recovery_and_requires_a_unique_entry() {
    let temp = tempfile::tempdir().unwrap();
    let abc = temp.path().join("failed.abc");
    for (case, methods, entry) in [
        ("no-entry", vec![method("other", 1, 0, &[101])], false),
        ("ambiguous", vec![root(&[101]), root(&[101])], false),
        ("unsupported", vec![root(&[101])], true),
    ] {
        let meta = Metadata {
            flags: vec![("hasTopLevelAwait", 1)],
            ..Default::default()
        };
        std::fs::write(&abc, fixture_bytes(&methods, &[], &meta)).unwrap();
        let report = temp.path().join(case);
        let output = Command::new(env!("CARGO_BIN_EXE_abcde"))
            .arg("scan-modules")
            .arg(&abc)
            .arg("--out")
            .arg(&report)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let summary: serde_json::Value =
            serde_json::from_slice(&std::fs::read(report.join("summary.json")).unwrap()).unwrap();
        let counts = &summary["entries"][0]["counts"];
        assert_eq!(counts["records_with_code"], 1);
        assert_eq!(counts["records_with_entry_code"], usize::from(entry));
        assert_eq!(counts["emitted"], 0);
        assert_eq!(counts["recovery_failed"], 1);
        let row: serde_json::Value =
            serde_json::from_slice(&std::fs::read(report.join("abc-0/modules.jsonl")).unwrap())
                .unwrap();
        assert_eq!(row["has_code"], true);
        assert_eq!(row["has_entry_code"], entry);
        assert_eq!(row["status"], "recovery_failed");
    }
}

fn class_method<'a>(name: &'a str, registers: u32, args: u32, code: &[u8]) -> Method<'a> {
    let mut result = method(name, registers, args, code);
    result.kind = 0;
    result
}
fn define_class(buffer: u8, length: u8) -> Vec<u8> {
    vec![0x70, 0x61, 0, 0x35, 0, 1, 0, buffer, 0, length, 0, 0]
}
fn class_root(buffer: u8, length: u8) -> Method<'static> {
    let mut bytes = define_class(buffer, length);
    bytes.extend_from_slice(&[0x7c, 0, 0x65]);
    root(&bytes)
}

#[test]
fn ordinary_class_preserves_construction_methods_prototypes_and_descriptors() {
    let result = recover(
        &[
            class_root(5, 1),
            class_method("#~@0=#Box", 0, 1, &[0x60, 3, 0x4a, 0, 4, 0, 0x6f, 0x64]),
            class_method("#~@0>#get", 0, 0, &[0x49, 0, 4, 0, 0x64]),
            class_method("#~@0>#make", 0, 1, &[0x60, 3, 0x64]),
        ],
        &["value"],
        &Metadata {
            locals: vec![("Box", "Box")],
            class_buffers: vec![class_buffer(&[("get", 2, 0), ("make", 3, 1)], 1)],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.lowered.classes.len(), 1);
    assert_eq!(result.lowered.classes[0].instance_methods, 1);
    assert_eq!(result.lowered.classes[0].static_methods, 1);
    assert!(result.source.contains("class {"), "{}", result.source);
    execute(
        &result,
        &[],
        r#"
await subject.evaluate();
const C=ns.Box, instance=new C(17);
assert.equal(instance.get(),17); assert.equal(C.make(23),23);
assert.equal(C.prototype.get.call({value:37}),37);
assert.equal(C.name,'Box'); assert.equal(C.length,1);
assert.equal(C.prototype.get.name,'get'); assert.equal(C.prototype.get.length,0);
assert.equal(C.make.name,'make'); assert.equal(C.make.length,1);
assert.equal(Object.getPrototypeOf(instance),C.prototype);
assert.equal(C.prototype.constructor,C);
assert.equal(Object.getPrototypeOf(C),vm.runInContext('Function.prototype',context));
assert.equal(Object.getPrototypeOf(C.prototype),vm.runInContext('Object.prototype',context));
assert.throws(()=>C(),{name:'TypeError'});
assert.throws(()=>new C.prototype.get(),{name:'TypeError'});
assert.throws(()=>new C.make(),{name:'TypeError'});
assert.equal(Object.hasOwn(C.make,'prototype'),false);
assert.deepEqual(Object.keys(C.prototype),[]);
for(const [owner,key,value,writable,enumerable,configurable] of [
 [C,'prototype',C.prototype,false,false,false],
 [C,'name','Box',false,false,true], [C,'length',1,false,false,true],
 [C.prototype,'get',C.prototype.get,true,false,true],
 [C,'make',C.make,true,false,true],
 [C.prototype,'constructor',C,true,false,true]
]) assert.deepEqual(Object.getOwnPropertyDescriptor(owner,key),{value,writable,enumerable,configurable});
const get=C.prototype.get; assert.throws(()=>get(),{name:'TypeError'});
"#,
    );
}

#[test]
fn class_template_names_lengths_and_computed_keys_are_preserved() {
    let result = recover(
        &[
            class_root(3, 0),
            class_method("Named", 0, 1, &[0x65]),
            class_method("metadataName", 0, 2, &[0x60, 4, 0x64]),
        ],
        &[],
        &Metadata {
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(
                &[("__proto__", 2, 1), ("not-an-identifier", 2, 1)],
                1,
            )],
            ..Default::default()
        },
    )
    .unwrap();
    execute(
        &result,
        &[],
        r#"
vm.runInContext("Object.defineProperty(Object.prototype,'get',{value:()=>99,configurable:true})",context);
await subject.evaluate(); const C=ns.C;
vm.runInContext("delete Object.prototype.get",context);
assert.equal(C.name,'Named'); assert.equal(C.length,0);
assert.equal(C.prototype.__proto__.name,'metadataName'); assert.equal(C.prototype.__proto__.length,1);
assert.equal(C['not-an-identifier'].name,'metadataName'); assert.equal(C['not-an-identifier'].length,1);
assert.equal(new C().__proto__(11,29),29);
assert.equal(C['not-an-identifier'](11,31),31);
assert.throws(()=>new C.prototype.__proto__(),{name:'TypeError'});
assert.equal(Object.getPrototypeOf(C.prototype),vm.runInContext('Object.prototype',context));
"#,
    );
}

#[test]
fn base_constructor_return_uses_native_object_and_primitive_rules() {
    for (code, assertion) in [
        (
            vec![0x62, 7, 0, 0, 0, 0x64],
            "assert.ok(new ns.C() instanceof ns.C);",
        ),
        (
            vec![0x04, 0x64],
            "assert.equal(new ns.C() instanceof ns.C,false);",
        ),
    ] {
        let result = recover(
            &[class_root(2, 0), class_method("C", 0, 0, &code)],
            &[],
            &Metadata {
                locals: vec![("C", "C")],
                class_buffers: vec![class_buffer(&[], 0)],
                ..Default::default()
            },
        )
        .unwrap();
        execute(
            &result,
            &[],
            &format!("await subject.evaluate(); {assertion}"),
        );
    }
}

#[test]
fn class_methods_share_owner_lexical_and_live_module_bindings() {
    let mut code = vec![0x09, 1, 0x62, 7, 0, 0, 0, 0x3d, 0, 0x7c, 0];
    code.extend(define_class(5, 0));
    code.extend([0x7c, 1, 0x62, 11, 0, 0, 0, 0x7c, 0, 0x65]);
    let result = recover(
        &[
            root(&code),
            class_method("C", 0, 0, &[0x65]),
            class_method("read", 0, 0, &[0x7d, 0, 0x64]),
            class_method("lex", 0, 0, &[0x3c, 0, 0x64]),
            class_method("write", 0, 1, &[0x60, 3, 0x7c, 0, 0x3d, 0, 0x64]),
        ],
        &[],
        &Metadata {
            locals: vec![("value", "value"), ("C", "C")],
            class_buffers: vec![class_buffer(
                &[("read", 2, 0), ("lex", 3, 0), ("write", 4, 1)],
                3,
            )],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.lowered.classes[0].environments.len(), 1);
    execute(
        &result,
        &[],
        r#"await subject.evaluate(); const c=new ns.C();
assert.equal(c.read(),11); assert.equal(c.lex(),7); c.write(41);
assert.equal(c.read(),41); assert.equal(c.lex(),41); assert.equal(ns.value,41);
"#,
    );
}

#[test]
fn class_buffer_validation_rejects_every_unmodeled_or_malformed_member() {
    let cases = vec![
        (vec![], "invalid_class_buffer"),
        (vec![ClassLiteral::Key("x")], "invalid_class_buffer"),
        (class_buffer(&[], -1), "invalid_class_buffer"),
        (class_buffer(&[], 1), "invalid_class_buffer"),
        (
            vec![ClassLiteral::Accessor, ClassLiteral::Count(0)],
            "invalid_class_buffer",
        ),
        (
            vec![
                ClassLiteral::Key("x"),
                ClassLiteral::Accessor,
                ClassLiteral::Length(0),
                ClassLiteral::Count(1),
            ],
            "unsupported_class_member",
        ),
        (
            vec![
                ClassLiteral::Key("x"),
                ClassLiteral::Method(2, 7),
                ClassLiteral::Length(0),
                ClassLiteral::Count(1),
            ],
            "unsupported_class_member",
        ),
        (
            class_buffer(&[("prototype", 2, 0)], 0),
            "unsupported_class_key",
        ),
        (class_buffer(&[("name", 2, 0)], 0), "unsupported_class_key"),
        (
            class_buffer(&[("length", 2, 0)], 0),
            "unsupported_class_key",
        ),
        (
            class_buffer(&[("constructor", 2, 0)], 1),
            "unsupported_class_key",
        ),
        (
            class_buffer(&[("x", 2, 0), ("x", 2, 0)], 2),
            "unsupported_class_key",
        ),
    ];
    for (buffer, expected) in cases {
        rejects(
            &[
                class_root(3, 0),
                class_method("C", 0, 0, &[0x65]),
                class_method("m", 0, 0, &[0x65]),
            ],
            &[],
            &Metadata {
                locals: vec![("C", "C")],
                class_buffers: vec![buffer],
                ..Default::default()
            },
            expected,
        );
    }
}

#[test]
fn class_requires_explicit_hole_heritage_and_initialized_capture() {
    {
        let mut code = vec![0x09, 1, 0x3c, 0];
        code.extend([0x61, 0]);
        code.extend_from_slice(&define_class(2, 0)[3..]);
        code.extend([0x7c, 0, 0x65]);
        rejects(
            &[root(&code), class_method("C", 0, 0, &[0x65])],
            &[],
            &Metadata {
                locals: vec![("C", "C")],
                class_buffers: vec![class_buffer(&[], 0)],
                ..Default::default()
            },
            "unsupported_class_heritage",
        );
    }
    let mut code = vec![0x09, 1];
    code.extend(define_class(2, 0));
    code.extend([0x7c, 0, 0x65]);
    rejects(
        &[root(&code), class_method("C", 0, 0, &[0x3c, 0, 0x64])],
        &[],
        &Metadata {
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(&[], 0)],
            ..Default::default()
        },
        "unsupported_capture_initialization",
    );
}

#[test]
fn class_child_early_module_write_and_hidden_register_reads_fail_closed() {
    for (body, expected) in [
        (
            vec![0x62, 1, 0, 0, 0, 0x7c, 0, 0x65],
            "unsupported_module_early_write",
        ),
        (vec![0x60, 0, 0x64], "implicit FunctionObject/NewTarget"),
    ] {
        rejects(
            &[class_root(2, 0), class_method("C", 0, 0, &body)],
            &[],
            &Metadata {
                locals: vec![("C", "C")],
                class_buffers: vec![class_buffer(&[], 0)],
                ..Default::default()
            },
            expected,
        );
    }
}

#[test]
fn class_methods_preserve_dependency_imports_and_nested_closures() {
    let result = recover(
        &[
            class_root(5, 0),
            class_method("C", 0, 0, &[0x65]),
            class_method("factory", 0, 0, &[0x33, 0, 3, 0, 0, 0x64]),
            method("read", 0, 0, &[0x7e, 0, 0xfe, 9, 4, 0, 0x64]),
        ],
        &["value"],
        &Metadata {
            requests: vec!["&dep&1"],
            imports: vec![("source", "value", 0)],
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(&[("factory", 2, 0)], 1)],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.lowered.classes.len(), 1);
    assert_eq!(result.lowered.closures.len(), 1);
    assert_eq!(result.lowered.imports.len(), 1);
    execute(
        &result,
        &[(
            "&dep&1",
            "export let value=7; export function update(){value=29}",
        )],
        r#"
await subject.evaluate(); const f=new ns.C().factory();
assert.equal(f(),7); deps.get('&dep&1').namespace.update(); assert.equal(f(),29);
"#,
    );
}

#[test]
fn class_creation_inside_closure_retains_class_origin_and_scope_boundaries() {
    let mut factory = define_class(3, 0);
    factory.push(0x64);
    // definefunc references method 2; the constructor remains method 1.
    let result = recover(
        &[
            root(&[0x33, 0, 2, 0, 0, 0x7c, 0, 0x65]),
            class_method("C", 0, 0, &[0x65]),
            method("factory", 1, 0, &factory),
        ],
        &[],
        &Metadata {
            locals: vec![("factory", "factory")],
            class_buffers: vec![class_buffer(&[], 0)],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.lowered.classes.len(), 1);
    assert_eq!(result.lowered.closures.len(), 1);
    execute(
        &result,
        &[],
        r#"await subject.evaluate(); const C=ns.factory(), D=ns.factory();
assert.notEqual(C,D); assert.equal(C.name,'C'); assert.ok(new C() instanceof C);
assert.throws(()=>C(),{name:'TypeError'});
"#,
    );
}

#[test]
fn class_function_kinds_and_recursive_expansion_fail_closed() {
    for kind in [2, 3, 4, 5, 6, 7] {
        let mut ctor = class_method("C", 0, 0, &[0x65]);
        ctor.kind = kind;
        rejects(
            &[class_root(2, 0), ctor],
            &[],
            &Metadata {
                locals: vec![("C", "C")],
                class_buffers: vec![class_buffer(&[], 0)],
                ..Default::default()
            },
            "unsupported_class_function_kind",
        );
    }
    let mut code = define_class(2, 0);
    code.push(0x65);
    rejects(
        &[class_root(2, 0), class_method("C", 1, 0, &code)],
        &[],
        &Metadata {
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(&[], 0)],
            ..Default::default()
        },
        "recursive_closure_expansion",
    );
}

#[test]
fn class_heritage_dataflow_distinguishes_hole_from_mixed_join_values() {
    for (other, accepted) in [(0x00, false), (0x70, true)] {
        let mut code = vec![0x60, 4, 0x4f, 7, 0x70, 0x61, 0, 0x4d, 5, other, 0x61, 0];
        code.extend_from_slice(&define_class(2, 0)[3..]);
        code.push(0x64);
        let abc = fixture(
            &[
                method("factory", 1, 1, &code),
                class_method("C", 0, 0, &[0x65]),
            ],
            &[],
            &Metadata {
                class_buffers: vec![class_buffer(&[], 0)],
                ..Default::default()
            },
        );
        let result = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap());
        if accepted {
            let result = result.unwrap();
            let script = format!(
                "const assert=require('node:assert/strict'); {} const A={} (0), B={} (1); assert.ok(new A() instanceof A); assert.ok(new B() instanceof B);",
                result.source, result.lowered.function.name, result.lowered.function.name
            );
            let node = std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into());
            let output = Command::new(node)
                .args(["-e", &script])
                .output()
                .expect("Node is required");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        } else {
            let error = result.err().expect("mixed Hole/value heritage must fail");
            assert!(
                format!("{error:#}").contains("unsupported_class_heritage"),
                "{error:#}"
            );
        }
    }
}

fn derived_root(buffer: u8, length: u8) -> Method<'static> {
    let mut bytes = vec![0x7e, 0, 0x61, 0, 0xfe, 6, 0, 0]; // imported superclass, checked v0
    bytes.extend_from_slice(&define_class(buffer, length)[3..]);
    bytes.extend([0x7c, 0, 0x65]);
    root(&bytes)
}
fn super_sequence(result: u8, receiver: u8, count: u8, start: u8) -> Vec<u8> {
    vec![
        0x32, 0, count, start, 0x61, result, 0x60, receiver, 0xfe, 7, 1, 0x60, result,
    ]
}
fn derived_meta<'a>(buffer: Vec<ClassLiteral<'a>>) -> Metadata<'a> {
    Metadata {
        requests: vec!["&dep&1"],
        imports: vec![("Base", "Base", 0)],
        locals: vec![("C", "C")],
        class_buffers: vec![buffer],
        ..Default::default()
    }
}

#[test]
fn derived_constructor_preserves_arguments_newtarget_and_inheritance() {
    let mut ctor = super_sequence(0, 3, 2, 4);
    ctor.extend([0x60, 2, 0x43, 0, 2, 0, 0, 0x60, 0, 0xfe, 7, 0, 0x64]);
    let result = recover(
        &[derived_root(3, 2), class_method("Child", 1, 2, &ctor)],
        &["target"],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    assert!(result.lowered.classes[0].derived);
    assert!(result.source.contains("super("), "{}", result.source);
    assert!(result.source.contains("new.target"), "{}", result.source);
    execute(
        &result,
        &[(
            "&dep&1",
            "export class Base { constructor(a,b){ this.args=[a,b]; this.baseTarget=new.target; } static marker=42; }",
        )],
        r#"
await subject.evaluate(); const B=deps.get('&dep&1').namespace.Base;
const c=new ns.C(4,9); assert.deepEqual(Array.from(c.args),[4,9]);
assert.equal(c.target,ns.C); assert.equal(c.baseTarget,ns.C);
assert.equal(Object.getPrototypeOf(ns.C),B); assert.equal(Object.getPrototypeOf(ns.C.prototype),B.prototype);
assert.equal(ns.C.marker,42); assert.ok(c instanceof B); assert.ok(c instanceof ns.C);
class Grand extends ns.C {} const g=new Grand(2,3); assert.equal(g.target,Grand); assert.equal(g.baseTarget,Grand);
"#,
    );
}

#[test]
fn derived_constructor_accepts_super_object_result_and_explicit_returns() {
    let mut ctor = super_sequence(0, 3, 0, 0);
    ctor.extend([0xfe, 7, 0, 0x64]);
    let result = recover(
        &[derived_root(2, 0), class_method("C", 1, 0, &ctor)],
        &[],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    execute(
        &result,
        &[(
            "&dep&1",
            "export class Base { constructor(){return {replacement:17}} }",
        )],
        "await subject.evaluate(); assert.equal(new ns.C().replacement,17); assert.equal(new ns.C() instanceof ns.C,false);",
    );
    for (body, assertion) in [
        (
            vec![0x04, 0x64],
            "assert.equal(Object.getPrototypeOf(new ns.C()),vm.runInContext('Object.prototype',context));",
        ),
        (
            vec![0x62, 7, 0, 0, 0, 0x64],
            "assert.throws(()=>new ns.C(),e=>e.name==='TypeError');",
        ),
    ] {
        let result = recover(
            &[derived_root(2, 0), class_method("C", 0, 0, &body)],
            &[],
            &derived_meta(class_buffer(&[], 0)),
        )
        .unwrap();
        execute(
            &result,
            &[("&dep&1", "export class Base {}")],
            &format!("await subject.evaluate(); {assertion}"),
        );
    }
}

#[test]
fn derived_this_checks_preserve_early_and_duplicate_super_effects() {
    let early = vec![0x60, 3, 0xfe, 7, 0, 0x04, 0x64];
    let result = recover(
        &[derived_root(2, 0), class_method("C", 1, 0, &early)],
        &[],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    execute(
        &result,
        &[(
            "&dep&1",
            "export class Base {constructor(){order.push('base')}}",
        )],
        "await subject.evaluate(); assert.throws(()=>new ns.C(),e=>e.name==='ReferenceError'); assert.equal(context.order.length,0);",
    );
    let mut twice = super_sequence(0, 4, 0, 0);
    twice.extend(super_sequence(1, 0, 0, 0));
    twice.push(0x64);
    let result = recover(
        &[derived_root(2, 0), class_method("C", 2, 0, &twice)],
        &[],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    execute(
        &result,
        &[(
            "&dep&1",
            "export class Base {constructor(){order.push('base')}}",
        )],
        "await subject.evaluate(); assert.throws(()=>new ns.C(),e=>e.name==='ReferenceError'); assert.equal(context.order.length,2);",
    );
}

#[test]
fn derived_null_and_invalid_public_heritage_use_native_definition_semantics() {
    for (opcode, check) in [
        (
            0x01,
            "await subject.evaluate(); assert.equal(Object.getPrototypeOf(ns.C.prototype),null); assert.equal(typeof new ns.C(),'object');",
        ),
        (
            0x00,
            "await assert.rejects(subject.evaluate(),e=>e.name==='TypeError');",
        ),
    ] {
        let mut root_code = vec![opcode, 0x61, 0];
        root_code.extend_from_slice(&define_class(2, 0)[3..]);
        root_code.extend([0x7c, 0, 0x65]);
        let result = recover(
            &[root(&root_code), class_method("C", 0, 0, &[0x04, 0x64])],
            &[],
            &Metadata {
                locals: vec![("C", "C")],
                class_buffers: vec![class_buffer(&[], 0)],
                ..Default::default()
            },
        )
        .unwrap();
        execute(&result, &[], check);
    }
}

#[test]
fn super_properties_keep_dynamic_receiver_and_home_object() {
    let mut ctor = super_sequence(0, 3, 0, 0);
    ctor.push(0x64);
    let result = recover(
        &[
            derived_root(5, 0),
            class_method("C", 1, 0, &ctor),
            class_method("read", 0, 0, &[0x6f, 0x46, 0, 4, 0, 0x64]),
            class_method("write", 0, 1, &[0x60, 3, 0xd0, 0, 4, 0, 2, 0x65]),
        ],
        &["value"],
        &derived_meta(class_buffer(
            &[("read", 2, 0), ("write", 3, 1), ("staticRead", 2, 0)],
            2,
        )),
    )
    .unwrap();
    execute(
        &result,
        &[(
            "&dep&1",
            "export class Base {get value(){return this.payload} set value(v){this.payload=v} static get value(){return this.payload}}",
        )],
        r#"
await subject.evaluate(); const c=new ns.C(); c.write(18); assert.equal(c.read(),18);
const other={payload:27}; assert.equal(ns.C.prototype.read.call(other),27); ns.C.prototype.write.call(other,31); assert.equal(other.payload,31);
ns.C.payload=44; assert.equal(ns.C.staticRead(),44); assert.equal(ns.C.staticRead.call(other),31);
Object.setPrototypeOf(ns.C.prototype,{get value(){return this.payload+100},set value(v){this.payload=v+1}});
assert.equal(c.read(),118); c.write(9); assert.equal(c.payload,10);
Object.setPrototypeOf(ns.C,{get value(){return this.payload+200}}); assert.equal(ns.C.staticRead(),244);
Object.setPrototypeOf(ns.C.prototype,null); assert.throws(()=>c.read(),e=>e.name==='TypeError');
"#,
    );
}

#[test]
fn super_computed_primitive_keys_are_supported_and_object_keys_fail_closed() {
    let ctor = vec![0x04, 0x64];
    for (key, accepted) in [(vec![0x62, 0, 0, 0, 0], true), (vec![0x60, 4], false)] {
        let mut body = vec![0x6f, 0x61, 0];
        body.extend(key);
        body.extend([0x39, 0, 0, 0x64]);
        let methods = [
            derived_root(3, 0),
            class_method("C", 0, 0, &ctor),
            class_method("read", 1, 1, &body),
        ];
        let meta = derived_meta(class_buffer(&[("read", 2, 1)], 1));
        if accepted {
            let result = recover(&methods, &[], &meta).unwrap();
            execute(
                &result,
                &[("&dep&1", "export class Base {get 0(){return this.payload}}")],
                "await subject.evaluate(); assert.equal(ns.C.prototype.read.call({payload:37}),37);",
            );
        } else {
            rejects(&methods, &[], &meta, "unsupported_super_key");
        }
    }
    rejects(
        &[
            derived_root(4, 0),
            class_method("C", 0, 0, &ctor),
            class_method("read", 0, 1, &[0x60, 3, 0x46, 0, 3, 0, 0x64]),
        ],
        &["value"],
        &derived_meta(class_buffer(&[("read", 2, 1)], 1)),
        "unsupported_super_receiver",
    );
}

#[test]
fn unsupported_or_malformed_derived_protocols_fail_closed() {
    let valid = super_sequence(0, 3, 0, 0);
    let mut missing = valid.clone();
    missing[8] = 0x00;
    let mut wrong = valid.clone();
    wrong[10] = 0;
    let mut effect = valid.clone();
    effect.splice(6..6, [0x04]);
    let mut stale = valid.clone();
    stale.extend(super_sequence(0, 3, 0, 0));
    let mut alias_argument = super_sequence(0, 3, 1, 3);
    alias_argument.push(0x64);
    let mut out_of_range = super_sequence(0, 3, 2, 4);
    out_of_range.push(0x64);
    for (mut body, expected) in [
        (missing, "unsupported_super_protocol"),
        (wrong, "unsupported_super_protocol"),
        (effect, "unsupported_super_protocol"),
        (stale, "unsupported_super_protocol"),
        (alias_argument, "unsupported_super_protocol"),
        (out_of_range, "super register range out of bounds"),
        (vec![0x65], "unsupported_derived_return"),
        (vec![0x60, 4, 0x64], "unsupported_derived_return"),
        (vec![0x60, 3, 0x64], "unsupported_super_protocol"),
        (vec![0x49, 0, 0, 0, 0x64], "unsupported_super_protocol"),
        (
            vec![0x00, 0x73, 0, 2, 2, 0x64],
            "unsupported_super_protocol",
        ),
        (vec![0x6f, 0xfe, 7, 2, 0x64], "unsupported_super_protocol"),
    ] {
        if body.last() != Some(&0x64) && body.last() != Some(&0x65) {
            body.push(0x64);
        }
        rejects(
            &[derived_root(2, 0), class_method("C", 1, 1, &body)],
            &[],
            &derived_meta(class_buffer(&[], 0)),
            expected,
        );
    }
    // A native super expression cannot appear in an ordinary standalone wrapper.
    let abc = fixture(
        &[method("standalone", 1, 0, &[0x32, 0, 0, 0, 0x64])],
        &[],
        &Metadata::default(),
    );
    let error = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("unsupported_super_context"));
}

#[test]
fn compiler_constructor_guard_preserves_error_subclass_and_throw_identity() {
    for bytes in [
        include_bytes!("fixtures/constructor-guard/o0.abc").as_slice(),
        include_bytes!("fixtures/constructor-guard/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let result =
            module::decompile(&abc, "&constructor_guard&1", &Isa::load().unwrap()).unwrap();
        execute(
            &result,
            &[],
            "await subject.evaluate();const e=new ns.VerifyError('bad');assert.equal(e.name,'VerifyError');assert.equal(e.message,'bad');assert.equal(Object.getPrototypeOf(e),ns.VerifyError.prototype);const token={};assert.throws(()=>new ns.VerifyError({toString(){throw token}}),e=>e===token);",
        );
    }
}

#[test]
fn protected_early_receiver_guard_throws_and_rejects_handler_entry() {
    let body = [0x60, 4, 0xfe, 7, 0, 0x04, 0x64, 0x61, 1, 0x60, 1, 0xfe, 0];
    let mut ctor = class_method("C", 2, 0, &body);
    ctor.tries = vec![(0, 5, 0, 7, 0)];
    let result = recover(
        &[derived_root(2, 0), ctor],
        &[],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    execute(
        &result,
        &[(
            "&dep&1",
            "export class Base {constructor(){order.push('base')}}",
        )],
        "await subject.evaluate();assert.throws(()=>new ns.C(),e=>e.name==='ReferenceError');assert.equal(context.order.length,0);",
    );
    for entry in [(0, 4, 0, 7, 0), (0, 5, 0, 8, 0), (0, 5, 0, 7, 2)] {
        let mut ctor = class_method("C", 2, 0, &body);
        ctor.tries = vec![entry];
        rejects(
            &[derived_root(2, 0), ctor],
            &[],
            &derived_meta(class_buffer(&[], 0)),
            "unsupported_exception_region",
        );
    }
    for target in [9, 11, 13] {
        let mut entered = vec![0x4d, target];
        entered.extend(body);
        let mut ctor = class_method("C", 2, 0, &entered);
        ctor.tries = vec![(2, 5, 0, 9, 0)];
        rejects(
            &[derived_root(2, 0), ctor],
            &[],
            &derived_meta(class_buffer(&[], 0)),
            "unsupported_exception_region",
        );
    }
}

#[test]
fn derived_receiver_guard_accepts_reload_and_local_identity_rethrow() {
    let mut body = super_sequence(0, 4, 0, 0);
    let start = body.len() as u32;
    body.extend([0x60, 0, 0xfe, 7, 0, 0x60, 0, 0x64]);
    let handler = body.len() as u32;
    body.extend([0x61, 1, 0x60, 1, 0xfe, 0]);
    let mut ctor = class_method("C", 2, 0, &body);
    ctor.tries = vec![(start, 5, 0, handler, 0)];
    let result = recover(
        &[derived_root(2, 0), ctor],
        &[],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    execute(
        &result,
        &[(
            "&dep&1",
            "export class Base {constructor(){if(globalThis.fail)throw globalThis.fail;this.ok=9}}",
        )],
        "await subject.evaluate();assert.equal(new ns.C().ok,9);context.fail={token:1};assert.throws(()=>new ns.C(),e=>e===context.fail);delete context.fail;",
    );
    for (save, reload) in [(1, 0), (5, 5)] {
        let mut changed = body.clone();
        changed[handler as usize + 1] = save;
        changed[handler as usize + 3] = reload;
        let mut ctor = class_method("C", 2, 0, &changed);
        ctor.tries = vec![(start, 5, 0, handler, 0)];
        rejects(
            &[derived_root(2, 0), ctor],
            &[],
            &derived_meta(class_buffer(&[], 0)),
            "unsupported_exception_region",
        );
    }
}

#[test]
fn derived_receiver_guard_identity_rethrow_is_normalized_but_user_handlers_rejected() {
    let mut body = super_sequence(0, 3, 0, 0);
    let guard = body.len() as u32;
    body.extend([0xfe, 7, 0, 0x64]);
    let handler = body.len() as u32;
    body.extend([0xfe, 0]);
    let mut ctor = class_method("C", 1, 0, &body);
    ctor.tries = vec![(guard, 3, 0, handler, 2)];
    let result = recover(
        &[derived_root(2, 0), ctor],
        &[],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    execute(
        &result,
        &[("&dep&1", "export class Base { constructor(){this.ok=9} }")],
        "await subject.evaluate(); assert.equal(new ns.C().ok,9);",
    );
    for try_entry in [
        (guard, 2, 0, handler, 2),
        (guard, 3, 1, handler, 2),
        (guard, 4, 0, handler, 2),
        (0, 4, 0, handler, 2),
    ] {
        let mut ctor = class_method("C", 1, 0, &body);
        ctor.tries = vec![try_entry];
        rejects(
            &[derived_root(2, 0), ctor],
            &[],
            &derived_meta(class_buffer(&[], 0)),
            "unsupported_exception_region",
        );
    }
    let mut changed = body.clone();
    changed.truncate(handler as usize);
    changed.push(0x65);
    let mut ctor = class_method("C", 1, 0, &changed);
    ctor.tries = vec![(guard, 3, 0, handler, 1)];
    rejects(
        &[derived_root(2, 0), ctor],
        &[],
        &derived_meta(class_buffer(&[], 0)),
        "unsupported_exception_region",
    );
}

#[test]
fn derived_wide_super_range_and_explicit_receiver_assignment() {
    // Hidden this is assigned after the checked super result, as in unoptimized es2panda.
    let mut body = vec![
        0xfd, 6, 1, 0, 4, 0x61, 0, 0x60, 3, 0xfe, 7, 1, 0x60, 0, 0x61, 3, 0x60, 3, 0xfe, 7, 0, 0x64,
    ];
    let result = recover(
        &[derived_root(2, 1), class_method("C", 1, 1, &body)],
        &[],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    execute(
        &result,
        &[(
            "&dep&1",
            "export class Base {constructor(value){this.value=value}}",
        )],
        "await subject.evaluate(); assert.equal(new ns.C(23).value,23);",
    );
    body[2] = 255;
    body[3] = 255;
    rejects(
        &[derived_root(2, 1), class_method("C", 1, 1, &body)],
        &[],
        &derived_meta(class_buffer(&[], 0)),
        "super register range out of bounds",
    );
}

#[test]
fn derived_single_block_backedge_is_rejected_before_receiver_provenance() {
    let mut body = super_sequence(0, 3, 0, 0);
    let jump_offset = body.len() as i8;
    body.extend([0x4d, (-jump_offset) as u8]);
    rejects(
        &[derived_root(2, 0), class_method("C", 1, 0, &body)],
        &[],
        &derived_meta(class_buffer(&[], 0)),
        "unsupported_derived_control_flow",
    );
}

#[test]
fn catch_binding_captured_by_returned_closure_survives_environment_pop() {
    let mut parent = method(
        "catcher",
        1,
        1,
        &[
            96, 4, 254, 0, 97, 0, 9, 1, 96, 0, 61, 0, 51, 0, 2, 0, 0, 105, 100,
        ],
    );
    parent.tries = vec![(0, 4, 0, 4, 0)];
    let result = recover(
        &[
            root(&[51, 0, 1, 0, 1, 124, 0, 101]),
            parent,
            method("captured", 0, 0, &[60, 0, 100]),
        ],
        &[],
        &exports(&["catcher"]),
    )
    .unwrap();
    assert_eq!(result.lowered.exception_origins.len(), 1);
    execute(
        &result,
        &[],
        r#"
await subject.evaluate(); const token={}; const a=ns.catcher(token), b=ns.catcher(null);
assert.equal(a(),token); assert.equal(b(),null); assert.equal(a(),token);
"#,
    );
}

#[test]
fn throwing_restored_closure_keeps_shared_lexical_mutation_visible_to_catch() {
    let mut parent = method(
        "run",
        2,
        1,
        &[
            9, 1, 98, 1, 0, 0, 0, 61, 0, 51, 0, 2, 0, 0, 97, 0, 96, 0, 41, 0, 100, 97, 0, 60, 0,
            97, 1, 96, 5, 43, 0, 0, 1, 100,
        ],
    );
    parent.tries = vec![(16, 5, 0, 21, 0)];
    let result = recover(
        &[
            root(&[51, 0, 1, 0, 1, 124, 0, 101]),
            parent,
            method("mutate", 0, 0, &[98, 9, 0, 0, 0, 61, 0, 1, 254, 0]),
        ],
        &[],
        &exports(&["run"]),
    )
    .unwrap();
    execute(
        &result,
        &[],
        r#"
await subject.evaluate(); assert.equal(ns.run((e,value)=>{assert.equal(e,null);return value}),9);
assert.equal(ns.run((e,value)=>{assert.equal(e,null);return value}),9);
"#,
    );
}

#[test]
fn module_child_catch_reads_live_local_binding_after_throwing_child_write() {
    let mut caller = method("run", 0, 0, &[51, 0, 2, 0, 0, 41, 0, 100, 125, 0, 100]);
    caller.tries = vec![(5, 3, 0, 8, 0)];
    let result = recover(
        &[
            root(&[98, 1, 0, 0, 0, 124, 0, 51, 0, 1, 0, 0, 124, 1, 101]),
            caller,
            method("mutate", 0, 0, &[98, 9, 0, 0, 0, 124, 0, 1, 254, 0]),
        ],
        &[],
        &exports(&["value", "run"]),
    )
    .unwrap();
    execute(
        &result,
        &[],
        "await subject.evaluate(); assert.equal(ns.value,1); assert.equal(ns.run(),9); assert.equal(ns.value,9);",
    );
}

#[test]
fn module_child_catch_reads_live_import_after_dependency_mutates_and_throws() {
    let mut caller = method(
        "run",
        0,
        0,
        &[126, 0, 254, 9, 2, 0, 41, 0, 100, 126, 1, 254, 9, 2, 0, 100],
    );
    caller.tries = vec![(0, 9, 0, 9, 0)];
    let result = recover(
        &[root(&[51, 0, 1, 0, 0, 124, 0, 101]), caller],
        &["value"],
        &Metadata {
            requests: vec!["&dep&1"],
            imports: vec![("mutate", "mutate", 0), ("value", "value", 0)],
            locals: vec![("run", "run")],
            ..Default::default()
        },
    )
    .unwrap();
    execute(
        &result,
        &[(
            "&dep&1",
            "export let value=1; export function mutate(){value=9;throw null}",
        )],
        "await subject.evaluate(); assert.equal(ns.run(),9);",
    );
}

#[test]
fn ordinary_class_member_catch_uses_native_receiver_and_exception_identity() {
    let mut member = class_method("read", 0, 0, &[73, 0, 3, 0, 100, 100]);
    member.tries = vec![(0, 5, 0, 5, 0)];
    let result = recover(
        &[class_root(4, 0), class_method("Box", 0, 0, &[101]), member],
        &["value"],
        &Metadata {
            locals: vec![("Box", "Box")],
            class_buffers: vec![class_buffer(&[("read", 2, 0)], 1)],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.lowered.exception_origins.len(), 1);
    execute(
        &result,
        &[],
        r#"
await subject.evaluate(); const token={}; const obj=new ns.Box();
Object.defineProperty(obj,'value',{get(){assert.equal(this,obj);throw token}});
assert.equal(obj.read(),token); assert.equal(ns.Box.prototype.read.call({value:7}),7);
"#,
    );
}

#[test]
fn exception_tdz_guard_cannot_move_between_handlers_or_across_observable_register_copies() {
    // Ark loads Hole outside the try and throws only at its guard inside.
    // Reading the corresponding ESM import early would escape that handler.
    for (code, region) in [
        (vec![126, 0, 254, 9, 2, 0, 100, 100], (2, 5, 0, 7, 0)),
        (vec![126, 0, 254, 9, 2, 0, 100, 100], (0, 2, 0, 7, 0)),
        (
            vec![126, 0, 97, 0, 254, 9, 2, 0, 100, 96, 0, 100],
            (0, 9, 0, 9, 0),
        ),
    ] {
        let mut child = method("read", 1, 0, &code);
        child.tries = vec![region];
        rejects(
            &[root(&[51, 0, 1, 0, 0, 124, 0, 101]), child],
            &["value"],
            &Metadata {
                requests: vec!["&dep&1"],
                imports: vec![("value", "value", 0)],
                locals: vec![("read", "read")],
                ..Default::default()
            },
            "unproven_import_tdz",
        );
    }
}

#[test]
fn module_export_declaration_inside_catch_is_rejected() {
    let mut entry = root(&[1, 254, 0, 124, 0, 101]);
    entry.tries = vec![(0, 3, 0, 3, 0)];
    rejects(
        &[entry],
        &[],
        &exports(&["value"]),
        "unsupported_module_export_scope",
    );
}

#[test]
fn derived_guard_normalization_preserves_existing_import_copy_and_guard_recovery() {
    let mut body = super_sequence(0, 4, 0, 0);
    body.extend([0x7e, 0, 0x61, 1, 0xfe, 6, 1, 1, 0x60, 0]);
    let guard = body.len() as u32;
    body.extend([0xfe, 7, 0, 0x64]);
    let handler = body.len() as u32;
    body.extend([0xfe, 0]);
    let mut ctor = class_method("C", 2, 0, &body);
    ctor.tries = vec![(guard, 3, 0, handler, 2)];
    let result = recover(
        &[derived_root(2, 0), ctor],
        &[],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    execute(
        &result,
        &[("&dep&1", "export class Base {constructor(){this.value=7}}")],
        "await subject.evaluate();assert.equal(new ns.C().value,7);",
    );
    assert!(result.lowered.exception_origins.is_empty());
}

#[test]
fn unproven_unprotected_class_creation_is_a_try_extension_barrier() {
    let mut code = vec![96, 4, 41, 0, 77, 4, 77, 14];
    code.extend(define_class(3, 0));
    code[13] = 2;
    code.push(100);
    let mut factory = method("factory", 1, 1, &code);
    factory.tries = vec![(0, 4, 0, 6, 0)];
    rejects(
        &[
            root(&[51, 0, 1, 0, 1, 124, 0, 101]),
            factory,
            class_method("C", 0, 0, &[101]),
        ],
        &[],
        &Metadata {
            locals: vec![("factory", "factory")],
            class_buffers: vec![class_buffer(&[], 0)],
            ..Default::default()
        },
        "source nesting changes dispatch",
    );
}

#[test]
fn context_cli_emits_selected_ir_requirements_without_javascript() {
    let methods = [
        root(&[51, 0, 1, 0, 0, 101]),
        method(
            "factory",
            0,
            0,
            &[9, 1, 0, 61, 0, 98, 1, 0, 0, 0, 30, 0, 51, 0, 2, 0, 0, 100],
        ),
        method("read", 0, 0, &[60, 0, 100]),
    ];
    let bytes = fixture_bytes(&methods, &[], &Metadata::default());
    let directory = std::env::temp_dir().join(format!(
        "abcde-context-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&directory).unwrap();
    let input = directory.join("input.abc");
    let reports = directory.join("reports");
    let output = directory.join("template.json");
    std::fs::write(&input, &bytes).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_abcde"))
        .arg("index-contexts")
        .arg(&input)
        .arg("--out")
        .arg(&reports)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let abc = Abc::parse(bytes).unwrap();
    let contexts = std::fs::read_to_string(reports.join("abc-0/contexts.jsonl")).unwrap();
    let selected = contexts
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|c| c["method"] == abc.methods[2].offset)
        .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_abcde"))
        .arg("context-ir")
        .arg(&input)
        .arg("--context")
        .arg(selected["id"].as_str().unwrap())
        .arg("--out")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(json["standalone_callable"], false);
    assert_eq!(json["required_lexical"].as_array().unwrap().len(), 1);
    assert_eq!(json["output_kind"], "contextual_function_ir_template");
    assert_eq!(json["schema"], 2);
    assert!(json.get("required_imports").is_none());
    assert!(json["imports"].is_array());
    let slot = &json["required_lexical"][0]["binding"];
    let (binding, outer) = json["analysis"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .find(|(_, b)| b["name"] == *slot)
        .unwrap();
    assert_eq!(outer["kind"], "OuterLexical");
    assert_eq!(json["dataflow"]["tracking"][binding], "External");
    assert!(json["dataflow_diagnostic"].is_null());
    assert!(json.get("source").is_none());
    assert!(json.get("function").is_some());
    let bad = directory.join("bad.json");
    let result = Command::new(env!("CARGO_BIN_EXE_abcde"))
        .arg("context-ir")
        .arg(&input)
        .args(["--context", "not-a-context", "--out"])
        .arg(&bad)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!bad.exists());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn module_branches_after_initialization_keep_live_aliases_and_child_writes() {
    for (condition, expected) in [(2, 2), (3, 3)] {
        let result = recover(
            &[
                root(&[
                    98, 1, 0, 0, 0, 124, 0, condition, 79, 11, 98, 2, 0, 0, 0, 124, 0, 77, 9, 98,
                    3, 0, 0, 0, 124, 0, 51, 0, 1, 0, 1, 124, 1, 101,
                ]),
                method("set", 0, 1, &[96, 3, 124, 0, 125, 0, 100]),
            ],
            &[],
            &Metadata {
                locals: vec![("value", "value"), ("value", "alias"), ("set", "set")],
                ..Default::default()
            },
        )
        .unwrap();
        execute(
            &result,
            &[],
            &format!(
                "assert.throws(()=>ns.value,{{name:'ReferenceError'}}); await subject.evaluate(); assert.equal(ns.value,{expected}); assert.equal(ns.alias,{expected}); assert.equal(ns.set(17),17); assert.equal(ns.alias,17);"
            ),
        );
    }
}

#[test]
fn module_first_store_after_branch_join_stays_at_module_scope() {
    for (condition, expected) in [(2, 11), (3, 22)] {
        let result = recover(
            &[root(&[
                condition, 79, 9, 98, 11, 0, 0, 0, 77, 7, 98, 22, 0, 0, 0, 124, 0, 101,
            ])],
            &[],
            &exports(&["value"]),
        )
        .unwrap();
        execute(
            &result,
            &[],
            &format!(
                "assert.throws(()=>ns.value,{{name:'ReferenceError'}}); await subject.evaluate(); assert.equal(ns.value,{expected});"
            ),
        );
        assert_eq!(result.body.iter().filter(|s| matches!(&s.kind, abcde::ir::Stmt::Let { name, .. } if name == "__abc_module_0")).count(), 1);
    }
}

#[test]
fn module_path_dependent_first_stores_loops_and_unreachable_operations_fail_closed() {
    for (code, error) in [
        (
            vec![
                2, 79, 9, 98, 1, 0, 0, 0, 124, 0, 98, 2, 0, 0, 0, 124, 0, 101,
            ],
            "ambiguous_module_initialization",
        ),
        (
            vec![
                2, 79, 11, 98, 1, 0, 0, 0, 124, 0, 77, 9, 98, 2, 0, 0, 0, 124, 0, 101,
            ],
            "multiple_module_initializers",
        ),
        (
            vec![98, 1, 0, 0, 0, 124, 0, 2, 81, 248, 101],
            "ambiguous_module_initialization",
        ),
        (vec![77, 5, 0, 124, 0, 101], "unreachable_"),
    ] {
        rejects(&[root(&code)], &[], &exports(&["value"]), error);
    }
    // All normal completions initialize the export, but the declaration would
    // live inside one branch and cannot supply a native module-scope export.
    rejects(
        &[root(&[
            2, 79, 11, 98, 1, 0, 0, 0, 124, 0, 77, 5, 1, 254, 0, 101,
        ])],
        &[],
        &exports(&["value"]),
        "unsupported_module_export_scope",
    );
}

#[test]
fn module_initializer_early_returns_are_not_silently_removed() {
    rejects(
        &[root(&[2, 79, 3, 101, 101])],
        &[],
        &Metadata::default(),
        "unsupported_module_completion",
    );
    rejects(
        &[root(&[100])],
        &[],
        &Metadata::default(),
        "unsupported_module_completion",
    );
    let result = recover(&[root(&[1, 254, 0])], &[], &Metadata::default()).unwrap();
    execute(
        &result,
        &[],
        "await assert.rejects(subject.evaluate(), e=>e===null);",
    );
}

#[test]
fn module_throwing_rhs_preserves_handler_value_and_join_initializer() {
    // The successful RHS and the exception both reach the one actual first store.
    let mut entry = root(&[126, 0, 254, 9, 1, 0, 41, 0, 77, 4, 97, 0, 124, 0, 101]);
    entry.tries = vec![(6, 2, 0, 10, 0)];
    let result = recover(
        &[entry],
        &["run"],
        &Metadata {
            requests: vec!["&dep&1"],
            imports: vec![("run", "run", 0)],
            locals: vec![("value", "value")],
            ..Default::default()
        },
    )
    .unwrap();
    for (source, assertion) in [
        (
            "export function run(){order.push('run');return 42}",
            "assert.equal(ns.value,42);",
        ),
        (
            "export function run(){order.push('run');throw globalThis.token={}}",
            "assert.equal(ns.value,context.token);",
        ),
    ] {
        execute(
            &result,
            &[("&dep&1", source)],
            &format!(
                "await subject.evaluate(); {assertion} assert.deepEqual(Array.from(context.order),['run']);"
            ),
        );
    }
}

#[test]
fn protected_ordinary_class_uses_native_try_and_compiler_environment_cleanup() {
    // Both runtime cleanup encodings preserve the exception and pop exactly the
    // environment allocated before the protected class-definition interval.
    for handler in [vec![105, 254, 0], vec![97, 0, 105, 96, 0, 254, 0]] {
        let mut bytes = vec![9, 1];
        bytes.extend(define_class(2, 0));
        let end = bytes.len() as u32;
        bytes.extend([77, (2 + handler.len()) as u8]);
        let catch = bytes.len() as u32;
        bytes.extend(handler);
        bytes.extend([105, 124, 0, 101]);
        let mut entry = root(&bytes);
        entry.tries = vec![(2, end - 2, 0, catch, 0)];
        let result = recover(
            &[entry, class_method("C", 0, 0, &[101])],
            &[],
            &Metadata {
                locals: vec![("C", "C")],
                class_buffers: vec![class_buffer(&[], 0)],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.lowered.exception_origins.len(), 1);
        execute(
            &result,
            &[],
            "await subject.evaluate(); assert.equal(new ns.C().constructor,ns.C);",
        );
    }
}

#[test]
fn protected_class_heritage_getters_preserve_exception_identity_and_order() {
    // Load the imported base before allocating the temporary lexical frame.
    let mut bytes = vec![126, 0, 254, 9, 2, 0, 97, 0, 9, 1];
    bytes.extend_from_slice(&define_class(3, 0)[3..]);
    bytes.extend([77, 5, 105, 254, 0, 105, 124, 0, 101]);
    let mut entry = root(&bytes);
    entry.tries = vec![(10, 9, 0, 21, 0)];
    let result = recover(
        &[
            entry,
            class_method(
                "C",
                1,
                0,
                &[0x32, 0, 0, 4, 0x61, 0, 0x60, 3, 0xfe, 7, 1, 0x60, 0, 0x64],
            ),
        ],
        &["Base"],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    for dependency in [
        "globalThis.token={}; export const Base=new Proxy(function(){},{get(t,k,r){order.push(String(k));if(k==='prototype')throw token;return Reflect.get(t,k,r)}});",
        "globalThis.token={}; export const Base=new Proxy(function(){},{get(t,k,r){order.push(String(k));if(k==='prototype')return 42;return Reflect.get(t,k,r)}});",
    ] {
        let identity = if dependency.contains("throw token") {
            "e=>e===context.token"
        } else {
            "{name:'TypeError'}"
        };
        execute(
            &result,
            &[("&dep&1", dependency)],
            &format!(
                "await assert.rejects(subject.evaluate(),{identity}); assert.deepEqual(Array.from(context.order),['prototype']); assert.throws(()=>ns.C,{{name:'ReferenceError'}});"
            ),
        );
    }
}

#[test]
fn module_control_flow_does_not_hide_unsupported_nested_function() {
    let mut child = method("unsupported", 0, 0, &[101]);
    child.kind = 3;
    rejects(
        &[
            root(&[
                2, 79, 9, 98, 11, 0, 0, 0, 77, 7, 98, 22, 0, 0, 0, 124, 0, 51, 0, 1, 0, 0, 101,
            ]),
            child,
        ],
        &[],
        &exports(&["value"]),
        "unsupported_closure_kind",
    );
}

#[test]
fn cli_counts_materialized_modules_with_initializer_branches_and_exception_regions() {
    let mut bytes = vec![2, 79, 9, 98, 1, 0, 0, 0, 77, 7, 98, 2, 0, 0, 0, 9, 1];
    bytes.extend(define_class(2, 0));
    bytes.extend([77, 5, 105, 254, 0, 105, 124, 0, 101]);
    let mut entry = root(&bytes);
    entry.tries = vec![(17, 12, 0, 31, 0)];
    let input = fixture_bytes(
        &[entry, class_method("C", 0, 0, &[101])],
        &[],
        &Metadata {
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(&[], 0)],
            ..Default::default()
        },
    );
    let dir = std::env::temp_dir().join(format!(
        "abcde-module-cfg-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("module.abc");
    std::fs::write(&path, input).unwrap();
    let report = dir.join("report");
    let output = Command::new(env!("CARGO_BIN_EXE_abcde"))
        .arg("scan-modules")
        .arg(&path)
        .arg("--out")
        .arg(&report)
        .arg("--emit-all")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let summary: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report.join("summary.json")).unwrap()).unwrap();
    let counts = &summary["entries"][0]["counts"];
    for key in [
        "emitted",
        "module_files_written",
        "emitted_with_initializer_control_flow",
        "emitted_with_initializer_exception_regions",
    ] {
        assert_eq!(counts[key], 1, "{summary}");
    }
    let rows = std::fs::read_to_string(report.join("abc-0/modules.jsonl")).unwrap();
    let row: serde_json::Value = serde_json::from_str(rows.trim()).unwrap();
    assert_eq!(row["status"], "emitted");
    let source = std::fs::read_to_string(
        report
            .join("abc-0")
            .join(row["source_file"].as_str().unwrap()),
    )
    .unwrap();
    assert!(source.contains("try {"));
    assert!(source.contains("export {"));
    std::fs::remove_dir_all(dir).unwrap();
}

fn define_method(index: u8, length: u8, wide: bool) -> Vec<u8> {
    if wide {
        vec![190, 0, 1, index, 0, length]
    } else {
        vec![52, 0, index, 0, length]
    }
}

#[test]
fn native_method_creation_preserves_callable_shape_in_both_operand_widths() {
    for wide in [false, true] {
        // Build the repeated receiver from the same method ID.
        let mut bytes = vec![];
        for (index, slot, length) in [(1, 0, 3), (2, 1, 1), (1, 2, 3)] {
            bytes.push(4);
            bytes.extend(define_method(index, length, wide));
            bytes.extend([124, slot]);
        }
        bytes.push(101);
        let result = recover(
            &[
                root(&bytes),
                class_method("#record#receiver^0", 0, 0, &[111, 100]),
                class_method("args", 0, 2, &[108, 100]),
            ],
            &[],
            &exports(&["receiver", "args", "again"]),
        )
        .unwrap();
        assert_eq!(result.lowered.closures.len(), 3);
        assert!(
            result
                .lowered
                .closures
                .iter()
                .all(|c| c.creation_opcode == "definemethod")
        );
        assert!(
            serde_json::to_string(&result.lowered.function)
                .unwrap()
                .contains("\"Method\"")
        );
        execute(
            &result,
            &[],
            r#"
await subject.evaluate();
const f=ns.receiver, receiver={f}, other={};
assert.equal(receiver.f(),receiver); assert.equal(f(),undefined);
assert.equal(f.call(other),other); assert.equal(f.call(7),7);
assert.notEqual(f,ns.again); assert.equal(ns.again.call(other),other);
assert.equal(f.name,'receiver'); assert.equal(f.length,3);
assert.equal(ns.args.name,'args'); assert.equal(ns.args.length,1);
assert.deepEqual(Array.from(ns.args(11,23,37)),[11,23,37]);
assert.equal(Object.getPrototypeOf(f),vm.runInContext('Function.prototype',context));
assert.equal(Object.hasOwn(f,'prototype'),false);
assert.throws(()=>new f(),{name:'TypeError'});
assert.throws(()=>Reflect.construct(function(){},[],f),{name:'TypeError'});
for (const [key,value] of [['name','receiver'],['length',3]])
 assert.deepEqual(Object.getOwnPropertyDescriptor(f,key),{value,writable:false,enumerable:false,configurable:true});
"#,
        );
    }
}

#[test]
fn native_methods_share_later_lexical_and_module_updates() {
    let mut bytes = vec![9, 1, 98, 3, 0, 0, 0, 61, 0, 124, 0];
    for (index, length) in [(1, 0), (2, 1)] {
        bytes.push(4);
        bytes.extend(define_method(index, length, false));
        bytes.extend([124, index]);
    }
    bytes.extend([98, 7, 0, 0, 0, 61, 0, 124, 0, 105, 101]);
    let result = recover(
        &[
            root(&bytes),
            class_method("get", 1, 0, &[60, 0, 97, 0, 125, 0, 10, 0, 0, 100]),
            class_method("set", 0, 1, &[96, 3, 61, 0, 124, 0, 100]),
        ],
        &[],
        &exports(&["value", "get", "set"]),
    )
    .unwrap();
    execute(
        &result,
        &[],
        "await subject.evaluate(); assert.equal(ns.get(),14); assert.equal(ns.set(19),19); assert.equal(ns.value,19); assert.equal(ns.get(),38);",
    );
}

#[test]
fn native_method_home_proof_joins_aliases_and_rejects_unknown_inputs() {
    // The object allocated before the branch remains an object on both paths.
    let result = recover(
        &[
            root(&[
                4, 97, 0, 2, 79, 4, 96, 0, 96, 0, 52, 0, 1, 0, 0, 124, 0, 101,
            ]),
            class_method("m", 0, 0, &[101]),
        ],
        &[],
        &exports(&["m"]),
    )
    .unwrap();
    execute(
        &result,
        &[],
        "await subject.evaluate(); assert.equal(ns.m(),undefined);",
    );
    for home in [
        vec![0],
        vec![1],
        vec![98, 1, 0, 0, 0],
        vec![9, 0],
        vec![112],
    ] {
        let mut bytes = home;
        bytes.extend([52, 0, 1, 0, 0, 124, 0, 101]);
        rejects(
            &[root(&bytes), class_method("m", 0, 0, &[101])],
            &[],
            &exports(&["m"]),
            "unsupported_method_home",
        );
    }
    // One predecessor overwrites the object alias with a primitive.
    rejects(
        &[
            root(&[
                4, 97, 0, 2, 79, 5, 0, 97, 0, 96, 0, 52, 0, 1, 0, 0, 124, 0, 101,
            ]),
            class_method("m", 0, 0, &[101]),
        ],
        &[],
        &exports(&["m"]),
        "unsupported_method_home",
    );
}

#[test]
fn native_method_kinds_hidden_protocols_and_unsupported_children_fail_closed() {
    for kind in [1, 2, 3, 5, 6] {
        let mut child = class_method("m", 0, 0, &[101]);
        child.kind = kind;
        rejects(
            &[root(&[4, 52, 0, 1, 0, 0, 124, 0, 101]), child],
            &[],
            &exports(&["m"]),
            "unsupported_closure_kind",
        );
    }
    for (body, error) in [
        (vec![96, 0, 100], "implicit FunctionObject/NewTarget"),
        (vec![96, 1, 100], "implicit FunctionObject/NewTarget"),
        (vec![111, 70, 0, 2, 0, 100], "unsupported_super_context"),
        (vec![60, 0, 100], "unresolved_outer_lexical"),
        (vec![252, 43, 100], "unsupported_instruction"),
        (vec![174, 100], "unsupported_instruction"),
    ] {
        rejects(
            &[
                root(&[4, 52, 0, 1, 0, 0, 124, 0, 101]),
                class_method("m", 0, 0, &body),
            ],
            &["x"],
            &exports(&["m"]),
            error,
        );
    }
    rejects(
        &[
            root(&[4, 52, 0, 1, 0, 0, 124, 0, 101]),
            class_method("m", 0, 0, &[51, 0, 2, 0, 0, 100]),
            method("nested", 0, 0, &[174, 100]),
        ],
        &[],
        &exports(&["m"]),
        "unsupported_instruction",
    );
    rejects(
        &[
            root(&[4, 52, 0, 1, 0, 0, 124, 0, 0, 124, 1, 101]),
            class_method("m", 0, 0, &[0, 124, 1, 101]),
        ],
        &[],
        &exports(&["m", "later"]),
        "unsupported_module_early_write",
    );
    rejects(
        &[
            root(&[9, 1, 4, 52, 0, 1, 0, 0, 124, 0, 101]),
            class_method("m", 0, 0, &[60, 0, 100]),
        ],
        &[],
        &exports(&["m"]),
        "unsupported_capture_initialization",
    );
}

#[test]
fn native_method_protected_creation_cleanup_and_invocation_throw_identity() {
    for saved_exception in [false, true] {
        let mut bytes = vec![9, 0, 4, 52, 0, 3, 0, 1, 42, 0, 4, 105, 100];
        let handler = bytes.len() as u32;
        bytes.extend(if saved_exception {
            vec![97, 0, 105, 96, 0, 254, 0]
        } else {
            vec![105, 254, 0]
        });
        let mut run = method("run", 1, 1, &bytes);
        run.tries = vec![(2, 9, 0, handler, 0)];
        let result = recover(
            &[
                root(&[
                    9, 1, 98, 3, 0, 0, 0, 61, 0, 4, 52, 0, 1, 0, 0, 124, 0, 51, 0, 2, 0, 1, 124, 1,
                    105, 101,
                ]),
                class_method("get", 0, 0, &[60, 0, 100]),
                run,
                class_method("thrower", 0, 1, &[98, 37, 0, 0, 0, 61, 1, 96, 3, 254, 0]),
            ],
            &[],
            &exports(&["get", "run"]),
        )
        .unwrap();
        assert!(result.source.contains("try {"));
        assert!(result.source.contains("catch ("));
        assert_eq!(result.lowered.exception_origins.len(), 1);
        execute(
            &result,
            &[],
            "await subject.evaluate(); assert.equal(ns.get(),3); const token={}; assert.throws(()=>ns.run(token),e=>e===token); assert.equal(ns.get(),37); const token2=Symbol(); assert.throws(()=>ns.run(token2),e=>e===token2);",
        );
    }
}

#[test]
fn native_method_invalid_cross_record_and_unreachable_targets_fail_closed() {
    let methods = [
        root(&[4, 52, 0, 1, 0, 0, 124, 0, 101]),
        class_method("m", 0, 0, &[101]),
    ];
    let mut abc = fixture(&methods, &[], &exports(&["m"]));
    abc.methods[1].class_name = "&other&1".into();
    let error = module::decompile(&abc, RECORD, &Isa::load().unwrap())
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("unsupported_cross_record_closure"));
    rejects(
        &[root(&[4, 52, 0, 1, 0, 0, 124, 0, 101])],
        &["not a method"],
        &exports(&["m"]),
        "invalid_closure_method",
    );
    rejects(
        &[
            root(&[77, 8, 4, 52, 0, 1, 0, 0, 101]),
            class_method("m", 0, 0, &[101]),
        ],
        &[],
        &Metadata::default(),
        "unreachable_lexical_region",
    );
    rejects(
        &[
            root(&[4, 97, 0, 0, 97, 0, 96, 0, 52, 0, 1, 0, 0, 124, 0, 101]),
            class_method("m", 0, 0, &[101]),
        ],
        &[],
        &exports(&["m"]),
        "unsupported_method_home",
    );
}

#[test]
fn native_method_home_proof_preserves_exceptional_prestate() {
    let mut run = method(
        "run",
        1,
        1,
        &[
            4, 97, 0, 96, 4, 41, 0, 97, 0, 100, 96, 0, 52, 0, 2, 0, 0, 100,
        ],
    );
    run.tries = vec![(5, 2, 0, 10, 0)];
    let result = recover(
        &[
            root(&[51, 0, 1, 0, 1, 124, 0, 101]),
            run,
            class_method("m", 0, 0, &[111, 100]),
        ],
        &[],
        &exports(&["run"]),
    )
    .unwrap();
    execute(
        &result,
        &[],
        "await subject.evaluate(); assert.equal(ns.run(()=>42),42); const f=ns.run(()=>{throw 7}); const receiver={}; assert.equal(f.call(receiver),receiver); assert.throws(()=>new f(),{name:'TypeError'});",
    );
    let mut run = method("run", 0, 1, &[96, 3, 41, 0, 100, 52, 0, 2, 0, 0, 100]);
    run.tries = vec![(2, 2, 0, 5, 0)];
    rejects(
        &[
            root(&[51, 0, 1, 0, 1, 124, 0, 101]),
            run,
            class_method("m", 0, 0, &[101]),
        ],
        &[],
        &exports(&["run"]),
        "unsupported_method_home",
    );
}

#[test]
fn native_method_cli_counts_complete_module_files() {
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
    let temp = Temp(std::env::temp_dir().join(format!(
        "abcde-native-method-{}-{unique}",
        std::process::id()
    )));
    std::fs::create_dir(&temp.0).unwrap();
    let path = temp.0.join("subject.abc");
    let output_path = temp.0.join("scan");
    let methods = [
        root(&[4, 52, 0, 1, 0, 0, 124, 0, 101]),
        class_method("m", 0, 0, &[101]),
    ];
    let meta = exports(&["m"]);
    std::fs::write(&path, fixture_bytes(&methods, &[], &meta)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_abcde"))
        .args([
            "scan-modules",
            path.to_str().unwrap(),
            "--out",
            output_path.to_str().unwrap(),
            "--emit-all",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let summary: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_path.join("summary.json")).unwrap()).unwrap();
    let counts = &summary["entries"][0]["counts"];
    for key in [
        "emitted",
        "module_files_written",
        "emitted_with_method_creations",
        "recovered_method_creations",
    ] {
        assert_eq!(counts[key], 1, "{key}");
    }
    let rows = std::fs::read_to_string(output_path.join("abc-0/modules.jsonl")).unwrap();
    assert_eq!(rows.lines().count(), 1);
    let row: serde_json::Value = serde_json::from_str(rows.trim()).unwrap();
    assert_eq!(row["source_file"], "module-0.mjs");
    let source = std::fs::read_to_string(output_path.join("abc-0/module-0.mjs")).unwrap();
    assert_eq!(source, recover(&methods, &[], &meta).unwrap().source);
    let ir: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output_path.join("abc-0/module-0.ir.json")).unwrap())
            .unwrap();
    assert_eq!(ir["closures"][0]["creation_opcode"], "definemethod");
}

#[test]
fn class_self_capture_is_shared_by_constructor_methods_and_nested_closure() {
    let mut bytes = vec![9, 1];
    bytes.extend(define_class(8, 0));
    // Exact identity survives local aliases, including the 16-bit mov form.
    bytes.extend([97, 0, 143, 1, 0, 0, 0, 96, 1, 213]);
    let store = bytes.len() as u32;
    bytes.extend([253, 13, 0, 0, 0, 0, 124, 0, 105, 101]);
    let result = recover(
        &[
            method("func_main_0", 2, 0, &bytes),
            class_method("Self", 0, 0, &[60, 0, 74, 0, 7, 0, 101]),
            class_method("read", 0, 0, &[60, 0, 100]),
            class_method("staticRead", 0, 0, &[60, 0, 100]),
            class_method("nested", 0, 0, &[51, 0, 5, 0, 0, 100]),
            method("inner", 0, 0, &[60, 0, 100]),
            class_method("write", 0, 1, &[96, 3, 61, 0, 101]),
        ],
        &["self"],
        &Metadata {
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(
                &[
                    ("read", 2, 0),
                    ("nested", 4, 0),
                    ("write", 6, 1),
                    ("staticRead", 3, 0),
                ],
                3,
            )],
            ..Default::default()
        },
    )
    .unwrap();
    let origin = &result.lowered.classes[0];
    assert_eq!(origin.self_bindings.len(), 1);
    let binding = &origin.self_bindings[0];
    assert_eq!(binding.owner_method, origin.parent_method);
    assert_eq!(binding.environment_offset, 0);
    assert_eq!(binding.slot, 0);
    assert_eq!(binding.initialization_offset, store);
    execute(
        &result,
        &[],
        r#"
await subject.evaluate(); const C=ns.C, c=new C(), nested=c.nested();
assert.equal(c.self,C); assert.equal(c.read(),C); assert.equal(C.staticRead(),C); assert.equal(nested(),C);
const replacement={}; c.write(replacement);
assert.equal(c.read(),replacement); assert.equal(C.staticRead(),replacement); assert.equal(nested(),replacement);
assert.equal(new C().self,replacement); assert.equal(ns.C,C);
"#,
    );
}

#[test]
fn class_self_capture_has_independent_environments_and_recursive_construction() {
    // Export a factory. Each call allocates a fresh frame before defining C.
    let mut factory = vec![9, 1];
    let mut definition = define_class(4, 0);
    definition[5] = 2; // constructor is method 2
    factory.extend(definition);
    factory.extend([61, 0, 105, 100]);
    let result = recover(
        &[
            root(&[51, 0, 1, 0, 0, 124, 0, 101]),
            method("factory", 1, 0, &factory),
            class_method("C", 0, 0, &[101]),
            class_method("make", 1, 0, &[60, 0, 97, 0, 8, 0, 1, 0, 100]),
        ],
        &[],
        &Metadata {
            locals: vec![("factory", "factory")],
            class_buffers: vec![class_buffer(&[("make", 3, 0)], 1)],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.lowered.classes[0].self_bindings.len(), 1);
    execute(
        &result,
        &[],
        r#"
await subject.evaluate(); const A=ns.factory(), B=ns.factory(); assert.notEqual(A,B);
const a=new A(), b=new B(); assert.ok(a.make().make() instanceof A); assert.ok(b.make() instanceof B);
assert.equal(a.make() instanceof B,false);
"#,
    );
}

#[test]
fn class_self_capture_stops_at_observation_and_control_flow_barriers() {
    for barrier in [
        vec![124, 0],                       // module escape
        vec![97, 0, 41, 0, 96, 0],          // call before publication
        vec![97, 0, 66, 0, 3, 0, 96, 0],    // property access before publication
        vec![77, 2],                        // even a forward branch
        vec![98, 7, 0, 0, 0],               // wrong value
        vec![97, 0, 51, 0, 2, 0, 0, 96, 0], // unrelated creation
        vec![97, 0, 9, 0, 105, 96, 0],      // environment change
        vec![213; 33],                      // bounded local proof
    ] {
        let mut bytes = vec![9, 1];
        bytes.extend(define_class(4, 0));
        bytes.extend(barrier);
        bytes.extend([61, 0, 124, 0, 101]);
        rejects(
            &[
                root(&bytes),
                class_method("C", 0, 0, &[60, 0, 100]),
                method("other", 0, 0, &[101]),
            ],
            &["x"],
            &Metadata {
                locals: vec![("C", "C")],
                class_buffers: vec![class_buffer(&[], 0)],
                ..Default::default()
            },
            "unsupported_capture_initialization",
        );
    }
}

#[test]
fn class_self_capture_does_not_initialize_other_slots_or_ordinary_closures() {
    for (before, body) in [
        (vec![], vec![60, 16, 100]),              // another uninitialized slot
        (vec![51, 0, 2, 0, 0], vec![60, 0, 100]), // ordinary early closure
    ] {
        let mut bytes = vec![9, 2];
        bytes.extend(before);
        bytes.extend(define_class(3, 0));
        bytes.extend([61, 0, 124, 0, 101]);
        rejects(
            &[
                root(&bytes),
                class_method("C", 0, 0, &body),
                method("early", 0, 0, &[60, 0, 100]),
            ],
            &[],
            &Metadata {
                locals: vec![("C", "C")],
                class_buffers: vec![class_buffer(&[], 0)],
                ..Default::default()
            },
            "unsupported_capture_initialization",
        );
    }
}

#[test]
fn class_self_capture_keeps_hole_reset_and_unsupported_body_rejections() {
    for (after, body, expected) in [
        (
            vec![112, 61, 0],
            vec![60, 0, 100],
            "unsupported_capture_initialization",
        ),
        (vec![], vec![0xff], "class_decode_failed"),
    ] {
        let mut bytes = vec![9, 1];
        bytes.extend(define_class(2, 0));
        bytes.extend([61, 0, 124, 0]);
        bytes.extend(after);
        bytes.push(101);
        rejects(
            &[root(&bytes), class_method("C", 0, 0, &body)],
            &[],
            &Metadata {
                locals: vec![("C", "C")],
                class_buffers: vec![class_buffer(&[], 0)],
                ..Default::default()
            },
            expected,
        );
    }
}

#[test]
fn class_self_capture_rejects_alternate_normal_entry_into_publication() {
    let mut bytes = vec![9, 1, 2, 79, 14];
    bytes.extend(define_class(2, 0));
    bytes.extend([61, 0, 124, 0, 101]);
    rejects(
        &[root(&bytes), class_method("C", 0, 0, &[60, 0, 100])],
        &[],
        &Metadata {
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(&[], 0)],
            ..Default::default()
        },
        "unsupported_capture_initialization",
    );
}

#[test]
fn class_self_capture_protected_heritage_commits_only_on_success() {
    let mut bytes = vec![126, 0, 254, 9, 2, 0, 97, 0, 9, 1];
    bytes.extend_from_slice(&define_class(4, 0)[3..]);
    bytes.extend([61, 0, 77, 5, 105, 254, 0, 105, 124, 0, 101]);
    let mut entry = root(&bytes);
    entry.tries = vec![(10, 9, 0, 23, 0)];
    let result = recover(
        &[
            entry,
            class_method(
                "C",
                1,
                0,
                &[
                    50, 0, 0, 0, 97, 0, 96, 3, 254, 7, 1, 96, 0, 60, 0, 67, 0, 3, 0, 0, 96, 0, 100,
                ],
            ),
        ],
        &["Base", "self"],
        &derived_meta(class_buffer(&[], 0)),
    )
    .unwrap();
    assert_eq!(
        result.lowered.classes[0].self_bindings[0].initialization_offset,
        19
    );
    execute(
        &result,
        &[(
            "&dep&1",
            "export class Base {constructor(){order.push('base')}}",
        )],
        "await subject.evaluate(); assert.equal(new ns.C().self,ns.C); assert.deepEqual(Array.from(context.order),['base']);",
    );
    execute(
        &result,
        &[(
            "&dep&1",
            "globalThis.token={}; export const Base=new Proxy(function(){},{get(t,k,r){order.push(String(k));if(k==='prototype')throw token;return Reflect.get(t,k,r)}});",
        )],
        "await assert.rejects(subject.evaluate(),e=>e===context.token); assert.deepEqual(Array.from(context.order),['prototype']); assert.throws(()=>ns.C,{name:'ReferenceError'});",
    );
}

#[test]
fn class_self_capture_cli_counts_origins_and_complete_files() {
    let mut bytes = vec![9, 1];
    bytes.extend(define_class(2, 0));
    bytes.extend([61, 0, 124, 0, 101]);
    let input = fixture_bytes(
        &[root(&bytes), class_method("C", 0, 0, &[60, 0, 100])],
        &[],
        &Metadata {
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(&[], 0)],
            ..Default::default()
        },
    );
    let dir = std::env::temp_dir().join(format!(
        "abcde-class-self-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let abc = dir.join("module.abc");
    std::fs::write(&abc, input).unwrap();
    for command in ["scan-modules", "scan"] {
        if command == "scan" {
            // The standalone method emitter intentionally rejects module stores.
            let mut standalone = vec![9, 1];
            standalone.extend(define_class(2, 0));
            standalone.extend([61, 0, 100]);
            std::fs::write(
                &abc,
                fixture_bytes(
                    &[root(&standalone), class_method("C", 0, 0, &[60, 0, 100])],
                    &[],
                    &Metadata {
                        class_buffers: vec![class_buffer(&[], 0)],
                        ..Default::default()
                    },
                ),
            )
            .unwrap();
        }
        let report = dir.join(command);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_abcde"));
        cmd.arg(command).arg(&abc).arg("--out").arg(&report);
        if command == "scan-modules" {
            cmd.arg("--emit-all");
        }
        let output = cmd.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let summary: serde_json::Value =
            serde_json::from_slice(&std::fs::read(report.join("summary.json")).unwrap()).unwrap();
        let counts = &summary["entries"][0]["counts"];
        assert_eq!(counts["emitted_with_class_self_captures"], 1, "{summary}");
        assert_eq!(counts["recovered_class_self_bindings"], 1, "{summary}");
        if command == "scan-modules" {
            assert_eq!(counts["module_files_written"], 1);
            let rows = std::fs::read_to_string(report.join("abc-0/modules.jsonl")).unwrap();
            let row: serde_json::Value = serde_json::from_str(rows.trim()).unwrap();
            assert_eq!(row["status"], "emitted");
            let source = std::fs::read_to_string(
                report
                    .join("abc-0")
                    .join(row["source_file"].as_str().unwrap()),
            )
            .unwrap();
            assert!(source.contains("export {"));
            let ir: serde_json::Value = serde_json::from_slice(
                &std::fs::read(report.join("abc-0/module-0.ir.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                ir["classes"][0]["self_bindings"][0]["initialization_offset"],
                14
            );
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn class_self_capture_does_not_promote_another_captured_frame() {
    let mut bytes = vec![9, 1, 9, 1];
    bytes.extend(define_class(2, 0));
    bytes.extend([61, 0, 124, 0, 101]);
    rejects(
        &[root(&bytes), class_method("C", 0, 0, &[60, 1, 100])],
        &[],
        &Metadata {
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(&[], 0)],
            ..Default::default()
        },
        "unsupported_capture_initialization",
    );
}

fn async_method<'a>(name: &'a str, args: u32, body: &[u8]) -> Method<'a> {
    let mut bytes = vec![0xae, 0x61, 0];
    bytes.extend_from_slice(body);
    let handler = bytes.len() as u32;
    bytes.extend_from_slice(&[0x61, 1, 0xce, 0, 0x64]);
    let mut m = method(name, 2, args, &bytes);
    m.kind = 4;
    m.tries = vec![(3, handler - 3, 0, handler, 5)];
    m
}

#[test]
fn async_class_members_and_functions_preserve_native_promise_semantics() {
    let result = recover(
        &[
            class_root(8, 0),
            class_method("C", 0, 0, &[0x65]),
            async_method("answer", 0, &[0x03, 0xcd, 0, 0x64]),
            async_method("echo", 1, &[0x60, 5, 0xcd, 0, 0x64]),
            async_method("fail", 1, &[0x60, 5, 0xfe, 0]),
            async_method("empty", 0, &[0x00, 0xcd, 0, 0x64]),
            async_method("get", 0, &[0x49, 0, 7, 0, 0xcd, 0, 0x64]),
        ],
        &["value"],
        &Metadata {
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(
                &[
                    ("answer", 2, 0),
                    ("get", 6, 0),
                    ("echo", 3, 1),
                    ("fail", 4, 1),
                    ("empty", 5, 0),
                ],
                2,
            )],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.lowered.async_origins.len(), 5);
    assert!(
        result
            .lowered
            .async_origins
            .iter()
            .all(|o| o.await_offsets.is_empty())
    );
    execute(
        &result,
        &[],
        r#"
await subject.evaluate();
const C=ns.C, instance=new C();
assert.equal(await instance.answer(),false);
for(const f of [C.prototype.answer,C.prototype.get,C.echo,C.fail,C.empty]) {
  assert.equal(Object.hasOwn(f,'prototype'),false);
  assert.throws(()=>new f(),{name:'TypeError'});
}
assert.equal(C.prototype.answer.name,'answer'); assert.equal(C.prototype.answer.length,0);
assert.equal(C.echo.name,'echo'); assert.equal(C.echo.length,1);
assert.equal(await C.empty(),undefined);
const marker={tag:'rejection'};
let rejected; assert.doesNotThrow(()=>{rejected=C.fail(marker)});
await assert.rejects(rejected,e=>e===marker);
let getter; assert.doesNotThrow(()=>{getter=C.prototype.get.call({get value(){throw marker}})});
await assert.rejects(getter,e=>e===marker);
let calls=0; const promise=C.echo({then(resolve){calls++;resolve(37)}});
assert.equal(calls,0); assert.equal(await promise,37); assert.equal(calls,1);
"#,
    );

    let function = recover(
        &[
            root(&[0x33, 0, 1, 0, 1, 0x7c, 0, 0x65]),
            async_method("echo", 1, &[0x60, 5, 0xcd, 0, 0x64]),
        ],
        &[],
        &exports(&["echo"]),
    )
    .unwrap();
    execute(
        &function,
        &[],
        r#"
await subject.evaluate();
assert.equal(await ns.echo(42),42); assert.equal(ns.echo.name,'echo'); assert.equal(ns.echo.length,1);
assert.equal(Object.hasOwn(ns.echo,'prototype'),false); assert.throws(()=>new ns.echo(),{name:'TypeError'});
"#,
    );
}

#[test]
fn async_protocol_rejects_malformed_carriers_handlers_and_completions() {
    let good = || async_method("f", 0, &[0x03, 0xcd, 0, 0x64]);
    let mut cases = Vec::new();
    let mut m = good();
    m.tries.clear();
    cases.push(m);
    let mut m = good();
    m.code[5] = 1;
    cases.push(m); // wrong resolve carrier
    let mut m = good();
    m.code[10] = 1;
    cases.push(m); // wrong reject carrier
    let mut m = good();
    m.code[8] = 0;
    cases.push(m); // handler overwrites carrier
    let mut m = good();
    m.tries[0].1 = 1;
    cases.push(m); // incomplete wrapper
    let mut m = good();
    m.code[9] = 0xcd;
    cases.push(m); // resolve in reject handler
    cases.push(async_method("f", 0, &[0x60, 0, 0xcd, 0, 0x64])); // escaped carrier
    cases.push(async_method("f", 0, &[0x61, 0, 0x03, 0xcd, 0, 0x64])); // carrier overwrite
    cases.push(async_method("f", 0, &[0xcd, 0, 0x64])); // accumulator carrier leakage
    cases.push(async_method("f", 0, &[0x03, 0x64])); // unresolved return
    cases.push(async_method("f", 0, &[0x03, 0x65])); // unresolved implicit return
    cases.push(async_method("f", 0, &[0x03, 0xcd, 0])); // handler normal entry
    cases.push(async_method("f", 0, &[0x03, 0x4d, 1, 0xcd, 0, 0x64])); // branch into an operand
    cases.push(async_method("f", 0, &[0x03, 0xae, 0xcd, 0, 0x64])); // repeated enter
    cases.push(async_method("f", 0, &[0x03, 0x73, 0, 2, 0, 0xcd, 0, 0x64])); // implicit callrange reads carrier
    for call in [vec![0x73, 0, 2, 0], vec![0xfd, 4, 2, 0, 0]] {
        let mut body = vec![3];
        body.extend(call);
        body.extend([205, 1, 100]);
        let mut m = async_method("f", 0, &body);
        m.code[2] = 1; // carrier v1 is inside range v0..v2, not an explicit operand
        let handler = m.tries[0].3 as usize;
        m.code[handler + 1] = 0;
        m.code[handler + 3] = 1;
        cases.push(m);
    }
    for protocol in [
        vec![0xc4, 0],
        vec![0xc3, 0],
        vec![0xbf],
        vec![0xc0],
        vec![0xb7, 1],
    ] {
        let mut body = vec![3];
        body.extend(protocol);
        body.extend([205, 0, 100]);
        cases.push(async_method("f", 0, &body));
    }
    let mut m = good();
    m.code.insert(9, 3);
    m.tries[0].4 += 1;
    cases.push(m); // handler side effect/value overwrite
    let mut m = good();
    m.tries.push((3, 4, 0, 7, 5));
    cases.push(m); // user catch/multiple wrappers
    let mut m = good();
    m.code.splice(9..9, [96, 0]);
    m.tries[0].4 += 2;
    cases.push(m); // wrong exception reload
    for child in cases {
        rejects(
            &[root(&[0x33, 0, 1, 0, 0, 0x7c, 0, 0x65]), child],
            &[],
            &exports(&["f"]),
            "unsupported_async_protocol",
        );
    }
}

#[test]
fn async_live_import_and_lexical_capture_keep_shared_bindings() {
    let result = recover(
        &[
            root(&[
                9, 1, 98, 10, 0, 0, 0, 61, 0, 51, 0, 1, 0, 0, 124, 0, 98, 20, 0, 0, 0, 61, 0, 101,
            ]),
            async_method(
                "read",
                0,
                &[126, 0, 254, 9, 2, 0, 97, 1, 60, 0, 10, 0, 1, 0xcd, 0, 0x64],
            ),
        ],
        &["value"],
        &Metadata {
            requests: vec!["&dep&1"],
            imports: vec![("value", "value", 0)],
            locals: vec![("read", "read")],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.lowered.async_origins.len(), 1);
    execute(
        &result,
        &[(
            "&dep&1",
            "export let value=1; export function change(){value=9}",
        )],
        r#"
await subject.evaluate();
assert.equal(await ns.read(),21);
deps.get('&dep&1').namespace.change();
assert.equal(await ns.read(),29);
"#,
    );
}

#[test]
fn async_compiler_variants_keep_raw_code_and_original_offsets() {
    let mut child = async_method("f", 1, &[0x60, 5, 0xfe, 0, 0, 0xcd, 0, 0x64]);
    let handler = child.tries[0].3 as usize;
    child.code.splice(handler + 2..handler + 2, [0x60, 1]);
    child.tries[0].4 += 2;
    let abc = fixture(
        &[root(&[0x33, 0, 1, 0, 1, 0x7c, 0, 0x65]), child],
        &[],
        &exports(&["f"]),
    );
    let isa = Isa::load().unwrap();
    let code = abc.methods[1].code.as_ref().unwrap();
    let bytes = code.bytes.read().unwrap();
    let result = module::decompile(&abc, RECORD, &isa).unwrap();
    assert_eq!(code.bytes.read().unwrap(), bytes);
    assert_eq!(code.tries.len(), 1);
    let origin = &result.lowered.async_origins[0];
    assert_eq!(origin.enter_offset, 0);
    assert_eq!(origin.reject_handler, handler as u32);
    assert_eq!(origin.resolve_offsets, vec![8]);
    assert_eq!(
        origin.removed_offsets,
        vec![
            0,
            1,
            8,
            handler as u32,
            handler as u32 + 2,
            handler as u32 + 4,
            handler as u32 + 6
        ]
    );
    execute(
        &result,
        &[],
        "await subject.evaluate(); const e={}; await assert.rejects(ns.f(e),x=>x===e);",
    );
    let standalone = abcde::decompile(&abc, &abc.methods[1], &isa).unwrap();
    assert!(
        standalone.source.starts_with("async function"),
        "{}",
        standalone.source
    );
    assert_eq!(
        standalone.lowered.function.flavor,
        abcde::ir::FunctionFlavor::Async
    );
}

#[test]
fn async_native_definemethod_uses_same_proof() {
    let result = recover(
        &[
            root(&[4, 52, 0, 1, 0, 0, 124, 0, 101]),
            async_method("m", 0, &[3, 205, 0, 100]),
        ],
        &[],
        &exports(&["m"]),
    )
    .unwrap();
    execute(
        &result,
        &[],
        "await subject.evaluate(); assert.equal(await ns.m(),false); assert.equal(Object.hasOwn(ns.m,'prototype'),false); assert.throws(()=>new ns.m(),{name:'TypeError'});",
    );
    rejects(
        &[root(&[4, 52, 0, 1, 0, 0, 124, 0, 101]), {
            let mut m = method("m", 0, 0, &[101]);
            m.kind = 4;
            m
        }],
        &[],
        &exports(&["m"]),
        "unsupported_async_protocol",
    );
}

#[test]
fn async_cli_counts_origins_and_complete_module_files() {
    let input = fixture_bytes(
        &[
            class_root(3, 0),
            class_method("C", 0, 0, &[101]),
            async_method("answer", 0, &[3, 205, 0, 100]),
        ],
        &[],
        &Metadata {
            locals: vec![("C", "C")],
            class_buffers: vec![class_buffer(&[("answer", 2, 0)], 1)],
            ..Default::default()
        },
    );
    let dir = std::env::temp_dir().join(format!(
        "abcde-async-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let abc = dir.join("module.abc");
    std::fs::write(&abc, input).unwrap();
    let ir = dir.join("module.ir.json");
    let source = dir.join("module.mjs");
    let output = Command::new(env!("CARGO_BIN_EXE_abcde"))
        .arg("module")
        .arg(&abc)
        .args(["--record", RECORD, "--out"])
        .arg(&source)
        .arg("--ir")
        .arg(&ir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let sidecar: serde_json::Value = serde_json::from_slice(&std::fs::read(ir).unwrap()).unwrap();
    assert_eq!(sidecar["async_origins"].as_array().unwrap().len(), 1);
    assert_eq!(sidecar["async_origins"][0]["enter_offset"], 0);
    assert_eq!(
        sidecar["async_origins"][0]["await_offsets"],
        serde_json::json!([])
    );
    let report = dir.join("report");
    let output = Command::new(env!("CARGO_BIN_EXE_abcde"))
        .arg("scan-modules")
        .arg(&abc)
        .arg("--out")
        .arg(&report)
        .arg("--emit-all")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let summary: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report.join("summary.json")).unwrap()).unwrap();
    let counts = &summary["entries"][0]["counts"];
    assert_eq!(counts["emitted_with_async"], 1, "{summary}");
    assert_eq!(counts["recovered_async_instances"], 1, "{summary}");
    assert_eq!(counts["recovered_async_awaits"], 0, "{summary}");
    assert_eq!(counts["module_files_written"], 1, "{summary}");
    let sidecar: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report.join("abc-0/module-0.ir.json")).unwrap())
            .unwrap();
    assert_eq!(sidecar["async_origins"].as_array().unwrap().len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn async_proof_rejects_excluded_key_implicit_carrier_reads_before_lowering() {
    let isa = Isa::load().unwrap();
    for excluded_keys in [vec![0xb3, 2, 2, 0], vec![0xfd, 0, 2, 0, 2, 0]] {
        let mut body = vec![3];
        body.extend(excluded_keys);
        body.extend([205, 1, 100]);
        let mut child = async_method("f", 0, &body);
        child.registers = 3;
        child.code[2] = 1; // carrier v1 is internal to keys v0..v2; source object is v2
        let handler = child.tries[0].3 as usize;
        child.code[handler + 1] = 0;
        child.code[handler + 3] = 1;
        let abc = fixture(
            &[root(&[51, 0, 1, 0, 0, 124, 0, 101]), child],
            &[],
            &exports(&["f"]),
        );
        let method = &abc.methods[1];
        let instructions = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let error = abcde::async_recovery::recover(method, &instructions)
            .err()
            .expect("async proof must itself reject the implicit carrier read");
        assert!(
            format!("{error:#}").contains("unproven implicit register range"),
            "{error:#}"
        );
    }
}

#[test]
fn async_root_budget_keeps_analysis_limit_failure_category() {
    let mut body = vec![0xd5; 100_000]; // nop
    body.extend([3, 205, 0, 100]);
    let abc = fixture(
        &[async_method("large", 0, &body)],
        &[],
        &Metadata::default(),
    );
    let error = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
        .err()
        .expect("async instruction proof must be bounded");
    let outer = error.to_string();
    assert!(outer.starts_with("async_analysis_limit:"), "{error:#}");
    assert!(
        outer.contains("root 0x") && outer.contains("method 0x") && outer.contains("entry pc 0x0"),
        "{outer}"
    );
}

fn recover_arkts(
    methods: &[Method<'_>],
    strings: &[&str],
    meta: &Metadata<'_>,
) -> anyhow::Result<DecompiledModule> {
    module::decompile_with_format(
        &fixture(methods, strings, meta),
        RECORD,
        &Isa::load().unwrap(),
        ModuleFormat::ArkTs,
    )
}

#[test]
fn request_phase_tables_are_raw_checked_and_record_attached() {
    use abcde::metadata::RequestPhase::{Eager, Lazy};
    for (flags, phases, expected) in [
        (vec![], None, vec![Eager, Eager]),
        (vec![("moduleRequestPhaseIdx", 0)], None, vec![Eager, Eager]),
        (vec![], Some(vec![0, 0]), vec![Eager, Eager]),
        (vec![], Some(vec![0, 1]), vec![Eager, Lazy]),
    ] {
        let abc = fixture(
            &[root(&[101])],
            &[],
            &Metadata {
                requests: vec!["&dep&1", "&dep&1"],
                flags,
                phases: phases.clone(),
                ..Default::default()
            },
        );
        let attached = abc.module_record(RECORD).unwrap().unwrap();
        assert_eq!(attached.request_phases, Some(expected));
        assert_eq!(attached.phase_table_offset.is_some(), phases.is_some());
        assert_eq!(attached.module_requests.len(), 2);
        let raw = abc.module_record_at(attached.offset).unwrap();
        assert!(raw.request_phases.is_none());
        assert!(
            raw.request_phase(0)
                .unwrap_err()
                .to_string()
                .contains("unattached")
        );
    }
    for (phases, expected) in [
        (vec![2], "unknown_module_request_phase"),
        (vec![], "module_request_phase_count_mismatch"),
    ] {
        rejects(
            &[root(&[101])],
            &[],
            &Metadata {
                requests: vec!["&dep&1"],
                phases: Some(phases),
                ..Default::default()
            },
            expected,
        );
    }
    for offset in [1, u32::MAX] {
        rejects(
            &[root(&[101])],
            &[],
            &Metadata {
                requests: vec!["&dep&1"],
                flags: vec![("moduleRequestPhaseIdx", offset)],
                ..Default::default()
            },
            "invalid_module_request_phase_offset",
        );
    }
    // Put the phase table at the end of an otherwise real serialized ABC so
    // the count is readable but its final phase byte is outside the file.
    let meta = Metadata {
        requests: vec!["&dep&1"],
        phases: Some(vec![1]),
        ..Default::default()
    };
    let original = fixture(&[root(&[101])], &[], &meta);
    let offset = original
        .module_record(RECORD)
        .unwrap()
        .unwrap()
        .phase_table_offset
        .unwrap() as usize;
    let mut bytes = fixture_bytes(&[root(&[101])], &[], &meta);
    bytes.truncate(offset + 4);
    let len = bytes.len() as u32;
    patch(&mut bytes, 16, len);
    patch(&mut bytes, 64, len);
    let abc = Abc::parse(bytes).unwrap();
    assert!(
        format!("{:#}", abc.module_record(RECORD).unwrap_err())
            .contains("truncated_module_request_phases")
    );
}

#[test]
fn all_eager_phase_table_is_byte_identical_and_lazy_dependencies_do_not_block_parent() {
    let mut meta = Metadata {
        requests: vec!["&dep&1"],
        ..Default::default()
    };
    let no_table = recover(&[root(&[101])], &[], &meta).unwrap().source;
    meta.phases = Some(vec![0]);
    assert_eq!(
        recover(&[root(&[101])], &[], &meta).unwrap().source,
        no_table
    );
    assert_eq!(
        recover_arkts(&[root(&[101])], &[], &meta).unwrap().source,
        no_table
    );
    meta.dependency_phases = Some(vec![1]);
    assert_eq!(
        recover(&[root(&[101])], &[], &meta).unwrap().source,
        no_table
    );
    meta.phases = Some(vec![1]);
    rejects(
        &[root(&[101])],
        &[],
        &meta,
        "unsupported_lazy_module_requests",
    );
}

#[test]
fn lazy_reads_use_regular_import_slots_and_remain_live_effectful_ir() {
    use abcde::ir::{Expr, Stmt};
    let meta = Metadata {
        requests: vec!["&dep&1", "&other&1"],
        imports: vec![("unused", "other", 1), ("value", "value", 0)],
        phases: Some(vec![1, 0]),
        ..Default::default()
    };
    for load in [vec![251, 21, 1], vec![251, 22, 1, 0]] {
        let mut code = load.clone();
        code.extend([254, 9, 1, 0, 0]); // TDZ proof, then overwrite the value.
        let second = code.len() as u32;
        code.extend(load);
        code.extend([254, 9, 1, 0, 0, 101]);
        let methods = [root(&code)];
        let result = recover_arkts(&methods, &["value"], &meta).unwrap();
        let reads: Vec<_> = result
            .body
            .iter()
            .filter_map(|s| match &s.kind {
                Stmt::Assign {
                    value: Expr::LazyImportRead { binding },
                    ..
                } => Some((s, binding)),
                _ => None,
            })
            .collect();
        assert_eq!(reads.len(), 2);
        assert_eq!(reads[0].0.offsets, vec![0]);
        assert!(reads[1].0.offsets.contains(&second));
        for (_, binding) in reads {
            assert_eq!(binding.local, "__abc_import_1");
            assert_eq!(binding.module_request_index, 0);
        }
        assert_eq!(result.lowered.import_origins.len(), 2);
        assert!(
            result
                .source
                .contains("import lazy { value as __abc_import_1 } from \"&dep&1\";"),
            "{}",
            result.source
        );
        assert!(!result.source.contains("import \"&dep&1\";"));
        assert!(result.source.contains("import \"&other&1\";"));
        assert_eq!(
            result.source.matches("__abc_acc = __abc_import_1").count(),
            2
        );
        let abc = fixture(&methods, &["value"], &meta);
        let error = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
            .err()
            .unwrap();
        assert!(format!("{error:#}").contains("unsupported_lazy_module_requests"));
    }
}

#[test]
fn lazy_imports_keep_unused_bindings_and_distinct_same_url_phases() {
    let result = recover_arkts(
        &[root(&[101])],
        &[],
        &Metadata {
            requests: vec!["&dep&1", "&dep&1"],
            imports: vec![("eager", "eager", 0), ("lazy", "lazy", 1)],
            phases: Some(vec![0, 1]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.source.matches("import \"&dep&1\";").count(), 1);
    assert!(result.source.contains("import { eager as __abc_import_0 }"));
    assert!(
        result
            .source
            .contains("import lazy { lazy as __abc_import_1 }")
    );
    assert_eq!(result.lowered.imports[0].module_request_index, 0);
    assert_eq!(result.lowered.imports[1].module_request_index, 1);
    assert_eq!(result.format.extension(), "ts");
    assert_eq!(
        result.format.validation(),
        "oxc_projection_ark_imports_unchecked"
    );
}

#[test]
fn lazy_slot_phase_namespace_sendable_and_tdz_mismatches_are_explicit() {
    for (load, phase, expected) in [
        (vec![251, 21, 0], 0, "module_import_phase_mismatch"),
        (vec![126, 0], 1, "module_import_phase_mismatch"),
        (vec![251, 21, 1], 1, "invalid_external_module_slot"),
        (vec![251, 23, 0], 1, "unsupported_instruction"),
        (vec![251, 24, 0, 0], 1, "unsupported_instruction"),
    ] {
        let mut code = load;
        code.extend([254, 9, 1, 0, 101]);
        let error = recover_arkts(
            &[root(&code)],
            &["value"],
            &Metadata {
                requests: vec!["&dep&1"],
                imports: vec![("value", "value", 0)],
                phases: Some(vec![phase]),
                ..Default::default()
            },
        )
        .err()
        .unwrap();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    }
    let meta = Metadata {
        requests: vec!["&dep&1"],
        imports: vec![("value", "value", 0)],
        phases: Some(vec![1]),
        ..Default::default()
    };
    let error = recover_arkts(&[root(&[251, 21, 0, 0, 101])], &[], &meta)
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("unproven_import_tdz"));
    for meta in [
        Metadata {
            namespaces: vec![("ns", 0)],
            ..Default::default()
        },
        Metadata {
            indirect: vec![("value", "value", 0)],
            ..Default::default()
        },
        Metadata {
            stars: vec![0],
            ..Default::default()
        },
    ] {
        let error = recover_arkts(
            &[root(&[101])],
            &[],
            &Metadata {
                requests: vec!["&dep&1"],
                phases: Some(vec![1]),
                ..meta
            },
        )
        .err()
        .unwrap();
        assert!(
            format!("{error:#}").contains("unsupported_lazy_"),
            "{error:#}"
        );
    }
}

#[test]
fn lazy_loads_throw_at_original_pc_and_catches_keep_preload_register_state() {
    let mut child = method(
        "read",
        1,
        0,
        &[
            98, 7, 0, 0, 0, 97, 0, 251, 21, 0, 254, 9, 2, 0, 97, 0, 101, 96, 0, 100,
        ],
    );
    child.tries = vec![(7, 7, 0, 17, 3)];
    let meta = Metadata {
        requests: vec!["&dep&1"],
        imports: vec![("value", "value", 0)],
        phases: Some(vec![1]),
        locals: vec![("read", "read")],
        ..Default::default()
    };
    let methods = [root(&[51, 0, 1, 0, 0, 124, 0, 101]), child];
    let result = recover_arkts(&methods, &["value"], &meta).unwrap();
    assert_eq!(result.lowered.import_origins[0].instruction_offset, 7);
    assert_eq!(
        result.lowered.exception_origins[0].throw_offsets,
        vec![7, 10]
    );
    assert!(result.source.contains("catch"), "{}", result.source);
    assert!(
        result
            .source
            .contains("__abc_acc = __abc_v0;\n\t\treturn __abc_acc;"),
        "{}",
        result.source
    );
    let abc = fixture(&methods, &["value"], &meta);
    let instructions = abc.methods[1]
        .code
        .as_ref()
        .unwrap()
        .decode(&Isa::load().unwrap())
        .unwrap();
    for i in instructions
        .iter()
        .filter(|i| i.name.contains("ldlazymodulevar"))
    {
        assert_eq!(abcde::effects::effect(i), abcde::effects::Effect::MayThrow);
    }
    // Splitting the load and Hole guard across different handlers is not a
    // valid source TDZ timing proof, even though module evaluation itself throws.
    let mut methods = methods;
    methods[1].tries[0].1 = 3;
    let error = recover_arkts(&methods, &["value"], &meta).err().unwrap();
    assert!(
        format!("{error:#}").contains("unproven_import_tdz"),
        "{error:#}"
    );
}

#[test]
fn lazy_async_live_read_preserves_shared_lexical_capture_and_origins() {
    let result = recover_arkts(
        &[
            root(&[
                9, 1, 98, 10, 0, 0, 0, 61, 0, 51, 0, 1, 0, 0, 124, 0, 98, 20, 0, 0, 0, 61, 0, 101,
            ]),
            async_method(
                "read",
                0,
                &[
                    251, 22, 0, 0, 254, 9, 2, 0, 97, 1, 60, 0, 10, 0, 1, 0xcd, 0, 0x64,
                ],
            ),
        ],
        &["value"],
        &Metadata {
            requests: vec!["&dep&1"],
            imports: vec![("value", "value", 0)],
            phases: Some(vec![1]),
            locals: vec![("read", "read")],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.lowered.async_origins.len(), 1);
    assert_eq!(result.lowered.import_origins[0].instruction_offset, 3);
    assert!(!result.lowered.lexical_slots.is_empty());
    assert!(
        result.source.contains("async function"),
        "{}",
        result.source
    );
    assert!(result.source.contains("__abc_lex_"), "{}", result.source);
    let json = serde_json::to_string(&result.body).unwrap();
    assert!(json.contains("LazyImportRead"));
    assert_eq!(
        result.format.validation(),
        "oxc_projection_ark_imports_unchecked"
    );
}

#[test]
fn lazy_cli_explicit_format_labels_ts_output_and_request_phases() {
    let input = fixture_bytes(
        &[root(&[251, 21, 0, 254, 9, 1, 0, 101])],
        &["value"],
        &Metadata {
            requests: vec!["&dep&1"],
            imports: vec![("value", "value", 0)],
            phases: Some(vec![1]),
            ..Default::default()
        },
    );
    let dir = std::env::temp_dir().join(format!(
        "abcde-lazy-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let abc = dir.join("module.abc");
    std::fs::write(&abc, input).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_abcde"))
        .arg("module")
        .arg(&abc)
        .args(["--record", RECORD, "--out"])
        .arg(dir.join("module.ts"))
        .arg("--ir")
        .arg(dir.join("module.ir.json"))
        .args(["--format", "arkts"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let sidecar: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("module.ir.json")).unwrap()).unwrap();
    assert_eq!(sidecar["output_kind"], "recovered_arkts_module");
    assert_eq!(
        sidecar["validation"],
        "oxc_projection_ark_imports_unchecked"
    );
    assert_eq!(
        sidecar["metadata"]["request_phases"],
        serde_json::json!(["Lazy"])
    );
    let report = dir.join("report");
    let output = Command::new(env!("CARGO_BIN_EXE_abcde"))
        .arg("scan-modules")
        .arg(&abc)
        .arg("--out")
        .arg(&report)
        .args(["--emit-all", "--format", "arkts"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(report.join("abc-0/module-0.ts").exists());
    assert!(!report.join("abc-0/module-0.mjs").exists());
    let summary: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report.join("summary.json")).unwrap()).unwrap();
    assert_eq!(
        summary["entries"][0]["counts"]["recovered_lazy_requests"],
        1
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn lazy_o2_tdz_copy_is_allowed_only_when_handler_cannot_observe_it() {
    let metadata = Metadata {
        requests: vec!["&dep&1"],
        imports: vec![("value", "value", 0)],
        phases: Some(vec![1]),
        locals: vec![("read", "read")],
        ..Default::default()
    };
    let root = || root(&[51, 0, 1, 0, 0, 124, 0, 101]);
    let child = |observed: u8| {
        let mut child = method(
            "read",
            2,
            0,
            &[
                0, 251, 21, 0, 97, 1, 254, 9, 2, 0, 96, 1, 100, 97, 0, 96, observed, 100,
            ],
        );
        child.tries = vec![(1, 12, 0, 13, 5)];
        child
    };
    let result = recover_arkts(&[root(), child(0)], &["value"], &metadata).unwrap();
    assert_eq!(
        result.lowered.exception_origins[0].throw_offsets,
        vec![1, 6]
    );
    assert_eq!(result.lowered.import_origins[0].instruction_offset, 1);
    let error = recover_arkts(&[root(), child(1)], &["value"], &metadata)
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("unproven_import_tdz"),
        "{error:#}"
    );
    // A throwing handler operation may unwind the frame, provided its normal
    // continuation never observes the intermediate import-copy register.
    let mut throwing = child(0);
    throwing.code.splice(15..15, [41, 0]);
    throwing.tries[0].4 += 2;
    recover_arkts(&[root(), throwing], &["value"], &metadata).unwrap();
    // The same operation must still be rejected when a subsequent handler can
    // observe that register on the exceptional edge.
    let mut throwing = child(0);
    throwing.code.splice(15..15, [41, 0]);
    throwing.tries[0].4 += 2;
    let outer = throwing.code.len() as u32;
    throwing.code.extend([96, 1, 100]);
    throwing.tries.push((13, outer - 13, 0, outer, 3));
    let error = recover_arkts(&[root(), throwing], &["value"], &metadata)
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("unproven_import_tdz"),
        "{error:#}"
    );
}

#[test]
fn lazy_wide_slot_above_u8_maps_through_regular_import_request_index() {
    let mut imports = vec![("unused", "unused", 0); 260];
    imports.push(("value", "value", 1));
    let metadata = Metadata {
        requests: vec!["&eager&1", "&lazy&1"],
        imports,
        phases: Some(vec![0, 1]),
        ..Default::default()
    };
    let result = recover_arkts(
        &[root(&[251, 22, 4, 1, 254, 9, 1, 0, 101])],
        &["value"],
        &metadata,
    )
    .unwrap();
    assert_eq!(result.lowered.import_origins[0].module_slot, 260);
    assert_eq!(
        result.lowered.import_origins[0].import.module_request_index,
        1
    );
    assert!(
        result
            .source
            .contains("import lazy { value as __abc_import_260 }")
    );
    let error = recover_arkts(
        &[root(&[251, 21, 0, 254, 9, 1, 0, 101])],
        &["value"],
        &Metadata {
            requests: vec!["&eager&1"],
            namespaces: vec![("namespace", 0)],
            ..Default::default()
        },
    )
    .err()
    .unwrap();
    assert!(
        format!("{error:#}").contains("invalid_external_module_slot"),
        "{error:#}"
    );
}

#[test]
fn lazy_declarations_preserve_phase_sensitive_request_order() {
    let result = recover_arkts(
        &[root(&[101])],
        &[],
        &Metadata {
            requests: vec!["&same&1", "&same&1"],
            imports: vec![("lazy", "lazy", 0), ("eager", "eager", 1)],
            phases: Some(vec![1, 0]),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        result.source.find("import lazy").unwrap()
            < result.source.find("import \"&same&1\"").unwrap()
    );
    let error = recover_arkts(
        &[root(&[101])],
        &[],
        &Metadata {
            requests: vec!["&dep&1"],
            phases: Some(vec![1]),
            ..Default::default()
        },
    )
    .err()
    .unwrap();
    assert!(
        format!("{error:#}").contains("unsupported_lazy_request_without_binding"),
        "{error:#}"
    );
}

#[test]
fn module_ir_preserves_lazy_imports_without_choosing_output_dialect() {
    let meta = Metadata {
        requests: vec!["&dep&1"],
        imports: vec![("value", "value", 0)],
        phases: Some(vec![1]),
        ..Default::default()
    };
    let methods = [root(&[251, 21, 0, 254, 9, 1, 0, 101])];
    let abc = fixture(&methods, &["value"], &meta);
    let isa = Isa::load().unwrap();
    let ir = module::recover_module(&abc, RECORD, &isa).unwrap();
    let old = module::decompile_with_format(&abc, RECORD, &isa, ModuleFormat::ArkTs).unwrap();
    assert_eq!(ir.body(), old.body);
    assert!(
        ir.emit(ModuleFormat::EcmaScript)
            .unwrap_err()
            .to_string()
            .contains("unsupported_lazy_module_requests")
    );
    assert!(ir.simplified_source(ModuleFormat::EcmaScript).is_err());
    assert_eq!(
        ir.simplified_source(ModuleFormat::ArkTs).unwrap(),
        old.simplified_source().unwrap()
    );
    assert_eq!(ir.emit(ModuleFormat::ArkTs).unwrap(), old.source);
}
