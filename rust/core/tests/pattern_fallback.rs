//! Regression tests for non-destructive pattern recognition fallbacks:
//! user `.return` property access inside loop catches is not mistaken for
//! compiler inline-close protocol, and failing candidates stay visible to
//! ordinary lowering and protected user-catch structuring.
use abcde::{
    abc::Abc,
    analysis::Index,
    decompile_decoded,
    exception::ExceptionLayout,
    isa::{Instruction, Isa, OperandKind},
};
use std::process::Command;

fn method<'a>(abc: &'a Abc, suffix: &str) -> &'a abcde::abc::Method {
    abc.methods
        .iter()
        .find(|m| m.name.ends_with(suffix))
        .expect("fixture method")
}

fn return_lookup(abc: &Abc, m: &abcde::abc::Method, ins: &[Instruction]) -> Instruction {
    ins.iter()
        .find(|i| {
            i.name == "ldobjbyname"
                && i.operands.iter().any(|o| {
                    o.kind == OperandKind::StringId
                        && abc
                            .string(abc.resolve_id(m, o.value as u32).unwrap())
                            .is_ok_and(|s| s == "return")
                })
        })
        .expect("fixture contains a return lookup")
        .clone()
}

fn replace_slot(ins: &[Instruction], offset: u32, template: &Instruction) -> Vec<Instruction> {
    let mut out = ins.to_vec();
    let slot = out
        .iter_mut()
        .find(|i| i.offset == offset)
        .expect("slot PC exists");
    let (pc, size) = (slot.offset, slot.size);
    *slot = template.clone();
    slot.offset = pc;
    slot.size = size;
    out
}

fn run_node_views(d: &abcde::Decompiled, harness: &str) -> Vec<String> {
    let mut outputs = Vec::new();
    for source in [
        d.source.clone(),
        d.simplified_source().expect("simplified source emits"),
    ] {
        let script = format!(
            "const assert = require('node:assert/strict');\n{source}\nconst fn = {};\n{harness}",
            d.lowered.function.name
        );
        let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
            .args(["-e", &script])
            .output()
            .expect("Node is required for execution tests");
        assert!(
            out.status.success(),
            "Node failed:\n{}\n{source}",
            String::from_utf8_lossy(&out.stderr)
        );
        outputs.push(String::from_utf8(out.stdout).unwrap().trim().to_owned());
    }
    outputs
}

