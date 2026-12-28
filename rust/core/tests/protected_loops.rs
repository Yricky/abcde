use abcde::{
    abc::Abc,
    analysis::Index,
    ir::Stmt,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

#[test]
fn loops_and_handlers_preserve_nested_break_return_and_throw_paths() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/protected-loops/o0.abc").as_slice(),
        include_bytes!("fixtures/protected-loops/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::recover_module(&abc, "&protected_loops&1", &isa).unwrap();
        let index = Index::module(&module).unwrap();
        index.dataflow().unwrap();
        assert_eq!(
            index
                .statements
                .iter()
                .filter(|s| matches!(s.node.kind, Stmt::While { .. }))
                .count(),
            4
        );
        assert_eq!(module.lowered.exception_origins.len(), 3);
        for source in [
            module.emit(ModuleFormat::EcmaScript).unwrap(),
            module.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const assert=require('node:assert/strict'), vm=require('node:vm');
async function load(source) {{
    const m=new vm.SourceTextModule(source);
    await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}}
function observe(ns,name,what,n) {{
    const log=[],err={{}},later={{}};
    let budget=120;
    function visit(i,j) {{
        if(--budget<=0) throw new Error('too many calls');
        log.push(['visit',i,j]);
        if(i===1 && (what==='visit' || what==='again'))throw err;
        if(name==='nested') return what==='stop' && i===2 && j===1;
        return what!=='stop' || i!==1;
    }}
    function failed(e) {{
        assert.equal(e,err);
        log.push('failed');
        if (what==='again')throw later;
    }}
    const items=new Proxy(Array.from({{length:n}},(_,i)=>i),{{get(a,k) {{
        if(--budget<=0) throw new Error('too many reads');
        log.push(k);
        if(what===k)throw err;
        return a[k];
    }}}});
    try {{
        const result=name==='nested'?ns.nested(n,visit):ns[name](items,visit,failed);
        return [log,result===err?'caught':result];
    }} catch(e) {{
        if(e===err || e===later)return [log,e===err?'uncaught':'second error'];
        throw e;
    }}
}}
(async()=>{{
    const orig=await load({}),out=await load({});
    for (const name of Object.keys(orig))
        for (const what of ['normal','1','length','visit','stop','again'])
            for(const n of [0,1,4])
                assert.deepEqual(observe(out,name,what,n),observe(orig,name,what,n),name+'/'+what);
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/protected-loops/source.js")).unwrap(),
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
