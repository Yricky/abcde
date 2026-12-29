use abcde::{
    abc::Abc,
    analysis::Index,
    async_recovery,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/async-snapshots/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/async-snapshots/o2.abc");

#[test]
fn async_snapshots_preserve_first_match_close_errors_and_reject_timing() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&async_snapshots&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function load(src){{
    const m=new vm.SourceTextModule(src);await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}}
async function observe(m,mode,failClose){{
    const log=[], marker={{}}, other={{}}, token={{}};
    const read=x=>{{log.push(x);if(mode==='throw')throw marker;
        return Promise.resolve().then(()=>{{log.push('resume');if(mode==='reject')throw marker;return mode==='yes'&&x===2}})}};
    const service={{read,other(v){{assert.equal(this,service);log.push('other');return v}},failed(e){{assert.equal(this,service);assert.equal(e,marker);log.push('failed');return -1}}}};
    function* input(){{try{{yield 1;yield 2;yield 3;log.push('exhaust')}}finally{{log.push('close');if(failClose)throw other}}}}
    const promise=m.first(input(),read);log.push('start');
    try {{log.push(await promise)}}catch(e){{if(e===other)log.push('close failed');else{{assert.equal(e,marker);log.push('body failed')}}}}
    log.push(await m.early(service,2,(e,x)=>{{assert.equal(e,marker);assert.equal(x,2);return 9}}));
    log.push(await m.receiver.call(service,2));
    assert.equal(await m.first([token],async x=>x===token),token);
    return log;
}}
(async()=>{{
    const a=await load({}),b=await load({});
    for(const mode of ['throw','reject','yes','no'])for(const failClose of [false,true])
        assert.deepEqual(await observe(b,mode,failClose),await observe(a,mode,failClose));
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/async-snapshots/source.js")).unwrap(),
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
fn only_local_copies_without_external_entries_can_follow_resolve() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#first"))
        .unwrap();
    let code = m.code.as_ref().unwrap().decode(&isa).unwrap();
    let recovered = async_recovery::recover(m, &code).unwrap();
    for pc in [0x1ce, 0x1d0, 0x1d2, 0x1d4] {
        assert!(recovered.origin.removed_offsets.contains(&pc));
        assert_eq!(
            recovered
                .instructions
                .iter()
                .find(|i| i.offset == pc)
                .unwrap()
                .name,
            "nop"
        );
    }
    for (pc, operand, value) in [
        (0x1d0, 0, 22),
        (0x1d0, 1, 19),
        (0x1cc, 0, 7),
        (0xc5, 0, 0x1d0 - 0xc5),
    ] {
        let mut bad = code.clone();
        bad.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(async_recovery::recover(m, &bad).is_err(), "accepted {pc:x}");
    }
    let mut bad = code.clone();
    bad.iter_mut().find(|i| i.offset == 0x1d0).unwrap().name = "callarg0".into();
    assert!(async_recovery::recover(m, &bad).is_err());
}

#[test]
fn prior_equalities_must_hold_before_the_await_on_every_path() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#first"))
        .unwrap();
    let mut ins = method.code.as_ref().unwrap().decode(&isa).unwrap();
    // Remove the redundant pair of refreshes after the callback.
    // The saves at 0x54 and 0x56 must now survive the call.
    let nop = |ins: &mut [abcde::isa::Instruction], pc| {
        let i = ins.iter_mut().find(|i| i.offset == pc).unwrap();
        assert_eq!(i.name, "mov");
        i.name = "nop".into();
        i.operands.clear();
    };
    nop(&mut ins, 0x61);
    nop(&mut ins, 0x63);
    async_recovery::recover(method, &ins).unwrap();
    for pc in [0x54, 0x56] {
        let mut bad = ins.clone();
        nop(&mut bad, pc);
        assert!(
            async_recovery::recover(method, &bad).is_err(),
            "accepted {pc:x}"
        );
    }
    let mut bad = ins;
    // A clobber of the original source after a valid earlier save
    // invalidates the equality even though all later refreshes match.
    let i = bad.iter_mut().find(|i| i.offset == 0x61).unwrap();
    i.name = "mov".into();
    i.operands = isa.decode(&[0x44, 0x76]).unwrap().remove(0).operands;
    assert!(async_recovery::recover(method, &bad).is_err());
}
