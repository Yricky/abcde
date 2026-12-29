//! Serialized fixtures for discovery independently of source generation.
#![allow(dead_code)]
use abcde::{abc::Abc, context::ContextIndex, isa::Isa};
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
        .map(|(name, request)| (string(bytes, name), *request))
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
        meta.requests.clone()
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
fn index(methods: &[Method<'_>], meta: &Metadata<'_>) -> (Abc, Isa, ContextIndex) {
    let abc = fixture(methods, &[], meta);
    let isa = Isa::load().unwrap();
    let index = ContextIndex::build(&abc, &isa).unwrap();
    (abc, isa, index)
}
fn factory_code() -> Vec<u8> {
    // getiterator stays unsupported for source lowering but permits context discovery.
    vec![
        9, 1, 96, 4, 61, 0, 98, 1, 0, 0, 0, 103, 0, 51, 0, 2, 0, 0, 97, 0, 51, 0, 3, 0, 1, 100,
    ]
}
#[test]
fn unsupported_parent_does_not_erase_captured_templates_or_binding_identity() {
    use abcde::ir::{Expr, Function, Statement, Stmt};
    let (abc, isa, index) = index(
        &[
            root(&[51, 0, 1, 0, 1, 101]),
            method("factory", 1, 1, &factory_code()),
            method("get", 0, 0, &[60, 0, 100]),
            method("set", 0, 1, &[96, 3, 61, 0, 60, 0, 100]),
        ],
        &Metadata::default(),
    );
    assert!(abcde::decompile(&abc, &abc.methods[1], &isa).is_err());
    let mut closures = vec![];
    let mut binding = None;
    for target in [2, 3] {
        let context = index
            .contexts
            .iter()
            .find(|c| c.method == abc.methods[target].offset)
            .unwrap();
        let template = index.lower_template(&abc, &isa, &context.id).unwrap();
        assert_eq!(template.required_lexical.len(), 1);
        assert!(template.required_lexical[0].initialized_binding.is_none());
        let b = template.required_lexical[0].binding.clone();
        if let Some(existing) = &binding {
            assert_eq!(existing, &b);
        } else {
            binding = Some(b);
        }
        closures.push(Expr::Closure {
            flavor: abcde::ir::FunctionFlavor::Sync,
            has_rest: template.lowered.function.has_rest,
            params: template.lowered.function.params,
            body: template.lowered.function.body,
            arrow: false,
        });
    }
    let function = Function {
        flavor: abcde::ir::FunctionFlavor::Sync,
        has_rest: false,
        name: "factory".into(),
        params: vec!["initial".into()],
        body: vec![
            Statement::synthetic(Stmt::Let {
                name: binding.unwrap(),
                value: Some(Expr::name("initial")),
            }),
            Statement::synthetic(Stmt::Return(Some(Expr::Array(closures)))),
        ],
    };
    let source = abcde::emit::emit(&function).unwrap();
    let script = format!(
        "const assert=require('node:assert/strict'); {source}\n const a={{}}, b={{}}, c={{}};const [get,set]=factory(a),[get2,set2]=factory(b);assert.equal(get(),a);assert.equal(set(c),c);assert.equal(get(),c);assert.equal(get2(),b);assert.equal(set2(a),a);assert.equal(get2(),a);assert.equal(get(),c);"
    );
    let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
        .args(["-e", &script])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = serde_json::to_value(&index).unwrap();
    assert_eq!(json["contexts"][2]["capture"][0]["initialized_slots"][0], 0);
}
#[test]
fn distinct_creators_and_explicit_selection_and_wrong_abc() {
    let (abc, isa, index) = index(
        &[
            root(&[51, 0, 1, 0, 0, 51, 0, 1, 0, 0, 101]),
            method("child", 0, 0, &[101]),
        ],
        &Metadata::default(),
    );
    let children: Vec<_> = index
        .contexts
        .iter()
        .filter(|c| c.method == abc.methods[1].offset)
        .collect();
    assert_eq!(children.len(), 2);
    assert_ne!(children[0].id, children[1].id);
    assert!(index.lower_template(&abc, &isa, "").is_err());
    let other = fixture(&[root(&[101])], &[], &Metadata::default());
    assert!(
        index
            .lower_template(&other, &isa, &children[0].id)
            .err()
            .unwrap()
            .to_string()
            .contains("context_abc_mismatch")
    );
    assert_eq!(
        serde_json::to_string(&index).unwrap(),
        serde_json::to_string(&ContextIndex::build(&abc, &isa).unwrap()).unwrap()
    );
}
#[test]
fn unknown_protocol_and_unreachable_creation_keep_only_structural_edges() {
    for code in [
        vec![0xfc, 0, 51, 0, 1, 0, 0, 101],
        vec![77, 7, 51, 0, 1, 0, 0, 101],
    ] {
        let (abc, _, index) = index(
            &[root(&code), method("child", 0, 0, &[101])],
            &Metadata::default(),
        );
        assert_eq!(index.creations.len(), 1);
        assert!(
            !index
                .contexts
                .iter()
                .any(|c| c.method == abc.methods[1].offset)
        );
    }
}
#[test]
fn hole_tdz_later_unsafe_write_and_repeated_allocation_fail_closed() {
    for code in [
        vec![9, 1, 51, 0, 2, 0, 0, 100],
        vec![9, 1, 0, 61, 0, 51, 0, 2, 0, 0, 112, 61, 0, 100],
        vec![9, 1, 0, 61, 0, 51, 0, 2, 0, 0, 105, 77, 245],
    ] {
        let (abc, isa, index) = index(
            &[
                root(&[51, 0, 1, 0, 0, 101]),
                method("factory", 0, 0, &code),
                method("child", 0, 0, &[60, 0, 100]),
            ],
            &Metadata::default(),
        );
        for context in index
            .contexts
            .iter()
            .filter(|c| c.method == abc.methods[2].offset)
        {
            assert!(index.lower_template(&abc, &isa, &context.id).is_err());
        }
    }
}
#[test]
fn module_initialization_is_at_creation_and_intersects_branches() {
    // Child1 precedes initialization, child2 follows it. Exports are not assumed live.
    let (abc, isa, index) = index(
        &[
            root(&[51, 0, 1, 0, 0, 0, 124, 0, 51, 0, 2, 0, 0, 101]),
            method("early", 0, 0, &[125, 0, 100]),
            method("late", 0, 0, &[125, 0, 100]),
        ],
        &exports(&["value"]),
    );
    let early = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[1].offset)
        .unwrap();
    let late = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[2].offset)
        .unwrap();
    assert!(early.module_initialized.is_empty());
    assert_eq!(late.module_initialized, vec![0]);
    assert!(index.lower_template(&abc, &isa, &early.id).is_err());
    let template = index.lower_template(&abc, &isa, &late.id).unwrap();
    verify_requirement(
        &template,
        &template.required_module[0].binding,
        abcde::analysis::BindingKind::OuterModule,
    );
    let (abc, _, index) = self::index(
        &[
            root(&[2, 79, 5, 0, 124, 0, 51, 0, 1, 0, 0, 101]),
            method("read", 0, 0, &[125, 0, 100]),
        ],
        &exports(&["value"]),
    );
    let child = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[1].offset)
        .unwrap();
    assert!(child.module_initialized.is_empty());
}
#[test]
fn descendants_inherit_a_checked_export_only_after_the_guard_returns() {
    let mut parent = method(
        "parent",
        0,
        0,
        &[
            125, 0, 254, 9, 3, 0, 51, 0, 2, 0, 0, 100, 51, 0, 2, 0, 0, 100,
        ],
    );
    parent.tries = vec![(0, 6, 0, 12, 0)];
    let abc = fixture(
        &[
            root(&[51, 0, 1, 0, 0, 0, 124, 0, 101]),
            parent,
            method("child", 0, 0, &[125, 0, 100]),
        ],
        &["value"],
        &exports(&["value"]),
    );
    let isa = Isa::load().unwrap();
    let index = ContextIndex::build(&abc, &isa).unwrap();
    let children = index
        .contexts
        .iter()
        .filter(|c| c.method == abc.methods[2].offset)
        .collect::<Vec<_>>();
    assert_eq!(children.len(), 2);
    let normal = children[0];
    let caught = children[1];
    assert_eq!(normal.module_initialized, [0]);
    assert!(caught.module_initialized.is_empty());
    assert!(index.lower_template(&abc, &isa, &normal.id).is_ok());
    assert!(index.lower_template(&abc, &isa, &caught.id).is_err());
}

