//! Only the ESM entry has the host's undefined receiver and new.target.
//! Ordinary functions retain dynamic this even while sibling arrows capture it.
use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

fn check(bytes: &[u8], record: &str, assertions: &str) {
    let abc = Abc::parse(bytes.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let m = module::recover_module(&abc, record, &isa).unwrap();
    Index::module(&m).unwrap().dataflow().unwrap();
    for format in [ModuleFormat::EcmaScript, ModuleFormat::ArkTs] {
        for src in [
            m.emit(format).unwrap(),
            m.simplified_source(format).unwrap(),
        ] {
            assert!(!src.contains("new.target"), "{src}");
            let script = r#"
import assert from "node:assert/strict";
const m=await import("data:text/javascript,"+encodeURIComponent($MODULE));
"#
            .replace("$MODULE", &serde_json::to_string(&src).unwrap())
                + assertions;
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--input-type=module", "-e", &script])
                    .output()
                    .unwrap();
            assert!(
                output.status.success(),
                "{}\n{src}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn module_capture_and_nested_function_use_distinct_receivers() {
    for bytes in [
        include_bytes!("fixtures/module-receiver/o0.abc").as_slice(),
        include_bytes!("fixtures/module-receiver/o2.abc"),
    ] {
        check(
            bytes,
            "&module_receiver&1",
            r#"
const obj = {test:true};
assert.equal(m.captured.call(obj),undefined);
assert.equal(m.dynamic.call(obj),obj);
assert.equal(m.same(),true);
"#,
        );
    }
}

#[test]
fn reused_module_receiver_retains_writes_after_a_guard() {
    for bytes in [
        include_bytes!("fixtures/module-reuse/o0.abc").as_slice(),
        include_bytes!("fixtures/module-reuse/o2.abc"),
    ] {
        check(
            bytes,
            "&module_reuse&1",
            r#"
assert.equal(m.selection(),7);
assert.equal(m.marker,1);
"#,
        );
    }
}
