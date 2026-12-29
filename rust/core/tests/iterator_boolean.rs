//! Compare equivalent decoded predicates at original instruction PCs.
//! Preserve exception and branch offsets in both representations.
use abcde::{abc::Abc, isa::Isa};

#[test]
fn compact_predicates_keep_completion_and_pattern_proofs_with_the_same_polarity() {
    let isa = Isa::load().unwrap();
    let mut saw_false = false;
    for (bytes, name) in [
        (
            include_bytes!("fixtures/iterator-exit/o0.abc").as_slice(),
            "#first",
        ),
        (include_bytes!("fixtures/iterator-exit/o2.abc"), "#first"),
        (include_bytes!("fixtures/iterator-early/o2.abc"), "#scan"),
        (include_bytes!("fixtures/iterator-pattern/o2.abc"), "#pair"),
        (
            include_bytes!("fixtures/iterator-pattern/o2.abc"),
            "#consume",
        ),
        (
            include_bytes!("fixtures/iterator-nested-return/o2.abc"),
            "#deep",
        ),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc.methods.iter().find(|m| m.name.ends_with(name)).unwrap();
        let mut decoded = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let original = abcde::decompile_decoded_with_isa(&abc, method, &decoded, &isa).unwrap();
        let mut count = 0;
        for i in &mut decoded {
            let compact = match i.name.as_str() {
                "callruntime.istrue" => 35,
                "callruntime.isfalse" => {
                    saw_false = true;
                    36
                }
                _ => continue,
            };
            let mut alternate = isa.decode(&[compact]).unwrap().remove(0);
            alternate.offset = i.offset;
            alternate.size = i.size;
            *i = alternate;
            count += 1;
        }
        assert!(count > 0);
        let recovered = abcde::decompile_decoded_with_isa(&abc, method, &decoded, &isa).unwrap();
        assert_eq!(original.source, recovered.source);
        assert_eq!(
            original.lowered.function.body,
            recovered.lowered.function.body
        );
        assert_eq!(
            original.simplified_source().unwrap(),
            recovered.simplified_source().unwrap()
        );
        if name == "#first" {
            let pos = decoded.iter().position(|i| i.name == "istrue").unwrap();
            decoded[pos].name = "isfalse".into();
            let error = abcde::decompile_decoded_with_isa(&abc, method, &decoded, &isa)
                .err()
                .expect("inverted done test must be rejected");
            assert!(format!("{error:#}").contains("getiterator"));
        }
    }
    assert!(saw_false);
}

#[test]
fn unused_item_still_reads_value_and_closes_only_on_body_failure() {
    use abcde::module::{self, ModuleFormat};
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/iterator-unused/o0.abc").as_slice(),
        include_bytes!("fixtures/iterator-unused/o2.abc"),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_unused&1", &isa).unwrap();
        abcde::analysis::Index::module(&m)
            .unwrap()
            .dataflow()
            .unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert_eq!(source.matches("for (const ").count(), 2);
            let js=r#"
import assert from "node:assert/strict";
const {visit,count}=await import("data:text/javascript,"+encodeURIComponent($MODULE));
const log=[],marker={};
const make=(fail)=>({
 [Symbol.iterator](){
   let n=0;
   return {
    next(){log.push("next");return {done:n++>0,get value(){log.push("value");if(fail)throw marker;return 1}}},
    return(){log.push("close");throw new Error("secondary")}
   }
 }
});
assert.equal(count(make(false)),1);
assert.deepEqual(log.splice(0),["next","value","next"]);
assert.throws(()=>visit(make(true),()=>assert.fail()),e=>e===marker);
assert.deepEqual(log.splice(0),["next","value"]);
assert.throws(()=>visit(make(false),()=>{log.push("body");throw marker}),e=>e===marker);
assert.deepEqual(log.splice(0),["next","value","body","close"]);
"#.replace("$MODULE",&serde_json::to_string(&source).unwrap());
            let out = std::process::Command::new(
                std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()),
            )
            .args(["--input-type=module", "-e", &js])
            .output()
            .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn missing_item_store_never_exposes_the_step_object_or_moves_the_protected_body() {
    let isa = Isa::load().unwrap();
    for change in ["private", "boundary", "getter"] {
        let mut abc =
            Abc::parse(include_bytes!("fixtures/iterator-unused/o2.abc").to_vec()).unwrap();
        let method = abc
            .methods
            .iter_mut()
            .find(|m| m.name.ends_with("#visit"))
            .unwrap();
        let code = method.code.as_mut().unwrap();
        let ins = code.decode(&isa).unwrap();
        let check = ins
            .iter()
            .position(|i| i.name == "throw.ifnotobject")
            .unwrap();
        let value = &ins[check + 5];
        let body = &ins[check + 6];
        assert_eq!(value.name, "ldobjbyname");
        assert_eq!(body.name, "lda");
        let mut bytes = code.bytes.read().unwrap();
        match change {
            "private" => bytes[body.offset as usize + 1] = ins[check].operand(0).unwrap() as u8,
            "boundary" => {
                let region = code
                    .tries
                    .iter_mut()
                    .find(|r| r.start == body.offset)
                    .unwrap();
                region.start -= value.size;
                region.length += value.size;
            }
            _ => {
                let done = ins[check + 1].offset as usize;
                bytes.copy_within(done + 2..done + 4, value.offset as usize + 2);
            }
        }
        code.bytes = bytes.into();
        let error = abcde::module::recover_module(&abc, "&iterator_unused&1", &isa)
            .err()
            .unwrap();
        assert!(
            format!("{error:#}").contains("getiterator"),
            "{change} {error:#}"
        );
    }
}