#[test]
fn missing_dependency_and_bad_edge_do_not_erase_good_child_or_metadata() {
    let meta = Metadata {
        requests: vec!["&missing&1"],
        locals: vec![("v", "a"), ("v", "b")],
        omit_dependencies: true,
        ..Default::default()
    };
    let (abc, isa, index) = index(
        &[
            root(&[51, 0, 255, 0, 0, 51, 0, 1, 0, 0, 101]),
            method("child", 0, 0, &[101]),
        ],
        &meta,
    );
    assert_eq!(index.creations.len(), 2);
    assert!(!index.creations[0].valid_local_target);
    assert!(index.creations[1].valid_local_target);
    let record = index.records.iter().find(|r| r.record == RECORD).unwrap();
    assert!(!record.requests[0].resolved_same_abc_esm);
    assert_eq!(
        record.metadata.as_ref().unwrap().local_exports[0].slot,
        record.metadata.as_ref().unwrap().local_exports[1].slot
    );
    let child = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[1].offset)
        .unwrap();
    assert!(index.lower_template(&abc, &isa, &child.id).is_ok());
}
#[test]
fn recursive_paths_are_bounded_and_report_truncation() {
    let (_, _, index) = index(
        &[
            root(&[51, 0, 1, 0, 0, 101]),
            method("recur", 0, 0, &[51, 0, 1, 0, 0, 100]),
        ],
        &Metadata::default(),
    );
    assert!(index.truncated);
    assert!(index.contexts.len() <= 18);
    assert!(
        index
            .diagnostics
            .iter()
            .any(|d| d.message.contains("context_path_budget"))
    );
}
#[test]
fn unhandled_calls_do_not_multiply_captured_state_in_discovery() {
    // A single local try near the end previously forced a snapshot of
    // 450+ facts after every call, exhausting the method state budget.
    let names: Vec<_> = (0..200).map(|n| format!("v{n}")).collect();
    let slots: Vec<_> = names.iter().map(String::as_str).collect();
    let mut code = vec![9, 250, 0]; // newlexenv, ldundefined
    for slot in 0..250 {
        code.extend([139, 0, slot]);
    }
    for slot in 0..200 {
        code.extend([124, slot]);
    }
    for _ in 0..2500 {
        code.extend([41, 0]);
    }
    let start = code.len() as u32;
    code.extend([41, 0, 51, 0, 1, 0, 0, 101, 101]);
    let mut entry = root(&code);
    entry.tries = vec![(start, 2, 0, start + 8, 0)];
    let (abc, isa, index) = index(
        &[entry, method("child", 0, 0, &[60, 0, 100])],
        &exports(&slots),
    );
    assert!(!index.truncated);
    let child = &index.contexts[1];
    assert_eq!(child.capture.facts()[0].initialized_slots.len(), 250);
    assert_eq!(child.module_initialized.len(), 200);
    assert!(index.lower_template(&abc, &isa, &child.id).is_ok());
}

