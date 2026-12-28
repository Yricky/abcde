use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

#[test]
fn initializers_and_per_branch_updates_survive_native_iteration() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/iterator-copies/o0.abc").as_slice(),
        include_bytes!("fixtures/iterator-copies/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_copies&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function load(src) {{
    const m=new vm.SourceTextModule(src);
    await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}}
function observe(fn,values,fail) {{
    const log=[],err={{}};
    const input=values.map((v,i)=>({{id:i,get weight(){{log.push(i);if(fail===i)throw err;return v}}}}));
    function* iter(){{try{{yield* input}}finally{{log.push('closed')}}}}
    try{{
        const out=fn(iter());
        return [log,typeof out==='object'?out.id:out];
    }}catch(e){{assert.equal(e,err);return [log,'failed']}}
}}
(async()=>{{
    const a=await load({}),b=await load({});
    for (const fn of ['sum','best']) for(const fail of [-1,0,1,2])
        for (const values of [[],[0],[1,1,1],[1,3,2,7,0],[-1,-3,0],[2,'1','4']])
            assert.deepEqual(observe(b[fn],values,fail),observe(a[fn],values,fail));
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/iterator-copies/source.js")).unwrap(),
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
fn updates_may_not_access_or_clobber_private_iterator_state() {
    let abc = Abc::parse(include_bytes!("fixtures/iterator-copies/o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    for (name, pc) in [("#sum", 0x1f), ("#best", 0x30)] {
        let method = abc.methods.iter().find(|m| m.name.ends_with(name)).unwrap();
        let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let pos = code.iter().position(|i| i.offset == pc).unwrap();
        assert_eq!(code[pos].name, "mov");
        for n in 0..2 {
            let mut bad = code.clone();
            bad[pos].operands[n].value = 1;
            let err = abcde::decompile_decoded(&abc, method, &bad).err().unwrap();
            assert!(format!("{err:#}").contains("iterator state"), "{err:#}");
        }
    }
}
