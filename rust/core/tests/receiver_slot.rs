#[allow(dead_code)]
mod common;
use abcde::{
    abc::Abc,
    analysis::{Index, values::Root},
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/receiver-slot/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/receiver-slot/o2.abc");

#[test]
fn an_optimized_receiver_copy_is_local_to_one_call_and_one_function() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&receiver_slot&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        let values = index.values().unwrap();
        let call = index.calls.iter().find(|c| c.receiver.is_some()).unwrap();
        let trace = values.trace(call.receiver.unwrap()).unwrap();
        assert!(
            trace.origins.iter().any(|o| o.root == Root::This),
            "{trace:?}"
        );
        assert!(
            trace.origins.iter().any(|o| o.root == Root::Parameter),
            "{trace:?}"
        );
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert!(!source.contains("this ="));
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function check(src){{
    const mod=new vm.SourceTextModule(src);await mod.link(()=>assert.fail());await mod.evaluate();
    const m=mod.namespace,x={{}},y={{}},z={{}},marker={{}};
    for(const receiver of [undefined,null,1,x]) {{
        const cb=v=>{{assert.equal(v,receiver);return null}};
        assert.equal(m.select.call(receiver,cb),receiver);
        assert.equal(m.select.call(receiver,()=>y),y);
        assert.throws(()=>m.select.call(receiver,()=>{{throw marker}}),e=>e===marker);
    }}
    assert.equal(m.assign.call(x,()=>y,42),y);assert.equal(y.value,42);assert.ok(!('value' in x));
    assert.equal(m.assign.call(x,()=>null,9),x);assert.equal(x.value,9);
    const [first,inner,last]=m.keep.call(x,()=>y,z);
    assert.equal(first,y);assert.equal(inner.call(z),z);assert.equal(inner(),undefined);assert.equal(last,z);
    const self={{run(){{return this}}}},other={{run:self.run}};
    assert.equal(m.invoke.call(self),self);assert.equal(m.invoke.call(self,other),other);
    assert.equal(m.invoke.length,0);
}}
(async()=>{{await check({});await check({});}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/receiver-slot/source.js")).unwrap(),
                serde_json::to_string(&source).unwrap()
            );
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &script])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}\n{source}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn receiver_store_does_not_authorize_implicit_this_or_other_hidden_operands() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(common::fixture(
        &[96, 3, 97, 2, 96, 2, 100],
        0,
        4,
        &[],
        false,
    ))
    .unwrap();
    let result = abcde::decompile(&abc, &abc.methods[0], &isa).unwrap();
    common::execute(&result, "const x={},y={};assert.equal($FN.call(x,y),y);");
    for code in [
        &[96, 3, 97, 2, 111, 100][..],
        &[96, 3, 97, 0, 100],
        &[96, 3, 97, 1, 100],
    ] {
        let abc = Abc::parse(common::fixture(code, 0, 4, &[], false)).unwrap();
        assert!(abcde::decompile(&abc, &abc.methods[0], &isa).is_err());
    }
}
