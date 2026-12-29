use abcde::{
    abc::Abc,
    analysis::Index,
    async_recovery,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O2: &[u8] = include_bytes!("fixtures/async-parameters/o2.abc");
const RECORD: &str = "&async_parameters&1";

#[test]
fn fulfillment_updates_only_the_selected_parameters_and_rejection_does_not_resume() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/async-parameters/o0.abc").as_slice(),
        O2,
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, RECORD, &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js=r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
(async()=>{
 const m=new vm.SourceTextModule($SRC);await m.link(()=>assert.fail());await m.evaluate();
 const {choose,capture,replace}=m.namespace;
 const add=async(a,b)=>a+b;
 assert.deepEqual(await choose(add,1,2,3,4),[6,2,3,3]);
 assert.deepEqual(await choose(add,0,2,3,4),[0,2,3,2]);
 assert.deepEqual(await choose(add,1,2,3,0),[3,2,3,0]);
 const error={}, log=[];
 await assert.rejects(choose((a,b)=>{log.push(a);return Promise.reject(error)},1,2,3,4),e=>e===error);
 assert.deepEqual(log,[1]);
 const read=await capture(async f=>{assert.equal(f(),undefined);return 9});
 assert.equal(read(),9);
 assert.equal(await replace(async x=>({id:x}),7),7);
})().catch(e=>{console.error(e);process.exitCode=1});
"#.replace("$SRC",&serde_json::to_string(&src).unwrap());
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &js])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}\n{src}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn implicit_registers_and_invalid_slots_are_never_scratch() {
    let mut abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#choose"))
        .unwrap();
    let code = method.code.as_ref().unwrap();
    let ins = code.decode(&isa).unwrap();
    let at = ins
        .iter()
        .position(|i| i.name == "asyncfunctionawaituncaught")
        .unwrap();
    assert!(ins[at + 4].operand(0).unwrap() >= i64::from(code.num_vregs + 3));
    for n in [0, 1, 2, code.num_args] {
        let mut bad = ins.clone();
        for pos in [at + 4, at + 11] {
            bad[pos].operands[0].value = i64::from(code.num_vregs + n);
        }
        assert!(async_recovery::recover(method, &bad).is_err());
    }
    // Move the private lexical initialization before enter, preserving
    // instruction lengths, handler boundary and the order of user effects.
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#capture"))
        .unwrap();
    let mut ops = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let enter = ops
        .iter()
        .position(|i| i.name == "asyncfunctionenter")
        .unwrap();
    assert_eq!(ops[enter + 2].name, "ldundefined");
    let start = ops[enter].offset;
    ops[enter..enter + 4].rotate_left(2);
    let mut pc = start;
    for i in &mut ops[enter..enter + 4] {
        i.offset = pc;
        pc += i.size;
    }
    let owner = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#capture"))
        .unwrap();
    let region = owner.code.as_mut().unwrap().tries.last_mut().unwrap();
    region.start += 3;
    region.length -= 3;
    async_recovery::recover(owner, &ops).unwrap();
    for n in [0, 1] {
        let mut bad = ops.clone();
        bad[enter + 1].operands[n].value = 1;
        assert!(async_recovery::recover(owner, &bad).is_err());
    }
}
