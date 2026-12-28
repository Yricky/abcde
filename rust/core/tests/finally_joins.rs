use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/finally-joins/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/finally-joins/o2.abc");

#[test]
fn pending_exception_survives_nested_cleanup_catches_user_values_and_await() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&finally_joins&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        let full = m.emit(ModuleFormat::EcmaScript).unwrap();
        let simple = m.simplified_source(ModuleFormat::EcmaScript).unwrap();
        assert_eq!(full.matches("let __abc_pending_").count(), 4);
        assert!(simple.matches("finally {").count() >= 2);
        for source in [full, simple] {
            let script = format!(
                r#"
const assert=require('node:assert/strict'), vm=require('node:vm');
async function load(src){{
    const m=new vm.SourceTextModule(src);await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}}
async function observe(m,name,value,flags) {{
    const log=[], cleanup={{}}, other={{}}, answer={{}}, fixed={{}};
    const run=()=>{{log.push('run');if(flags&1)throw value;return answer}};
    const recover=e=>{{assert.equal(e,value);log.push('recover');if(flags&2)throw other;return fixed}};
    const report=e=>{{assert.equal(e,cleanup);log.push('report');if(flags&2)throw other}};
    const finish=x=>{{log.push(['finish',x===answer?'answer':x===fixed?'fixed':x]);if(flags&4)throw cleanup}};
    const after=()=>{{log.push('after');if(flags&4)throw other}};
    try {{
        let result;
        if (name==='choose') result=m.choose(!(flags&2),run,finish,after);
        if (name==='keep') result=m.keep(run,recover,finish);
        if (name==='guarded') result=m.guarded(run,finish,report);
        if (name==='settle') result=await m.settle(async()=>{{await 0;return run()}},async x=>{{await 0;finish(x)}});
        return [log,'return',result===answer?'answer':result===fixed?'fixed':result];
    }} catch(e) {{
        if(e===cleanup)return [log,'cleanup'];
        if(e===other)return [log,'other'];
        assert.equal(e,value);return [log,'initial'];
    }}
}}
(async()=>{{
    const a=await load({}),b=await load({});
    for(const name of Object.keys(a))for(let flags=0;flags<8;flags++)
        for(const v of [undefined,null,false,Symbol(),{{valueOf(){{throw Error('unexpected conversion')}}}}])
            assert.deepEqual(await observe(b,name,v,flags),await observe(a,name,v,flags),name+'/'+flags);
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/finally-joins/source.js")).unwrap(),
                serde_json::to_string(&source).unwrap()
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--experimental-vm-modules", "-e", &script])
                    .output()
                    .unwrap();
            assert!(
                output.status.success(),
                "{}\n{source}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn neither_a_sibling_nor_a_nested_catch_can_observe_the_private_marker() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    for (name, pc, operand, value) in [
        ("choose", 0x06, 0, 0x2a - 0x06), // sibling enters the test
        ("choose", 0x32, 0, 0x34 - 0x32), // nonthrowing path enters the rethrow
        ("guarded", 0x27, 0, 1),          // handler reads pending
        ("guarded", 0x25, 0, 1),          // handler writes pending
        ("settle", 0x3f, 1, 6),           // copy the Hole to a user value
        ("settle", 0x41, 1, 7),           // replace the sentinel with the user result
    ] {
        let m = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(&format!("#{name}")))
            .unwrap();
        let mut ins = m.code.as_ref().unwrap().decode(&isa).unwrap();
        ins.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, m, &ins).is_err(),
            "accepted {name} {pc:x}"
        );
    }
}
