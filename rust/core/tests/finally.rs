use abcde::{
    abc::Abc,
    analysis::Index,
    context::ContextIndex,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/finally/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/finally/o2.abc");

#[test]
fn completion_keeps_arbitrary_thrown_values_and_cleanup_effect_order() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&cleanup&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        let contexts = ContextIndex::build(&abc, &isa).unwrap();
        assert_eq!(contexts.contexts.len(), 5, "{:?}", contexts.diagnostics);
        for c in contexts.contexts.iter().filter(|c| c.role == "function") {
            let template = contexts.lower_template(&abc, &isa, &c.id).unwrap();
            Index::template(&template).unwrap().dataflow().unwrap();
        }
        let full = m.emit(ModuleFormat::EcmaScript).unwrap();
        let simple = m.simplified_source(ModuleFormat::EcmaScript).unwrap();
        assert_eq!(simple.matches("finally {").count(), 3);
        assert_eq!(simple.matches("let __abc_pending_").count(), 1);
        assert_eq!(full.matches("let __abc_pending_").count(), 4);
        assert_eq!(m.emit(ModuleFormat::EcmaScript).unwrap(), full);
        for source in [full, simple] {
            let script = format!(
                r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function load(src) {{
    const mod=new vm.SourceTextModule(src);await mod.link(()=>assert.fail());await mod.evaluate();return mod.namespace;
}}
async function observe(ns,name,value,scenario,fail) {{
    const log=[],recovered={{}},cleanup={{}},answer={{}};
    function run() {{
        log.push('run');
        if(scenario==='throw' || scenario==='recover')throw value;
        if(scenario==='reject')return Promise.reject(value);
        return answer;
    }}
    function recover(e) {{
        log.push('recover');assert.equal(e,value);
        if(scenario==='recover')throw recovered;
    }}
    function finish() {{log.push('finish');if(fail)throw cleanup}}
    try {{
        const v=await (name==='cleanup'||name==='returned'?ns[name](run,finish):ns[name](run,recover,finish));
        return [log,'normal',v===answer?'answer':v];
    }} catch(e) {{
        if(e===cleanup)return [log,'cleanup'];
        if(e===recovered)return [log,'recovered'];
        assert.equal(e,value);return [log,'original'];
    }}
}}
(async()=>{{
    const a=await load({}),b=await load({});
    for (const name of Object.keys(a)) for(const fail of [true,false])
      for (const scenario of ['normal','throw','recover','reject']) {{
        if (scenario==='reject' && name!=='settled')continue;
        for(const value of [undefined,null,0,false,Symbol(),{{valueOf(){{throw Error('coerced')}}}}]) {{
            const actual=await observe(b,name,value,scenario,fail);
            if(name==='returned' && scenario==='normal' && fail) {{
                // Both compiler fixtures inline finish before the return,
                // inside the inner protected interval. Its throw reaches
                // the exceptional copy, which calls finish again.
                assert.deepEqual(actual,[['run','finish','finish'],'cleanup']);
            }} else {{
                assert.deepEqual(actual,await observe(a,name,value,scenario,fail),name+'/'+scenario);
            }}
        }}
      }}
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/finally/source.js")).unwrap(),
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
fn completion_rejects_jumps_past_stores_scratch_escape_and_changed_rethrows() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#cleanup"))
        .unwrap();
    let code = m.code.as_ref().unwrap().decode(&isa).unwrap();
    let pos = |pc| code.iter().position(|i| i.offset == pc).unwrap();
    for (pc, operand, r) in [
        (0x08, 0, 0x19 - 0x08), // bypass the normal marker
        (0x08, 0, 0x26 - 0x08), // enter the comparison
        (0x13, 1, 0),           // incorrect pending store
        (0x15, 0, 0x23 - 0x15), // skip user cleanup
        (0x17, 0, 0),           // catch saved elsewhere
        (0x1f, 0, 1),           // expose pending value to user code
        (0x24, 0, 1),           // overwrite pending
        (0x28, 1, 2),           // compare a stale register
        (0x2d, 0, 0),           // throw the sentinel
    ] {
        let mut changed = code.clone();
        changed[pos(pc)].operands[operand].value = r;
        assert!(
            abcde::decompile_decoded(&abc, m, &changed).is_err(),
            "accepted {pc:x}"
        );
    }
}