#[test]
fn creation_snapshots_share_the_layout_and_keep_independent_initialization() {
    let names: Vec<_> = (0..250).map(|n| format!("v{n}")).collect();
    let slots: Vec<_> = names.iter().map(String::as_str).collect();
    let mut code = vec![51, 0, 1, 0, 0, 0]; // before the first module store
    for slot in 0..250 {
        code.extend([124, slot]);
    }
    // Retained facts fit the snapshot bound. Copying the layout 2,100
    // times in addition to the state for each site would exceed it.
    for i in 0..2100 {
        code.extend([51, 0, (i % 100 + 1) as u8, 0, 0, 2]);
    }
    code.push(101);
    let mut methods = vec![root(&code)];
    methods.extend((0..100).map(|_| method("reader", 0, 0, &[125, 0, 100])));
    let (_, _, index) = index(&methods, &exports(&slots));
    assert!(!index.truncated);
    assert_eq!(index.contexts.len(), 2102);
    assert!(index.contexts[1].module_initialized.is_empty());
    assert_eq!(index.contexts[2].module_initialized.len(), 250);
    assert!(index.contexts.iter().all(|c| c.module_state_proven));
}

#[test]
fn exception_capture_uses_prethrow_registers_and_accumulator_exception() {
    let mut parent = method(
        "parent",
        1,
        1,
        &[
            96, 4, 97, 0, 96, 4, 30, 0, 101, 9, 1, 96, 0, 61, 0, 51, 0, 2, 0, 0, 100,
        ],
    );
    parent.tries = vec![(6, 2, 0, 9, 0)];
    let (abc, isa, index) = index(
        &[
            root(&[51, 0, 1, 0, 1, 101]),
            parent,
            method("child", 0, 0, &[60, 0, 100]),
        ],
        &Metadata::default(),
    );
    let child = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[2].offset)
        .unwrap();
    assert_eq!(child.capture.facts()[0].initialized_slots, vec![0]);
    assert!(index.lower_template(&abc, &isa, &child.id).is_ok());
}
#[test]
fn class_ownership_uses_serialized_references_and_keeps_malformed_constructor() {
    let code = vec![112, 97, 0, 53, 0, 1, 0, 4, 0, 0, 0, 0, 101];
    let meta = Metadata {
        class_buffers: vec![class_buffer(&[("instance", 2, 0), ("static", 3, 0)], 1)],
        ..Default::default()
    };
    let (abc, isa, index) = index(
        &[
            root(&code),
            method("notANameHint", 0, 0, &[101]),
            method("a", 0, 0, &[101]),
            method("b", 0, 0, &[101]),
        ],
        &meta,
    );
    assert_eq!(
        index
            .creations
            .iter()
            .map(|e| e.role.as_str())
            .collect::<Vec<_>>(),
        vec!["constructor", "instance_method", "static_method"]
    );
    for c in index.contexts.iter().filter(|c| c.parent_context.is_some()) {
        assert!(index.lower_template(&abc, &isa, &c.id).is_err());
    }
    let bad = Metadata {
        class_buffers: vec![vec![ClassLiteral::Accessor]],
        ..Default::default()
    };
    let (_, _, index) = self::index(
        &[
            root(&[112, 97, 0, 53, 0, 1, 0, 2, 0, 0, 0, 0, 101]),
            method("ctor", 0, 0, &[101]),
        ],
        &bad,
    );
    assert_eq!(index.creations[0].role, "constructor_reference");
    assert!(!index.creations[0].ownership_proven);
    assert!(!index.diagnostics.is_empty());
}
#[test]
fn mutable_public_facts_cannot_forge_certificate() {
    let (abc, isa, mut index) = index(
        &[
            root(&[51, 0, 1, 0, 0, 101]),
            method("child", 0, 0, &[125, 0, 100]),
        ],
        &exports(&["value"]),
    );
    let id = index.contexts[1].id.clone();
    index.contexts[1].module_initialized.push(0);
    assert!(
        index
            .lower_template(&abc, &isa, &id)
            .err()
            .unwrap()
            .to_string()
            .contains("context_certificate_mismatch")
    );
}
#[test]
fn replacing_a_method_range_source_invalidates_existing_context_certificates() {
    let (mut abc, isa, index) = index(
        &[root(&[51, 0, 1, 0, 0, 101]), method("child", 0, 0, &[101])],
        &Metadata::default(),
    );
    let id = index
        .contexts
        .iter()
        .find(|context| context.method == abc.methods[1].offset)
        .unwrap()
        .id
        .clone();
    assert!(index.lower_template(&abc, &isa, &id).is_ok());
    let code = abc.methods[1].code.as_mut().unwrap();
    let before = serde_json::to_value(&code.bytes).unwrap();
    let abcde::abc::Bytecode::Range {
        source,
        offset,
        length,
    } = &mut code.bytes
    else {
        unreachable!()
    };
    let mut other = vec![0; *offset as usize + *length as usize];
    other[*offset as usize] = 100;
    *source = abcde::source::Source::memory(other);
    // Source identity/content is intentionally absent from non-reading serialization.
    assert_eq!(serde_json::to_value(&code.bytes).unwrap(), before);
    assert!(
        index
            .lower_template(&abc, &isa, &id)
            .err()
            .unwrap()
            .to_string()
            .contains("context_abc_mismatch")
    );
}

