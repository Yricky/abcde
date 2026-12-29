mod common;
use abcde::{Decompiled, abc::Abc, isa::Isa};
use common::{decompile, execute, fixture};
use std::process::Command;

// A real binary fixture: class fields, method code, and the method/string/literal
// index all go through the production reader before recovery sees them.
enum Lit<'a> {
    String(&'a str),
    Integer(u32),
    Double(f64),
    Bool(bool),
    Null,
    Method,
    Accessor,
}
fn word(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}
fn patch(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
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
fn string(bytes: &mut Vec<u8>, value: &str) -> u32 {
    let offset = bytes.len() as u32;
    assert!(value.is_ascii());
    uleb(bytes, (value.len() as u32 * 2) | 1);
    bytes.extend_from_slice(value.as_bytes());
    bytes.push(0);
    offset
}
fn metadata_fixture(
    code: &[u8],
    literals: &[Lit<'_>],
    requests: &[&str],
    regular: &[(&str, &str, u16)],
    namespaces: &[(&str, u16)],
) -> Abc {
    let mut bytes = vec![0; 112]; // literal buffer at MSL 0, guard string at MSL 1
    bytes[..8].copy_from_slice(b"PANDA\0\0\0");
    bytes[12..16].copy_from_slice(&[13, 0, 1, 0]);
    let class = string(&mut bytes, "L&Fixture&;");
    word(&mut bytes, 0);
    bytes.extend_from_slice(&[0, 2, 1, 0]);
    let mut fields = Vec::new();
    for _ in 0..2 {
        fields.push(bytes.len());
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&[0, 2]); // flags and VALUE tag
        word(&mut bytes, 0);
        bytes.push(0);
    }
    let method = bytes.len();
    bytes.extend_from_slice(&[0; 8]);
    bytes.extend_from_slice(&[0, 1]);
    let code_patch = bytes.len();
    word(&mut bytes, 0);
    bytes.push(0);
    let code_offset = bytes.len() as u32;
    uleb(&mut bytes, 0);
    uleb(&mut bytes, 3);
    uleb(&mut bytes, code.len() as u32);
    uleb(&mut bytes, 0);
    bytes.extend_from_slice(code);
    let method_name = string(&mut bytes, "fixture");
    let guard_name = string(&mut bytes, "binding");
    for (field, name) in fields.iter().zip(["moduleRecordIdx", "isCommonjs"]) {
        let offset = string(&mut bytes, name);
        patch(&mut bytes, field + 4, offset);
    }
    let request_offsets: Vec<_> = requests.iter().map(|s| string(&mut bytes, s)).collect();
    let regular_offsets: Vec<_> = regular
        .iter()
        .map(|(local, imported, request)| {
            (
                string(&mut bytes, local),
                string(&mut bytes, imported),
                *request,
            )
        })
        .collect();
    let namespace_offsets: Vec<_> = namespaces
        .iter()
        .map(|(local, request)| (string(&mut bytes, local), *request))
        .collect();
    let module_offset = bytes.len() as u32;
    word(&mut bytes, 0);
    word(&mut bytes, request_offsets.len() as u32);
    for offset in request_offsets {
        word(&mut bytes, offset);
    }
    word(&mut bytes, regular_offsets.len() as u32);
    for (local, imported, request) in regular_offsets {
        word(&mut bytes, local);
        word(&mut bytes, imported);
        bytes.extend_from_slice(&request.to_le_bytes());
    }
    word(&mut bytes, namespace_offsets.len() as u32);
    for (local, request) in namespace_offsets {
        word(&mut bytes, local);
        bytes.extend_from_slice(&request.to_le_bytes());
    }
    bytes.extend_from_slice(&[0; 12]); // local, indirect, star export counts
    let literal_offset = bytes.len() as u32;
    word(&mut bytes, literals.len() as u32 * 2);
    let mut string_patches = Vec::new();
    for literal in literals {
        match literal {
            Lit::String(value) => {
                bytes.push(5);
                string_patches.push((bytes.len(), *value));
                word(&mut bytes, 0);
            }
            Lit::Integer(value) => {
                bytes.push(2);
                word(&mut bytes, *value);
            }
            Lit::Double(value) => {
                bytes.push(4);
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            Lit::Bool(value) => bytes.extend_from_slice(&[1, u8::from(*value)]),
            Lit::Null => bytes.extend_from_slice(&[255, 0]),
            Lit::Method => {
                bytes.push(6);
                word(&mut bytes, method as u32);
            }
            Lit::Accessor => bytes.extend_from_slice(&[8, 0]),
        }
    }
    for (at, value) in string_patches {
        let offset = string(&mut bytes, value);
        patch(&mut bytes, at, offset);
    }
    let size = bytes.len() as u32;
    for (at, value) in [
        (16, size),
        (28, 1),
        (32, 100),
        (52, 1),
        (56, 60),
        (60, class),
        (64, size),
        (76, 2),
        (80, 104),
        (100, class),
        (104, literal_offset),
        (108, guard_name),
        (method + 4, method_name),
        (code_patch, code_offset),
        (fields[0] + 10, module_offset),
    ] {
        patch(&mut bytes, at, value);
    }
    bytes[44..52].fill(255);
    bytes[84..100].fill(255);
    Abc::parse(bytes).unwrap()
}
fn recover(abc: &Abc) -> anyhow::Result<Decompiled> {
    abcde::decompile(abc, &abc.methods[0], &Isa::load().unwrap())
}
fn rejects(abc: &Abc, reason: &str) {
    let error = recover(abc).err().expect("fixture must fail explicitly");
    assert!(format!("{error:#}").contains(reason), "{error:#}");
}
fn rejects_code(code: &[u8], vregs: u32, args: u32, reason: &str) {
    rejects(
        &Abc::parse(fixture(code, vregs, args, &["binding"], false)).unwrap(),
        reason,
    );
}
fn buffer(code: &[u8], literals: &[Lit<'_>]) -> Abc {
    metadata_fixture(code, literals, &[], &[], &[])
}
fn execute_module(result: &Decompiled, request: &str, dependency: &str, assertions: &str) {
    execute_module_at_link(result, request, dependency, assertions, "");
}
fn execute_module_at_link(
    result: &Decompiled,
    request: &str,
    dependency: &str,
    assertions: &str,
    at_link: &str,
) {
    let assertions = assertions.replace("$FN", &result.lowered.function.name);
    let source = format!(
        "{}\nexport {{ {} as recovered }};\n{}",
        result.source, result.lowered.function.name, assertions
    );
    let script = format!(
        r#"
const vm = require('node:vm');
const assert = require('node:assert/strict');
const context = vm.createContext({{assert}});
const dependency = new vm.SourceTextModule({}, {{context}});
const subject = new vm.SourceTextModule({}, {{context}});
const deadline = setTimeout(() => {{ console.error('module test timed out'); process.exit(1); }}, 2000);
(async () => {{
  await subject.link((specifier) => {{ assert.equal(specifier, {}); return dependency; }});
  {}
  await subject.evaluate({{timeout: 2000}});
}})().then(() => clearTimeout(deadline), error => {{ console.error(error); process.exit(1); }});
"#,
        serde_json::to_string(dependency).unwrap(),
        serde_json::to_string(&source).unwrap(),
        serde_json::to_string(request).unwrap(),
        at_link
    );
    let node = std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into());
    let output = Command::new(&node)
        .args(["--experimental-vm-modules", "-e", &script])
        .output()
        .unwrap_or_else(|error| {
            panic!("Node is required; install it or set ABCDE_NODE ({node:?}): {error}")
        });
    assert!(
        output.status.success(),
        "{}\nSource:\n{}",
        String::from_utf8_lossy(&output.stderr),
        source
    );
}

#[test]
fn array_scalars_preserve_unsigned_integer_negative_zero_and_fresh_allocation() {
    let abc = buffer(
        &[6, 0, 0, 0, 100],
        &[
            Lit::Integer(u32::MAX),
            Lit::Double(-0.0),
            Lit::Null,
            Lit::Bool(true),
            Lit::Bool(false),
            Lit::String("text"),
        ],
    );
    let result = recover(&abc).unwrap();
    assert_eq!(result.lowered.literal_buffers, 1);
    execute(
        &result,
        "const a = $FN(), b = $FN(); assert.notEqual(a,b); assert.deepEqual(a,[4294967295,-0,null,true,false,'text']); a[0]=7; assert.equal(b[0],4294967295); assert.ok(Object.is(b[1],-0));",
    );
}

#[test]
fn object_buffers_use_own_data_properties_and_preserve_key_order() {
    let abc = buffer(
        &[7, 0, 0, 0, 100],
        &[
            Lit::String("z"),
            Lit::Integer(3),
            Lit::String("__proto__"),
            Lit::Null,
            Lit::String("2"),
            Lit::Bool(true),
            Lit::String("a"),
            Lit::Double(-0.0),
            Lit::String("z"),
            Lit::String("last"),
        ],
    );
    let result = recover(&abc).unwrap();
    execute(
        &result,
        "const a=$FN(), b=$FN(); assert.notEqual(a,b); assert.deepEqual(Object.keys(a),['2','z','__proto__','a']); assert.equal(Object.getPrototypeOf(a),Object.prototype); assert.equal(Object.getOwnPropertyDescriptor(a,'__proto__').value,null); assert.equal(a.z,'last'); assert.ok(Object.is(a.a,-0)); a.z=8; assert.equal(b.z,'last');",
    );
}

#[test]
fn ambiguous_object_integer_and_non_scalar_literal_buffers_fail() {
    rejects(
        &buffer(
            &[7, 0, 0, 0, 100],
            &[Lit::String("x"), Lit::Integer(0x8000_0000)],
        ),
        "ambiguous_object_integer",
    );
    for literal in [Lit::Method, Lit::Accessor] {
        rejects(
            &buffer(&[6, 0, 0, 0, 100], &[literal]),
            "unsupported_literal_value",
        );
    }
}

#[test]
fn regular_and_default_imports_resolve_exact_slots_and_stay_live() {
    for (slot, imported) in [(0, "value"), (1, "default")] {
        let abc = metadata_fixture(
            &[126, slot, 254, 9, 1, 0, 100],
            &[],
            &["dep"],
            &[("localValue", "value", 0), ("localDefault", "default", 0)],
            &[],
        );
        let result = recover(&abc).unwrap();
        assert_eq!(result.lowered.imports.len(), 1);
        assert_eq!(
            result.lowered.imports[0].imported.as_deref(),
            Some(imported)
        );
        assert_eq!(result.lowered.imports[0].source, "dep");
        assert_eq!(
            result.lowered.import_origins[0].module_slot,
            u32::from(slot)
        );
        execute_module(
            &result,
            "dep",
            "export let value=7; export {value as default}; export function update(){value=42;}",
            "import {update} from 'dep'; assert.equal($FN(),7); update(); assert.equal($FN(),42);",
        );
    }
}

#[test]
fn namespace_opcode_indexes_requests_and_requires_a_known_same_abc_esm() {
    // Namespace import occupies import slot zero but its request is index one.
    let abc = metadata_fixture(
        &[123, 1, 100],
        &[],
        &["unresolved", "&Fixture&"],
        &[],
        &[("ns", 1)],
    );
    assert!(abc.is_esm_request("&Fixture&").unwrap());
    assert!(!abc.is_esm_request("unresolved").unwrap());
    let result = recover(&abc).unwrap();
    assert_eq!(result.lowered.imports[0].source, "&Fixture&");
    assert_eq!(result.lowered.imports[0].imported, None);
    execute_module(
        &result,
        "&Fixture&",
        "export let value=7; export function update(){value=42;}",
        "const ns=$FN(); assert.equal(ns.value,7); ns.update(); assert.equal($FN().value,42); assert.equal($FN(),ns);",
    );
    let unknown = metadata_fixture(&[123, 0, 100], &[], &["external"], &[], &[("ns", 0)]);
    rejects(&unknown, "unverified_namespace_module");
}

#[test]
fn namespace_entries_cannot_be_loaded_as_external_value_slots() {
    let abc = metadata_fixture(
        &[126, 1, 100],
        &[],
        &["dep"],
        &[("v", "value", 0)],
        &[("ns", 0)],
    );
    rejects(&abc, "invalid_external_module_slot");
}

#[test]
fn lexical_store_load_and_nested_depth_pop_preserve_accumulator() {
    // outer[0] = 23; inner[0] = 8; load outer[0]; pop inner; return ACC.
    let code = [
        9, 1, 98, 23, 0, 0, 0, 61, 0, 9, 1, 98, 8, 0, 0, 0, 61, 0, 60, 1, 105, 100,
    ];
    let result = decompile(&code, 0, 3, &[]);
    assert_eq!(result.lowered.lexical_environments, 2);
    execute(&result, "assert.equal($FN(),23); assert.equal($FN(),23);");
}

#[test]
fn named_environment_uses_name_slot_pairs_as_hints() {
    let abc = buffer(
        &[182, 2, 0, 0, 98, 31, 0, 0, 0, 61, 16, 60, 16, 100],
        &[
            Lit::Integer(1),
            Lit::String("originalName"),
            Lit::Integer(1),
        ],
    );
    let result = recover(&abc).unwrap();
    assert_eq!(result.lowered.lexical_slots.len(), 1);
    assert_eq!(result.lowered.lexical_slots[0].slot, 1);
    assert_eq!(
        result.lowered.lexical_slots[0].name_hint.as_deref(),
        Some("originalName")
    );
    execute(&result, "assert.equal($FN(),31);");
}

#[test]
fn initialized_lexical_branch_join_keeps_path_values() {
    // new env; if (arg0 == false/0) slot=20; else slot=10; return slot.
    let code = [
        9, 1, 96, 3, 79, 11, 98, 10, 0, 0, 0, 61, 0, 77, 9, 98, 20, 0, 0, 0, 61, 0, 60, 0, 100,
    ];
    let result = decompile(&code, 0, 4, &[]);
    execute(
        &result,
        "assert.equal($FN(true),10); assert.equal($FN(false),20);",
    );
}

#[test]
fn potentially_uninitialized_branch_join_and_initial_hole_guard_fail() {
    let code = [
        9, 1, 96, 3, 79, 9, 98, 10, 0, 0, 0, 61, 0, 60, 0, 254, 9, 0, 0, 100,
    ];
    rejects_code(&code, 0, 4, "unresolved_tdz_check");
    rejects_code(
        &[9, 1, 60, 0, 254, 9, 0, 0, 100],
        0,
        3,
        "unresolved_tdz_check",
    );
}

#[test]
fn initialized_hole_guard_is_removed_without_changing_value() {
    let code = [9, 1, 98, 17, 0, 0, 0, 61, 0, 60, 0, 254, 9, 0, 0, 100];
    let result = decompile(&code, 0, 3, &["binding"]);
    execute(&result, "assert.equal($FN(),17);");
}

#[test]
fn internal_environment_values_and_implicit_range_reads_fail() {
    rejects_code(&[9, 1, 100], 0, 3, "unsupported_internal_value");
    rejects_code(
        &[9, 1, 97, 0, 98, 1, 0, 0, 0, 10, 0, 0, 100],
        1,
        3,
        "unsupported_internal_value",
    );
    // v1 contains the environment; range starts at ordinary v0, but reads v1 too.
    rejects_code(
        &[9, 1, 97, 1, 96, 5, 115, 0, 2, 0, 100],
        2,
        4,
        "unsupported_internal_value",
    );
}

#[test]
fn loop_reentering_lexical_allocation_after_pop_uses_current_iteration_value() {
    // v0=arg0; each iteration allocates, writes and reads a slot, pops, decrements.
    let code = [
        96, 4, 97, 0, 96, 0, 79, 17, 9, 1, 96, 0, 61, 0, 60, 0, 105, 34, 0, 97, 0, 77, 239, 96, 0,
        100,
    ];
    let result = decompile(&code, 1, 4, &[]);
    assert!(result.lowered.state_machine);
    execute(
        &result,
        "assert.equal($FN(0),0); assert.equal($FN(1),0); assert.equal($FN(12),0);",
    );
}

#[test]
fn allocation_reset_does_not_reuse_previous_iteration_initialization() {
    // Iteration one initializes its slot. The second allocation must start Hole.
    let code = [
        96, 4, 97, 0, 9, 1, 96, 0, 79, 9, 98, 5, 0, 0, 0, 61, 0, 60, 0, 254, 9, 0, 0, 105, 98, 0,
        0, 0, 0, 97, 0, 77, 229,
    ];
    rejects_code(&code, 1, 4, "unresolved_tdz_check");
}

#[test]
fn unresolved_outer_capture_and_invalid_closure_target_remain_explicit_failures() {
    rejects_code(&[60, 0, 100], 0, 3, "unresolved_outer_lexical");
    rejects_code(&[9, 1, 60, 1, 100], 0, 3, "unresolved_outer_lexical");
    rejects_code(&[9, 1, 51, 0, 0, 0, 0, 100], 0, 3, "invalid_closure_method");
}

#[test]
fn overwritten_import_read_preserves_tdz_before_dependency_evaluation() {
    let abc = metadata_fixture(
        &[126, 0, 254, 9, 1, 0, 98, 9, 0, 0, 0, 100],
        &[],
        &["dep"],
        &[("local", "value", 0)],
        &[],
    );
    let result = recover(&abc).unwrap();
    execute_module_at_link(
        &result,
        "dep",
        "export let value=7;",
        "assert.equal($FN(),9);",
        "vm.runInContext(\"assert.throws(() => recovered(), {name: 'ReferenceError'})\", Object.assign(context, {recovered: subject.namespace.recovered}), {timeout: 2000});",
    );
}

#[test]
fn external_imports_require_tdz_check_before_observable_operations() {
    for code in [vec![126, 0, 100], vec![126, 0, 41, 0, 254, 9, 1, 0, 100]] {
        let abc = metadata_fixture(&code, &[], &["dep"], &[("local", "value", 0)], &[]);
        rejects(&abc, "unproven_import_tdz");
    }
}

#[test]
fn buffered_accessor_is_an_empty_descriptor_before_any_install() {
    let abc = buffer(
        &[7, 0, 0, 0, 100],
        &[
            Lit::String("z"),
            Lit::Accessor,
            Lit::String("b"),
            Lit::Null,
            Lit::String("__proto__"),
            Lit::Accessor,
        ],
    );
    execute(
        &recover(&abc).unwrap(),
        r#"
const a = $FN();
assert.deepEqual(Object.keys(a), ['z', 'b', '__proto__']);
assert.equal(Object.getPrototypeOf(a), Object.prototype);
for (const k of ['z','__proto__']) {
  assert.deepEqual(Object.getOwnPropertyDescriptor(a,k),
    {get:undefined,set:undefined,enumerable:true,configurable:true});
  assert.equal(Reflect.set(a,k,1),false);
}
"#,
    );
}
