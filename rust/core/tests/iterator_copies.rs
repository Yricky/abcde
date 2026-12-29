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

#[test]
fn handler_backedges_preserve_distinct_loop_carried_updates() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/iterator-updates/o0.abc").as_slice(),
        include_bytes!("fixtures/iterator-updates/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_updates&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for e in &m.lowered.exception_origins {
            let code = abc.method(e.owner_method).unwrap().code.as_ref().unwrap();
            assert!(
                code.tries
                    .iter()
                    .any(|t| t.start == e.start && t.catches[0].handler_pc == e.handler)
            );
        }
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
(async()=>{
  const m=new vm.SourceTextModule($SRC);
  await m.link(()=>assert.fail());await m.evaluate();
  const {both,latest}=m.namespace;
  const log=[],marker={};
  const item=(first,x)=>({first,read(){log.push(x);if(x<0)throw marker;return x}});
  assert.deepEqual(both([]),[undefined,undefined]);
  assert.deepEqual(both([item(true,1),item(false,2),item(true,-3),item(false,-4)]),[1,2]);
  assert.deepEqual(log,[1,2,-3,-4]);
  assert.deepEqual(both([item(true,1),item(false,2),item(true,3),item(false,4)]),[3,4]);
  assert.equal(latest([{ok:true,value:1},{ok:false},{get ok(){throw marker}},{ok:true,value:3}],
     item=>{if(item.value===3)throw marker;return item.value}),1);
  function* rows(){try{yield {get first(){throw marker}}}finally{log.push('close')}}
  assert.throws(()=>both(rows()),e=>e===marker);
  assert.equal(log.at(-1),'close');
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SRC", &serde_json::to_string(&src).unwrap());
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
