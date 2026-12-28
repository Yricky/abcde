//! Executable closure fixtures with serialized method IDs and function-kind metadata.
#[allow(dead_code)]
mod common;
use abcde::{Decompiled, abc::Abc, isa::Isa};
use common::execute;
use std::process::Command;

struct Method<'a> {
    name: &'a str,
    kind: u8,
    registers: u32,
    args: u32,
    code: Vec<u8>,
}
fn method<'a>(name: &'a str, kind: u8, registers: u32, args: u32, code: &[u8]) -> Method<'a> {
    Method {
        name,
        kind,
        registers,
        args,
        code: code.to_vec(),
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
fn string(bytes: &mut Vec<u8>, value: &str) -> u32 {
    assert!(value.is_ascii());
    let offset = bytes.len() as u32;
    uleb(bytes, (value.len() as u32) << 1);
    bytes.extend_from_slice(value.as_bytes());
    bytes.push(0);
    offset
}
fn patch(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
/// Methods precede strings in the shared MSL index, so bytecode IDs are method indices.
fn fixture(methods: &[Method<'_>], strings: &[&str]) -> Abc {
    fixture_with_module(methods, strings, false)
}
fn fixture_with_module(methods: &[Method<'_>], strings: &[&str], module: bool) -> Abc {
    let count = methods.len() + strings.len();
    let mut bytes = vec![0; 104 + count * 4];
    bytes[..8].copy_from_slice(b"PANDA\0\0\0");
    bytes[12..16].copy_from_slice(&[13, 0, 1, 0]);
    let class = string(&mut bytes, "LClosureFixture;");
    bytes.extend_from_slice(&0u32.to_le_bytes());
    uleb(&mut bytes, 0); // class flags
    uleb(&mut bytes, if module { 2 } else { 0 }); // fields
    uleb(&mut bytes, methods.len() as u32);
    bytes.push(0); // end class tags
    let mut fields = Vec::new();
    if module {
        for _ in 0..2 {
            fields.push(bytes.len());
            bytes.extend_from_slice(&[0; 8]);
            bytes.extend_from_slice(&[0, 2]); // flags, VALUE tag
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.push(0);
        }
    }
    let mut headers = Vec::new();
    for (index, method) in methods.iter().enumerate() {
        let offset = bytes.len();
        patch(&mut bytes, 104 + index * 4, offset as u32);
        bytes.extend_from_slice(&[0; 8]); // declaring class, prototype, name offset
        uleb(&mut bytes, u32::from(method.kind) << 8);
        bytes.push(1); // code tag
        let code_pointer = bytes.len();
        bytes.extend_from_slice(&[0; 4]);
        bytes.push(0);
        headers.push((offset, code_pointer));
    }
    for (method, &(offset, code_pointer)) in methods.iter().zip(&headers) {
        let code_offset = bytes.len() as u32;
        patch(&mut bytes, code_pointer, code_offset);
        uleb(&mut bytes, method.registers);
        uleb(&mut bytes, method.args + 3); // FunctionObject, NewTarget, This
        uleb(&mut bytes, method.code.len() as u32);
        uleb(&mut bytes, 0); // exception regions
        bytes.extend_from_slice(&method.code);
        let name = string(&mut bytes, method.name);
        patch(&mut bytes, offset + 4, name);
    }
    for (index, value) in strings.iter().enumerate() {
        let offset = string(&mut bytes, value);
        patch(&mut bytes, 104 + (methods.len() + index) * 4, offset);
    }
    if module {
        for (field, name) in fields.iter().zip(["moduleRecordIdx", "isCommonjs"]) {
            let offset = string(&mut bytes, name);
            patch(&mut bytes, field + 4, offset);
        }
        let request = string(&mut bytes, "dep");
        let local = string(&mut bytes, "localValue");
        let imported = string(&mut bytes, "value");
        let module_offset = bytes.len() as u32;
        // Module header, one request, one regular import; no namespaces or exports.
        for word in [0, 1, request, 1, local, imported] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&0u16.to_le_bytes()); // request index for regular import
        bytes.extend_from_slice(&[0; 16]); // namespace/local/indirect/star counts
        patch(&mut bytes, fields[0] + 10, module_offset);
    }
    // Tiny synthetic records need padding to remain within the parser allocation budget.
    bytes.resize(bytes.len() + methods.len() * 128, 0);
    let size = bytes.len() as u32;
    for (offset, value) in [
        (16, size),
        (28, 1),
        (32, 100),
        (52, 1),
        (56, 60),
        (60, class),
        (64, size),
        (76, count as u32),
        (80, 104),
        (100, class),
    ] {
        patch(&mut bytes, offset, value);
    }
    bytes[44..52].fill(0xff);
    bytes[84..100].fill(0xff);
    Abc::parse(bytes).unwrap()
}
fn recover(methods: &[Method<'_>], strings: &[&str]) -> anyhow::Result<Decompiled> {
    let abc = fixture(methods, strings);
    abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
}
fn rejects(methods: &[Method<'_>], expected: &str) {
    let error = recover(methods, &[])
        .err()
        .expect("closure must be rejected");
    assert!(
        format!("{error:#}").contains(expected),
        "expected {expected}: {error:#}"
    );
}

#[test]
fn parent_updates_remain_live_and_capture_survives_pop() {
    // Initialize slot, create getter, update the slot, pop its frame, return getter.
    let result = recover(
        &[
            method(
                "parent",
                1,
                1,
                0,
                &[
                    9, 1, 98, 10, 0, 0, 0, 61, 0, 51, 0, 1, 0, 0, 97, 0, 98, 23, 0, 0, 0, 61, 0,
                    105, 96, 0, 100,
                ],
            ),
            method("#record#getter^0", 1, 0, 0, &[60, 0, 100]),
        ],
        &[],
    )
    .unwrap();
    assert_eq!(result.lowered.closures.len(), 1);
    execute(
        &result,
        "const f=$FN(); assert.equal(f(),23); assert.equal(f.name,'getter');",
    );
}

#[test]
fn siblings_share_mutation_but_parent_invocations_are_independent() {
    // Return [getter, setter]; both close over the same slot initialized from arg0.
    let result = recover(
        &[
            method(
                "parent",
                1,
                1,
                1,
                &[
                    9, 1, 96, 4, 61, 0, 5, 0, 97, 0, 51, 0, 1, 0, 0, 59, 0, 0, 0, 0, 51, 0, 2, 0,
                    1, 59, 0, 0, 1, 0, 96, 0, 100,
                ],
            ),
            method("get", 1, 0, 0, &[60, 0, 100]),
            method("set", 1, 0, 1, &[96, 3, 61, 0, 60, 0, 100]),
        ],
        &[],
    )
    .unwrap();
    execute(
        &result,
        "const a=$FN(3), b=$FN(8); assert.equal(a[0](),3); \
        assert.equal(a[1](14),14); assert.equal(a[0](),14); assert.equal(b[0](),8); \
        b[1](19); assert.equal(b[0](),19); assert.equal(a[0](),14);",
    );
}

#[test]
fn child_store_is_visible_to_parent_after_call() {
    let result = recover(
        &[
            method(
                "parent",
                1,
                0,
                0,
                &[
                    9, 1, 98, 2, 0, 0, 0, 61, 0, 51, 0, 1, 0, 0, 41, 0, 60, 0, 100,
                ],
            ),
            method("write", 1, 0, 0, &[98, 37, 0, 0, 0, 61, 0, 100]),
        ],
        &[],
    )
    .unwrap();
    execute(&result, "assert.equal($FN(),37);");
}

#[test]
fn nested_depth_keeps_owner_and_allocation_bindings_distinct() {
    // Both parent and middle allocate at offset zero; leaf adds depth 0 and depth 1.
    let result = recover(
        &[
            method(
                "parent",
                1,
                0,
                0,
                &[9, 1, 98, 10, 0, 0, 0, 61, 0, 51, 0, 1, 0, 0, 100],
            ),
            method(
                "middle",
                1,
                0,
                0,
                &[9, 1, 98, 20, 0, 0, 0, 61, 0, 51, 0, 2, 0, 0, 100],
            ),
            method("leaf", 1, 1, 0, &[60, 1, 97, 0, 60, 0, 10, 0, 0, 100]),
        ],
        &[],
    )
    .unwrap();
    assert_eq!(result.lowered.closures.len(), 2);
    execute(&result, "assert.equal($FN()()(),30);");
}

#[test]
fn normal_function_preserves_dynamic_this_construction_name_and_length() {
    let result = recover(
        &[
            method("parent", 1, 0, 0, &[51, 0, 1, 0, 4, 100]),
            // String ID 2 follows the two methods in the MSL table.
            method(
                "#scope#nested#Widget^record",
                1,
                0,
                1,
                &[96, 3, 74, 0, 2, 0, 111, 100],
            ),
        ],
        &["value"],
    )
    .unwrap();
    execute(
        &result,
        "const C=$FN(), receiver={}; assert.equal(C.name,'Widget'); \
        assert.equal(C.length,4); assert.equal(C.call(receiver,9),receiver); \
        assert.equal(receiver.value,9); const instance=new C(12); \
        assert.equal(instance.value,12); assert.ok(instance instanceof C); \
        for(const key of ['name','length']) { const d=Object.getOwnPropertyDescriptor(C,key); \
        assert.equal(d.writable,false); assert.equal(d.enumerable,false); assert.equal(d.configurable,true); }",
    );
}

#[test]
fn anonymous_arrow_has_explicit_length_and_is_not_constructable() {
    let result = recover(
        &[
            method("parent", 1, 0, 0, &[51, 0, 1, 0, 7, 100]),
            method("#scope#^record", 2, 0, 1, &[96, 3, 100]),
        ],
        &[],
    )
    .unwrap();
    execute(
        &result,
        "const f=$FN(); assert.equal(f.name,''); assert.equal(f.length,7); \
        assert.equal(f(42),42); assert.equal(Object.hasOwn(f,'prototype'),false); \
        assert.throws(()=>new f(),{name:'TypeError'});",
    );
}

#[test]
fn dead_hidden_register_copies_do_not_prevent_closure_recovery() {
    for kind in [1, 2] {
        let result = recover(
            &[
                method("parent", 1, 0, 0, &[51, 0, 1, 0, 0, 100]),
                // Three unused mov destinations receive FunctionObject, NewTarget, This.
                method(
                    "child",
                    kind,
                    3,
                    0,
                    &[69, 0, 3, 69, 1, 4, 69, 2, 5, 98, 6, 0, 0, 0, 100],
                ),
            ],
            &[],
        )
        .unwrap();
        execute(&result, "assert.equal($FN()(),6);");
    }
}

#[test]
fn unguarded_deferred_initialization_and_hole_resets_are_rejected() {
    for code in [
        vec![
            9, 1, 51, 0, 1, 0, 0, 97, 0, 98, 5, 0, 0, 0, 61, 0, 96, 0, 100,
        ],
        vec![
            9, 1, 98, 5, 0, 0, 0, 61, 0, 51, 0, 1, 0, 0, 97, 0, 112, 61, 0, 96, 0, 100,
        ],
        vec![9, 1, 112, 61, 0, 98, 5, 0, 0, 0, 61, 0, 51, 0, 1, 0, 0, 100],
    ] {
        rejects(
            &[
                method("parent", 1, 1, 0, &code),
                method("read", 1, 0, 0, &[60, 0, 100]),
            ],
            "unsupported_capture_initialization",
        );
    }
}

#[test]
fn repeatedly_allocated_captured_environment_is_rejected() {
    // Finite loop: allocate and capture, pop, decrement, then revisit the allocation.
    let code = [
        96, 4, 97, 0, 96, 0, 79, 22, 9, 1, 96, 0, 61, 0, 51, 0, 1, 0, 0, 105, 96, 0, 34, 0, 97, 0,
        77, 234, 96, 0, 100,
    ];
    rejects(
        &[
            method("parent", 1, 1, 1, &code),
            method("read", 1, 0, 0, &[60, 0, 100]),
        ],
        "unsupported_loop_capture",
    );
}

#[test]
fn recursive_expansion_and_expansion_depth_are_rejected() {
    rejects(
        &[method("self", 1, 0, 0, &[51, 0, 0, 0, 0, 100])],
        "recursive_closure_expansion",
    );
    let mut methods = Vec::new();
    for index in 0..17u8 {
        let code = if index == 16 {
            vec![101]
        } else {
            vec![51, 0, index + 1, 0, 0, 100]
        };
        methods.push(method("nested", 1, 0, 0, &code));
    }
    rejects(&methods, "closure_expansion_limit");
    // Decode a large child, then reject it before lowering/AST processing.
    let mut oversized_child = vec![213; 100_001]; // nop
    oversized_child.push(101); // returnundefined
    rejects(
        &[
            method("parent", 1, 0, 0, &[51, 0, 1, 0, 0, 100]),
            method("child", 1, 0, 0, &oversized_child),
        ],
        "closure_expansion_limit: nested instruction budget exceeded",
    );
    // Repeated sites for a single method still have an independent budget.
    let mut fanout = Vec::new();
    for _ in 0..128 {
        fanout.extend_from_slice(&[51, 0, 1, 0, 0]);
    }
    fanout.push(100);
    rejects(
        &[
            method("parent", 1, 0, 0, &fanout),
            method("child", 1, 0, 0, &[101]),
        ],
        "closure_expansion_limit",
    );
}

#[test]
fn unsupported_kind_hidden_arrow_values_and_unknown_outer_fail_explicitly() {
    rejects(
        &[
            method("parent", 1, 0, 0, &[51, 0, 1, 0, 0, 100]),
            method("async", 3, 0, 0, &[101]),
        ],
        "unsupported_closure_kind",
    );
    for code in [
        vec![111, 100],
        vec![108, 100],
        vec![96, 0, 100],
        vec![96, 1, 100],
        vec![96, 2, 100],
        vec![69, 0, 3, 96, 0, 100],
    ] {
        let registers = u32::from(code.first() == Some(&69));
        rejects(
            &[
                method("parent", 1, 0, 0, &[51, 0, 1, 0, 0, 100]),
                method("arrow", 2, registers, 0, &code),
            ],
            "unsupported_arrow_implicit",
        );
    }
    rejects(
        &[
            method("parent", 1, 0, 0, &[51, 0, 1, 0, 0, 100]),
            method("outer", 1, 0, 0, &[60, 0, 100]),
        ],
        "unresolved_outer_lexical",
    );
}

#[test]
fn nested_global_lookup_cannot_be_shadowed_by_enclosing_wrapper() {
    let methods = [
        method("parent", 1, 0, 0, &[51, 0, 1, 0, 0, 100]),
        method("child", 1, 0, 0, &[63, 0, 2, 0, 100]),
    ];
    // Keep the MSL table shape identical so the computed root method offset is stable.
    let first = fixture(&methods, &["placeholder"]);
    let root_name = abcde::lower::function_name(&first.methods[0]);
    let abc = fixture(&methods, &[&root_name]);
    assert_eq!(abcde::lower::function_name(&abc.methods[0]), root_name);
    let error = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
        .err()
        .expect("enclosing wrapper must not capture a global read");
    assert!(
        format!("{error:#}").contains("collides with enclosing method wrapper"),
        "{error:#}"
    );
}

fn execute_imported_closure(result: &Decompiled, parent_reads_import: bool) {
    let source = format!(
        "{}\nexport {{ {} as recovered }};",
        result.source, result.lowered.function.name
    );
    let before_evaluation = if parent_reads_import {
        "assert.throws(() => recovered(), {name: 'ReferenceError'});"
    } else {
        "globalThis.early = recovered(); assert.throws(() => early(), {name: 'ReferenceError'});"
    };
    let after_evaluation = if parent_reads_import {
        ""
    } else {
        "assert.equal(early(), 42);"
    };
    let script = format!(
        r#"
const vm = require('node:vm');
const assert = require('node:assert/strict');
const context = vm.createContext({{assert}});
const dependency = new vm.SourceTextModule(
    'export let value=7; export function update() {{ value=42; }}', {{context}});
const subject = new vm.SourceTextModule({}, {{context}});
const deadline = setTimeout(() => {{ console.error('module test timed out'); process.exit(1); }}, 2000);
(async () => {{
    await subject.link(specifier => {{ assert.equal(specifier,'dep'); return dependency; }});
    context.recovered = subject.namespace.recovered;
    vm.runInContext({}, context, {{timeout:2000}});
    await subject.evaluate({{timeout:2000}});
    vm.runInContext('globalThis.getter = recovered(); assert.equal(getter(),7);', context, {{timeout:2000}});
    dependency.namespace.update();
    vm.runInContext('assert.equal(getter(),42); assert.equal(recovered()(),42);' + {}, context, {{timeout:2000}});
}})().then(() => clearTimeout(deadline), error => {{ console.error(error); process.exit(1); }});
"#,
        serde_json::to_string(&source).unwrap(),
        serde_json::to_string(before_evaluation).unwrap(),
        serde_json::to_string(after_evaluation).unwrap()
    );
    let node = std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into());
    let output = Command::new(&node)
        .args(["--experimental-vm-modules", "-e", &script])
        .output()
        .unwrap_or_else(|error| panic!("Node is required ({node:?}): {error}"));
    assert!(
        output.status.success(),
        "{}\nSource:\n{}",
        String::from_utf8_lossy(&output.stderr),
        source
    );
}

#[test]
fn child_only_and_shared_imports_remain_live_deduplicated_and_tdz_checked() {
    for parent_reads_import in [false, true] {
        let parent_code = if parent_reads_import {
            vec![126, 0, 254, 9, 2, 0, 51, 0, 1, 0, 0, 100]
        } else {
            vec![51, 0, 1, 0, 0, 100]
        };
        let abc = fixture_with_module(
            &[
                method("parent", 1, 0, 0, &parent_code),
                method("child", 1, 0, 0, &[126, 0, 254, 9, 2, 0, 100]),
            ],
            &["binding"],
            true,
        );
        let result = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap()).unwrap();
        assert_eq!(result.lowered.imports.len(), 1);
        assert_eq!(result.lowered.imports[0].source, "dep");
        assert_eq!(result.lowered.imports[0].imported.as_deref(), Some("value"));
        assert_eq!(
            result.lowered.import_origins.len(),
            if parent_reads_import { 2 } else { 1 }
        );
        let child_origin = result
            .lowered
            .import_origins
            .iter()
            .find(|origin| origin.owner_method == abc.methods[1].offset)
            .expect("child import provenance retains its method owner");
        assert_eq!(child_origin.instruction_offset, 0);
        assert_eq!(child_origin.module_slot, 0);
        if parent_reads_import {
            assert!(
                result
                    .lowered
                    .import_origins
                    .iter()
                    .any(|origin| origin.owner_method == abc.methods[0].offset)
            );
        }
        execute_imported_closure(&result, parent_reads_import);
    }
}

#[test]
fn closure_metadata_descriptors_ignore_inherited_accessors() {
    let result = recover(
        &[
            method("parent", 1, 0, 0, &[51, 0, 1, 0, 2, 100]),
            method("child", 1, 0, 0, &[101]),
        ],
        &[],
    )
    .unwrap();
    execute(
        &result,
        r#"
        let calls = 0;
        Object.defineProperty(Object.prototype, 'get', {get(){calls++;throw Error('inherited descriptor');}, configurable:true});
        let child;
        try { child = $FN(); } finally { delete Object.prototype.get; }
        assert.equal(calls,0); assert.equal(child.name,'child'); assert.equal(child.length,2);
    "#,
    );
}

#[test]
fn hoisted_slot_proof_stops_at_barriers_and_keeps_live_bindings() {
    // Create read, save it, initialize a hoisted var via a copy, then reassign.
    let mut code = vec![9, 1, 51, 0, 1, 0, 0, 97, 0];
    code.extend([
        0, 97, 1, 69, 2, 1, 96, 2, 61, 0, 98, 7, 0, 0, 0, 61, 0, 96, 0, 100,
    ]);
    let result = recover(
        &[
            method("parent", 1, 3, 0, &code),
            method("read", 1, 0, 0, &[60, 0, 100]),
        ],
        &[],
    )
    .unwrap();
    execute(&result, "assert.equal($FN()(),7);");
    // A conditional overwrite in the child merges the creation state with
    // a public value. Both paths are initialized by the time read runs.
    let branched = recover(
        &[
            method(
                "parent",
                1,
                1,
                0,
                &[9, 1, 51, 0, 1, 0, 0, 97, 0, 0, 61, 0, 96, 0, 100],
            ),
            method(
                "read",
                1,
                0,
                1,
                &[96, 3, 79, 9, 98, 5, 0, 0, 0, 61, 0, 60, 0, 100],
            ),
        ],
        &[],
    )
    .unwrap();
    execute(
        &branched,
        "const f=$FN(); assert.equal(f(false),undefined); assert.equal(f(true),5); assert.equal(f(false),5);",
    );
    for barrier in [
        vec![41, 0],       // possible early invocation
        vec![66, 0, 0, 0], // getter
        vec![79, 5],       // one path skips the initializer
        vec![96, 1],       // unknown initializer provenance
        vec![9, 1],        // a different environment
    ] {
        let mut parent = vec![9, 1, 51, 0, 1, 0, 0, 97, 0];
        parent.extend(barrier);
        parent.extend([0, 61, 0, 96, 0, 100]);
        let err = recover(
            &[
                method("parent", 1, 2, 0, &parent),
                method("read", 1, 0, 0, &[60, 0, 100]),
            ],
            &["key"],
        )
        .err()
        .unwrap();
        assert!(
            format!("{err:#}").contains("unsupported_capture_initialization"),
            "{err:#}"
        );
    }
}

#[test]
fn wide_records_count_distinct_methods_separately_from_repeated_expansion() {
    fn wide(n: u16) -> Vec<Method<'static>> {
        let mut code = Vec::new();
        let mut children = Vec::new();
        for id in 1..=n {
            code.extend([51, 0]);
            code.extend(id.to_le_bytes());
            code.push(0);
            let mut child = vec![98];
            child.extend(i32::from(id).to_le_bytes());
            child.push(100);
            children.push(method("child", 1, 0, 0, &child));
        }
        code.push(100);
        children.insert(0, method("parent", 1, 0, 0, &code));
        children
    }

    let result = recover(&wide(160), &[]).unwrap();
    assert_eq!(result.lowered.closures.len(), 160);
    abcde::analysis::Index::method(&result.lowered)
        .unwrap()
        .dataflow()
        .unwrap();
    execute(&result, "assert.equal($FN()(),160);");
    rejects(&wide(1024), "distinct method budget exceeded");
}