#[test]
fn user_return_property_in_loop_catch_is_not_overclaimed() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(include_bytes!("fixtures/iterator-protected/o0.abc").to_vec()).unwrap();
    let m = method(&abc, "#within");
    let code = m.code.as_ref().unwrap();
    let ins = code.decode(&isa).unwrap();
    let layout = ExceptionLayout::new(code, &ins).unwrap();
    // User try region [0x4c, 0x59) lies strictly inside the loop body.
    assert!(
        layout
            .regions
            .iter()
            .any(|r| r.start == 0x4c && r.end == 0x59)
    );

    let template = return_lookup(&abc, m, &ins);
    let modified = replace_slot(&ins, 0x54, &template);
    // Unmodified bytecode lowers fine and hides the compiler's own return call.
    assert!(decompile_decoded(&abc, m, &ins).is_ok());

    let d = decompile_decoded(&abc, m, &modified)
        .expect("user .return property access in a loop catch must not fail whole method lowering");
    // User `.return` property access stays visible (exactly one, inside user try),
    // while loop and user catch are still structured natively.
    assert_eq!(d.source.matches("[\"return\"]").count(), 1, "{}", d.source);
    assert!(d.source.contains("for (const "), "{}", d.source);
    assert!(d.source.contains("try {"), "{}", d.source);
    assert!(d.source.contains("catch ("), "{}", d.source);
    let index = Index::method(&d.lowered).unwrap();
    index.dataflow().unwrap();

    let outputs = run_node_views(
        &d,
        r#"
const log = [];
const iterable = { [Symbol.iterator]() { let i = 0; return {
    next() { i++; return i <= 3 ? {done:false, value:i} : {done:true}; },
    return() { log.push('close'); return {}; }
}; } };
const visit = () => { log.push('visit'); };
const failed = (e) => { log.push(e instanceof TypeError ? 'type' : 'other'); };
const res = fn(iterable, visit, failed);
console.log(JSON.stringify({res, log}));
"#,
    );
    for out in &outputs {
        assert_eq!(out, r#"{"res":2,"log":["type","type","type"]}"#);
    }

    // When the user catch handler itself throws, the native for-of still
    // performs exactly one iterator close before propagating the new error.
    let throwing_handler = run_node_views(
        &d,
        r#"
const log = [];
const iterable = { [Symbol.iterator]() { let i = 0; return {
    next() { i++; return i <= 3 ? {done:false, value:i} : {done:true}; },
    return() { log.push('close'); return {}; }
}; } };
const visit = () => {};
const failed = () => { log.push('caught'); throw 'handler-stop'; };
let err;
try { fn(iterable, visit, failed); } catch (e) { err = e; }
console.log(JSON.stringify({err, log}));
"#,
    );
    for out in &throwing_handler {
        assert_eq!(out, r#"{"err":"handler-stop","log":["caught","close"]}"#);
    }
}

#[test]
fn mixed_inline_close_recovered_while_non_matching_return_region_skipped() {
    let isa = Isa::load().unwrap();
    for (bytes, suffix, slot, expected_json, terminator) in [
        (
            include_bytes!("fixtures/iterator-handler-exit/o0.abc").as_slice(),
            "#after",
            0x50u32,
            r#"{"res":2,"log":["type","type","close"]}"#,
            "return",
        ),
        (
            include_bytes!("fixtures/iterator-handler-exit/o0.abc").as_slice(),
            "#before",
            0xaa,
            r#"{"log":["type","close"]}"#,
            "break",
        ),
        (
            include_bytes!("fixtures/iterator-handler-exit/o2.abc").as_slice(),
            "#before",
            0x8b,
            r#"{"log":["type","close"]}"#,
            "break",
        ),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = method(&abc, suffix);
        let ins = m.code.as_ref().unwrap().decode(&isa).unwrap();
        assert!(decompile_decoded(&abc, m, &ins).is_ok());
        let template = return_lookup(&abc, m, &ins);
        let modified = replace_slot(&ins, slot, &template);

        let d = decompile_decoded(&abc, m, &modified).unwrap_or_else(|e| {
            panic!("{suffix} slot {slot:#x} should lower, got {e:#}");
        });
        assert_eq!(
            d.source.matches("[\"return\"]").count(),
            1,
            "{suffix}: unaccepted user .return access must remain visible\n{}",
            d.source
        );
        assert!(d.source.contains("for (const "), "{}", d.source);
        assert!(d.source.contains("try {"), "{}", d.source);
        assert!(d.source.contains("catch ("), "{}", d.source);
        if terminator == "break" {
            assert!(d.source.contains("break;"), "{suffix}\n{}", d.source);
        }
        Index::method(&d.lowered).unwrap().dataflow().unwrap();

        let outputs = run_node_views(
            &d,
            r#"
const log = [];
function makeItems() {
    return { [Symbol.iterator]() { let i = 0; return {
        next() { i++; return i <= 3 ? {done:false, value:i} : {done:true}; },
        return() { log.push('close'); return {}; }
    }; } };
}
const visit = () => {};
const report = (e) => { log.push(e instanceof TypeError ? 'type' : 'other'); };
const test = (x) => x === 2;
const res = fn(makeItems(), visit, report, test);
console.log(JSON.stringify(res === undefined ? {log} : {res, log}));
"#,
        );
        for out in &outputs {
            assert_eq!(out, expected_json, "{suffix}");
        }
    }
}