#[test]
fn unsafe_sibling_write_invalidates_reader_capture() {
    let (abc, _, index) = index(
        &[
            root(&[51, 0, 1, 0, 0, 101]),
            method(
                "factory",
                0,
                0,
                &[9, 1, 0, 61, 0, 51, 0, 2, 0, 0, 51, 0, 3, 0, 0, 100],
            ),
            method("writer", 0, 0, &[112, 61, 0, 101]),
            method("reader", 0, 0, &[60, 0, 100]),
        ],
        &Metadata::default(),
    );
    assert!(
        !index
            .contexts
            .iter()
            .any(|c| c.method == abc.methods[3].offset)
    );
    assert!(
        index
            .diagnostics
            .iter()
            .any(|d| d.message.contains("shared captured environment"))
    );
}
#[test]
fn module_writer_created_before_initialization_still_invalidates_later_reader() {
    let (abc, isa, index) = index(
        &[
            root(&[51, 0, 1, 0, 0, 0, 124, 0, 51, 0, 2, 0, 0, 101]),
            method("writer", 0, 0, &[112, 124, 0, 101]),
            method("reader", 0, 0, &[125, 0, 100]),
        ],
        &exports(&["value"]),
    );
    let reader = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[2].offset)
        .unwrap();
    assert!(reader.module_initialized.is_empty());
    assert!(index.lower_template(&abc, &isa, &reader.id).is_err());
}
#[test]
fn namespace_regular_import_slots_and_indirect_star_metadata_remain_distinct() {
    let meta = Metadata {
        requests: vec!["&missing&1"],
        imports: vec![("local", "remote", 0)],
        namespaces: vec![("ns", 0)],
        indirect: vec![("alias", "remote", 0)],
        stars: vec![0],
        omit_dependencies: true,
        ..Default::default()
    };
    let (_, _, index) = index(&[root(&[101])], &meta);
    let metadata = index.records[0].metadata.as_ref().unwrap();
    assert_eq!(metadata.imports.len(), 2);
    assert_eq!(metadata.imports[0].slot, 0);
    assert!(!metadata.imports[0].namespace);
    assert_eq!(metadata.imports[1].slot, 1);
    assert!(metadata.imports[1].namespace);
    assert_eq!(metadata.indirect_exports[0].export_name, "alias");
    assert_eq!(metadata.star_exports.len(), 1);
}
#[test]
fn malformed_peer_and_cross_record_reference_preserve_method_inventory() {
    let mut abc = fixture(
        &[
            root(&[51, 0, 1, 0, 0, 51, 0, 2, 0, 0, 101]),
            method("cross", 0, 0, &[101]),
            method("bad", 0, 0, &[255]),
        ],
        &[],
        &Metadata::default(),
    );
    abc.methods[1].class_name = "another-record".into();
    let index = ContextIndex::build(&abc, &Isa::load().unwrap()).unwrap();
    assert_eq!(index.methods.len(), 3);
    assert!(!index.methods[2].decoded);
    assert_eq!(index.creations.len(), 2);
    assert!(!index.creations[0].valid_local_target);
    assert!(index.creations[1].valid_local_target);
}
#[test]
fn verified_arrow_template_preserves_kind_and_rejects_hidden_this() {
    let mut child = method("arrow", 0, 0, &[101]);
    child.kind = 2;
    let (abc, isa, index) = index(&[root(&[51, 0, 1, 0, 0, 101]), child], &Metadata::default());
    let template = index
        .lower_template(&abc, &isa, &index.contexts[1].id)
        .unwrap();
    assert!(template.arrow);
    assert_eq!(template.function_kind, 2);
    assert_eq!(template.runtime_length, 0);
    let mut child = method("arrow", 0, 0, &[111, 100]);
    child.kind = 2;
    let (abc, isa, index) =
        self::index(&[root(&[51, 0, 1, 0, 0, 101]), child], &Metadata::default());
    assert!(
        index
            .lower_template(&abc, &isa, &index.contexts[1].id)
            .err()
            .unwrap()
            .to_string()
            .contains("unsupported_arrow_implicit")
    );
}
#[test]
fn exception_backedge_reallocation_is_not_a_single_capture_identity() {
    let mut parent = method(
        "factory",
        0,
        1,
        &[
            9, 1, 0, 61, 0, 51, 0, 2, 0, 0, 105, 96, 3, 41, 0, 100, 77, 240,
        ],
    );
    parent.tries = vec![(13, 2, 0, 16, 0)];
    let (abc, _, index) = index(
        &[
            root(&[51, 0, 1, 0, 1, 101]),
            parent,
            method("reader", 0, 0, &[60, 0, 100]),
        ],
        &Metadata::default(),
    );
    assert_eq!(index.creations.len(), 2);
    assert!(
        !index
            .contexts
            .iter()
            .any(|c| c.method == abc.methods[2].offset)
    );
}
#[test]
fn literal_method_creation_is_retained_but_unmodeled_capture_blocks_certification() {
    let meta = Metadata {
        class_buffers: vec![class_buffer(&[("writer", 2, 0)], 1)],
        ..Default::default()
    };
    let (abc, _, index) = index(
        &[
            root(&[51, 0, 1, 0, 0, 101]),
            method(
                "factory",
                0,
                0,
                &[9, 1, 0, 61, 0, 7, 0, 3, 0, 51, 0, 2, 0, 0, 100],
            ),
            method("writer", 0, 0, &[112, 61, 0, 101]),
        ],
        &meta,
    );
    assert!(
        index
            .creations
            .iter()
            .any(|e| e.opcode == "createobjectwithbuffer"
                && e.target_method == Some(abc.methods[2].offset))
    );
    assert!(
        !index
            .contexts
            .iter()
            .any(|c| c.method == abc.methods[2].offset)
    );
    assert!(
        index
            .diagnostics
            .iter()
            .any(|d| d.message.contains("unmodeled creation"))
    );
}
#[test]
fn incompatible_branch_environment_stack_blocks_proof_without_erasing_edges() {
    let (abc, _, index) = index(
        &[
            root(&[2, 79, 4, 9, 1, 51, 0, 1, 0, 0, 101]),
            method("reader", 0, 0, &[101]),
        ],
        &Metadata::default(),
    );
    assert_eq!(index.creations.len(), 1);
    assert!(
        !index
            .contexts
            .iter()
            .any(|c| c.method == abc.methods[1].offset)
    );
    assert!(
        index
            .diagnostics
            .iter()
            .any(|d| d.message.contains("incompatible_lexical_stack"))
    );
}
#[test]
fn public_heritage_proves_derived_role_without_name_guessing() {
    let (_, _, index) = index(
        &[
            root(&[1, 97, 0, 53, 0, 1, 0, 2, 0, 0, 0, 0, 101]),
            method("UnrelatedName", 0, 0, &[101]),
        ],
        &Metadata {
            class_buffers: vec![class_buffer(&[], 0)],
            ..Default::default()
        },
    );
    assert!(
        index
            .contexts
            .iter()
            .any(|c| c.role == "derived_constructor")
    );
}

