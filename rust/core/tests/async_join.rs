use abcde::{
    abc::Abc,
    analysis::Index,
    async_recovery,
    context::ContextIndex,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/async-join/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/async-join/o2.abc");

#[test]
fn resumed_await_follows_the_shared_or_loop_continuation() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&async_join&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        let index = ContextIndex::build(&abc, &isa).unwrap();
        for c in index.contexts.iter().filter(|c| c.role == "function") {
            let t = index.lower_template(&abc, &isa, &c.id).unwrap();
            assert_eq!(t.lowered.async_origins.len(), 1);
            Index::template(&t).unwrap().dataflow().unwrap();
        }
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = format!(
                r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function load(src) {{
    const m=new vm.SourceTextModule(src);
    await m.link(()=>assert.fail()); await m.evaluate(); return m.namespace;
}}
async function observe(ns,name,flag,what) {{
    const log=[],error={{}},after={{}};
    function read(n) {{
        log.push(['read',n]);
        if (log.length>20) throw Error('unexpected loop');
        if (what==='sync')throw error;
        return Promise.resolve().then(()=>{{log.push('microtask');if(what==='reject')throw error;return n}});
    }}
    function done(x) {{
        log.push(x===error?'caught':x===after?'again':x);
        if (what==='after' && x===3) throw after;
        return 8;
    }}
    try {{
        const p=name==='repeat'?ns.repeat(flag?5:0,read):ns[name](flag,read,done);
        log.push('sync');
        return [log,await p];
    }} catch(e) {{
        assert.ok(e===error || e===after);return [log,e===error?'error':'after'];
    }}
}}
(async()=>{{
    const a=await load({}),b=await load({});
    for(const name of Object.keys(a))for(const flag of [true,false])
        for(const what of ['ok','sync','reject','after'])
            assert.deepEqual(await observe(b,name,flag,what),await observe(a,name,flag,what),name+'/'+what);
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/async-join/source.js")).unwrap(),
                serde_json::to_string(&source).unwrap()
            );
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &js])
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
fn fulfillment_may_not_enter_a_protocol_or_read_the_resume_mode() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#after"))
        .unwrap();
    let ins = m.code.as_ref().unwrap().decode(&isa).unwrap();
    let pos = |pc| ins.iter().position(|i| i.offset == pc).unwrap();
    let recovered = async_recovery::recover(m, &ins).unwrap();
    assert!(
        recovered
            .instructions
            .iter()
            .any(|i| i.name == "jmp" && abcde::cfg::jump_target(i).ok() == Some(0x55))
    );
    for target in [0, 0x19, 0x2c, 0x3e, 0x63, 0x6e, 0x71] {
        let mut changed = ins.clone();
        changed[pos(0x2a)].operands[0].value = target - 0x2a;
        assert!(
            async_recovery::recover(m, &changed).is_err(),
            "accepted {target:x}"
        );
    }
    let mut changed = ins.clone();
    let mut load = ins[pos(0x25)].clone();
    load.operands[0].value = ins[pos(0x23)].operand(0).unwrap();
    load.offset = 0x55;
    changed[pos(0x55)] = load;
    assert!(async_recovery::recover(m, &changed).is_err());
}
