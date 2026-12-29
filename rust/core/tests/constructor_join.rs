use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O2: &[u8] = include_bytes!("fixtures/constructor-join/o2.abc");
const RECORD: &str = "&constructor_join&1";

#[test]
fn receiver_guard_after_branching_preserves_side_effects_and_native_errors() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/constructor-join/o0.abc").as_slice(),
        O2,
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, RECORD, &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = r#"
const vm=require('node:vm'), assert=require('node:assert/strict');
async function run(src){
    const log=[], replacement={}, error={};
    globalThis.Parent=class{
        constructor(v) {
            log.push(v);
            if(v===3)return replacement;
            if(v===4)throw error;
            this.value=v;this.target=new.target;
        }
    };
    const mod=new vm.SourceTextModule(src);
    await mod.link(()=>assert.fail());await mod.evaluate();
    const {Choose,Either}=mod.namespace;
    class Sub extends Choose {}
    assert.equal(new Sub(1).target,Sub);
    assert.equal(new Choose(-2).value,2);
    assert.equal(new Choose(-3),replacement);
    assert.throws(()=>new Choose(4),e=>e===error);
    assert.throws(()=>new Choose(0,x=>log.push(x)),ReferenceError);
    assert.throws(()=>new Choose(0,()=>{throw error}),e=>e===error);
    assert.equal(new Either(true).value,'a');
    assert.equal(new Either(false).value,'b');
    assert.deepEqual(log,[1,2,3,4,0,'a','b']);
}
(async()=>{await run($ORIGINAL);await run($SRC)})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SRC", &serde_json::to_string(&src).unwrap())
            .replace(
                "$ORIGINAL",
                &serde_json::to_string(include_str!("fixtures/constructor-join/source.js"))
                    .unwrap(),
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--experimental-vm-modules", "-e", &js])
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
fn stale_receiver_or_guard_accumulator_use_rejects_the_whole_class() {
    let isa = Isa::load().unwrap();
    for (suffix, offset, value) in [
        ("#Choose", 0x1d, 0x03),            // first super result never reaches this
        ("#Choose", 0x44, 0x00),            // guard reads a temporary on the no-super arm
        ("#Choose", 0x49, 0x05),            // second load differs from guarded register
        ("#Either", 0x1b, 0x2e - 0x1a + 2), // jump straight to guard with stale ACC
    ] {
        let mut abc = Abc::parse(O2.to_vec()).unwrap();
        let method = abc
            .methods
            .iter_mut()
            .find(|m| m.name.ends_with(suffix))
            .unwrap();
        let code = method.code.as_mut().unwrap();
        let mut bytes = code.bytes.read().unwrap();
        if offset == 0x1d {
            // mov uses two packed register nibbles.
            let mov = code
                .decode(&isa)
                .unwrap()
                .into_iter()
                .find(|i| i.offset == 0x1c)
                .unwrap();
            assert_eq!(mov.name, "mov");
            assert_eq!(mov.operand(0).unwrap(), 4);
        }
        assert_ne!(bytes[offset], value);
        bytes[offset] = value;
        code.bytes = bytes.into();
        let e = module::recover_module(&abc, RECORD, &isa)
            .err()
            .unwrap_or_else(|| panic!("accepted {offset:x}"));
        assert!(format!("{e:#}").contains("unsupported_"), "{e:#}");
    }
}