#[test]
fn guarded_module_reader_cannot_bypass_unsafe_shared_write_proof() {
    let abc = fixture(
        &[
            root(&[51, 0, 1, 0, 0, 0, 124, 0, 51, 0, 2, 0, 0, 101]),
            method("writer", 0, 0, &[112, 124, 0, 101]),
            method("reader", 0, 0, &[125, 0, 254, 9, 3, 0, 100]),
        ],
        &["value"],
        &exports(&["value"]),
    );
    let isa = Isa::load().unwrap();
    let index = ContextIndex::build(&abc, &isa).unwrap();
    let reader = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[2].offset)
        .unwrap();
    assert!(!reader.module_state_proven);
    assert!(
        index
            .lower_template(&abc, &isa, &reader.id)
            .err()
            .unwrap()
            .to_string()
            .contains("module shared-write state is unproven")
    );
}
#[test]
fn guarded_module_reader_requires_complete_budgeted_proof_but_pure_template_does_not() {
    let abc = fixture(
        &[
            root(&[
                0, 124, 0, 51, 0, 1, 0, 0, 51, 0, 2, 0, 0, 51, 0, 3, 0, 0, 101,
            ]),
            method("recursive", 0, 0, &[51, 0, 1, 0, 0, 100]),
            method("reader", 0, 0, &[125, 0, 254, 9, 4, 0, 100]),
            method("plain", 0, 0, &[101]),
        ],
        &["value"],
        &exports(&["value"]),
    );
    let isa = Isa::load().unwrap();
    let index = ContextIndex::build(&abc, &isa).unwrap();
    assert!(index.truncated);
    let reader = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[2].offset)
        .unwrap();
    assert!(!reader.module_state_proven);
    assert!(
        index
            .lower_template(&abc, &isa, &reader.id)
            .err()
            .unwrap()
            .to_string()
            .contains("module shared-write state is unproven")
    );
    let plain = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[3].offset)
        .unwrap();
    assert!(index.lower_template(&abc, &isa, &plain.id).is_ok());
}
#[test]
fn legitimate_early_module_guard_remains_usable() {
    let abc = fixture(
        &[
            root(&[51, 0, 1, 0, 0, 0, 124, 0, 101]),
            method("reader", 0, 0, &[125, 0, 254, 9, 2, 0, 100]),
        ],
        &["value"],
        &exports(&["value"]),
    );
    let isa = Isa::load().unwrap();
    let index = ContextIndex::build(&abc, &isa).unwrap();
    let reader = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[1].offset)
        .unwrap();
    assert!(reader.module_initialized.is_empty());
    assert!(reader.module_state_proven);
    assert!(index.lower_template(&abc, &isa, &reader.id).is_ok());
}

#[test]
fn invalid_or_cross_record_writer_cannot_leave_sibling_capture_certified() {
    for cross_record in [false, true] {
        let target = if cross_record { 2 } else { 255 };
        let mut abc = fixture(
            &[
                root(&[51, 0, 1, 0, 0, 101]),
                method(
                    "factory",
                    0,
                    0,
                    &[9, 1, 0, 61, 0, 51, 0, target, 0, 0, 51, 0, 3, 0, 0, 100],
                ),
                method("writer", 0, 0, &[112, 61, 0, 101]),
                method("reader", 0, 0, &[60, 0, 100]),
            ],
            &[],
            &Metadata::default(),
        );
        if cross_record {
            abc.methods[2].class_name = "another-record".into();
        }
        let isa = Isa::load().unwrap();
        let index = ContextIndex::build(&abc, &isa).unwrap();
        assert_eq!(index.creations.len(), 3);
        assert!(index.creations.iter().any(|e| !e.valid_local_target));
        assert!(
            !index
                .contexts
                .iter()
                .filter(|c| c.method == abc.methods[3].offset)
                .any(|c| index.lower_template(&abc, &isa, &c.id).is_ok())
        );
        assert!(
            index
                .diagnostics
                .iter()
                .any(|d| d.message.contains("unknown shared writes"))
        );
    }
}
#[test]
fn cross_record_writer_blocks_guarded_module_use_but_not_pure_template() {
    let mut abc = fixture(
        &[
            root(&[
                51, 0, 1, 0, 0, 0, 124, 0, 51, 0, 2, 0, 0, 51, 0, 3, 0, 0, 101,
            ]),
            method("writer", 0, 0, &[112, 124, 0, 101]),
            method("reader", 0, 0, &[125, 0, 254, 9, 4, 0, 100]),
            method("plain", 0, 0, &[101]),
        ],
        &["value"],
        &exports(&["value"]),
    );
    abc.methods[1].class_name = "another-record".into();
    let isa = Isa::load().unwrap();
    let index = ContextIndex::build(&abc, &isa).unwrap();
    let reader = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[2].offset)
        .unwrap();
    assert!(!reader.module_state_proven);
    assert!(index.lower_template(&abc, &isa, &reader.id).is_err());
    let plain = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[3].offset)
        .unwrap();
    assert!(index.lower_template(&abc, &isa, &plain.id).is_ok());
}

#[test]
fn deferred_template_explicitly_requires_runtime_readiness_without_claiming_initialization() {
    let (abc, isa, index) = index(
        &[
            root(&[9, 1, 51, 0, 1, 0, 0, 100]),
            method("read", 0, 0, &[60, 0, 254, 9, 0, 0, 100]),
        ],
        &Metadata::default(),
    );
    let context = index
        .contexts
        .iter()
        .find(|c| c.method == abc.methods[1].offset)
        .unwrap();
    assert!(context.capture.facts()[0].initialized_slots.is_empty());
    let template = index.lower_template(&abc, &isa, &context.id).unwrap();
    assert!(
        template.context.capture.facts()[0]
            .initialized_slots
            .is_empty()
    );
    let requirement = &template.required_lexical[0];
    let flag = requirement
        .initialized_binding
        .as_ref()
        .expect("deferred template must expose readiness dependency");
    verify_requirement(
        &template,
        &requirement.binding,
        abcde::analysis::BindingKind::OuterLexical,
    );
    verify_requirement(
        &template,
        flag,
        abcde::analysis::BindingKind::OuterReadiness,
    );
    let source = abcde::emit::emit(&template.lowered.function).unwrap();
    let full = abcde::decompile(&abc, &abc.methods[0], &isa).unwrap();
    let script = format!(
        "const assert=require('node:assert/strict');let {binding};let {flag}=false;{source}\nassert.throws({read},{{name:'ReferenceError'}});{binding}=undefined;{flag}=true;assert.equal({read}(),undefined);{binding}=53;assert.equal({read}(),53);{full_source}\nassert.throws({factory}(),{{name:'ReferenceError'}});",
        binding = requirement.binding,
        read = template.lowered.function.name,
        full_source = full.source,
        factory = full.lowered.function.name,
    );
    let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
        .args(["-e", &script])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{script}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn verify_requirement(
    template: &abcde::context::ContextTemplate,
    name: &str,
    kind: abcde::analysis::BindingKind,
) {
    use abcde::analysis::{BindingId, Index, dataflow::Tracking, values::Root};
    let index = Index::template(template).unwrap();
    let (id, b) = index
        .bindings
        .iter()
        .enumerate()
        .find(|(_, b)| b.name == name)
        .unwrap();
    assert_eq!(b.kind, kind);
    let values = index.values().unwrap();
    assert_eq!(values.dataflow().tracking[id], Tracking::External);
    let r = index.references_to(BindingId(id)).next().unwrap();
    let trace = values.trace(r.expression).unwrap();
    assert_eq!(trace.origins[0].root, Root::Untracked(Tracking::External));
    assert_eq!(trace.origins[0].binding, Some(BindingId(id)));
    assert!(
        values
            .dataflow()
            .definitions
            .iter()
            .all(|d| d.binding != BindingId(id))
    );
}

#[test]
fn async_contexts_share_protocol_and_lexical_owners_with_module_recovery() {
    let isa = Isa::load().unwrap();
    for (input, record, count, arrows) in [
        (
            include_bytes!("fixtures/async-capture/o0.abc").as_slice(),
            "&async_capture&1",
            2,
            0,
        ),
        (
            include_bytes!("fixtures/async-capture/o2.abc").as_slice(),
            "&async_capture&1",
            2,
            0,
        ),
        (
            include_bytes!("fixtures/async-arrow/o0.abc").as_slice(),
            "&arrows&1",
            4,
            4,
        ),
        (
            include_bytes!("fixtures/async-arrow/o2.abc").as_slice(),
            "&arrows&1",
            4,
            4,
        ),
    ] {
        let abc = Abc::parse(input.to_owned()).unwrap();
        let recovered = abcde::module::recover_module(&abc, record, &isa).unwrap();
        let index = ContextIndex::build(&abc, &isa).unwrap();
        assert!(index.diagnostics.is_empty());
        let mut async_count = 0;
        let mut async_arrows = 0;
        let mut captures = 0;
        for c in index.contexts.iter().filter(|c| c.role == "function") {
            let template = index.lower_template(&abc, &isa, &c.id).unwrap();
            let ir = abcde::analysis::Index::template(&template).unwrap();
            assert!(ir.values().unwrap().call_origins().is_ok());
            if matches!(template.function_kind, 4 | 6) {
                async_count += 1;
                async_arrows += usize::from(template.arrow);
                assert_eq!(
                    template.lowered.function.flavor,
                    abcde::ir::FunctionFlavor::Async
                );
                let origin = template
                    .lowered
                    .async_origins
                    .iter()
                    .find(|a| a.owner_method == c.method)
                    .unwrap();
                let module_origin = recovered
                    .lowered
                    .async_origins
                    .iter()
                    .find(|a| a.owner_method == c.method)
                    .unwrap();
                assert_eq!(origin.await_offsets, module_origin.await_offsets);
                assert_eq!(origin.reject_handler, module_origin.reject_handler);
            }
            if c.depth == 2 {
                captures += 1;
                assert!(!template.required_lexical.is_empty());
                for r in &template.required_lexical {
                    verify_requirement(
                        &template,
                        &r.binding,
                        abcde::analysis::BindingKind::OuterLexical,
                    );
                }
            }
        }
        assert_eq!((async_count, async_arrows, captures), (count, arrows, 2));
    }
}

#[test]
fn malformed_async_parent_cannot_certify_child_captures() {
    let mut child = method("bad_async", 0, 0, &[9, 1, 0, 61, 0, 51, 0, 2, 0, 0, 100]);
    child.kind = 4;
    let (abc, isa, index) = index(
        &[
            root(&[51, 0, 1, 0, 0, 101]),
            child,
            method("read", 0, 0, &[60, 0, 100]),
        ],
        &Metadata::default(),
    );
    assert_eq!(index.creations.len(), 2);
    assert!(
        index
            .diagnostics
            .iter()
            .any(|d| d.message.contains("unsupported_async_protocol"))
    );
    assert!(
        !index
            .contexts
            .iter()
            .any(|c| c.method == abc.methods[2].offset)
    );
    for context in index
        .contexts
        .iter()
        .filter(|c| c.method == abc.methods[1].offset)
    {
        assert!(index.lower_template(&abc, &isa, &context.id).is_err());
    }
}

#[test]
fn hoisted_exports_require_public_function_stores_without_early_observers_or_resets() {
    for barrier in [vec![41, 0], vec![79, 4], vec![0], vec![0, 97, 0, 96, 0]] {
        let mut code = vec![51, 0, 1, 0, 0];
        code.extend(barrier);
        code.extend([124, 0, 101]);
        let (abc, isa, index) = index(
            &[root(&code), method("reader", 0, 0, &[125, 0, 100])],
            &exports(&["value"]),
        );
        let child = &index.contexts[1];
        assert!(child.module_initialized_before_call.is_empty());
        assert!(index.lower_template(&abc, &isa, &child.id).is_err());
    }
    // A sibling writer invalidates even a proven hoisted store in discovery.
    let (abc, isa, index) = index(
        &[
            root(&[51, 0, 1, 0, 0, 124, 0, 51, 0, 2, 0, 0, 101]),
            method("reader", 0, 0, &[125, 0, 100]),
            method("writer", 0, 0, &[112, 124, 0, 101]),
        ],
        &exports(&["value"]),
    );
    let child = &index.contexts[1];
    assert!(child.module_initialized_before_call.is_empty());
    assert!(index.lower_template(&abc, &isa, &child.id).is_err());
}

#[test]
fn tdz_guard_refines_only_the_same_block_accumulator_copy() {
    // The jump can bypass STA. A successful check of ACC must not prove v0
    // initialized when another path still carries Hole in that register.
    for side_entry in [false, true] {
        let mut code = vec![112, 97, 0, 125, 0];
        if side_entry {
            code.extend([79, 4]);
        }
        code.extend([97, 0, 254, 9, 3, 0, 96, 0, 41, 0, 51, 0, 2, 0, 0, 100]);
        let abc = fixture(
            &[
                root(&[51, 0, 1, 0, 0, 0, 124, 0, 101]),
                method("factory", 1, 0, &code),
                method("child", 0, 0, &[101]),
            ],
            &["value"],
            &exports(&["value"]),
        );
        let index = ContextIndex::build(&abc, &Isa::load().unwrap()).unwrap();
        assert_eq!(
            index
                .contexts
                .iter()
                .any(|c| c.method == abc.methods[2].offset),
            !side_entry,
            "{:?}",
            index.diagnostics
        );
    }
}
