use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

#[test]
fn terminal_try_bodies_keep_only_the_exclusive_handler_prefix() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/handler-continuations/o0.abc").as_slice(),
        include_bytes!("fixtures/handler-continuations/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&handler_continuations&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        assert_eq!(m.lowered.exception_origins.len(), 5);
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert_eq!(source.matches("catch (").count(), 5);
            assert!(!source.contains("__abc_pc"));
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function load(src){{
    const m=new vm.SourceTextModule(src);await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}}
async function run(m){{
    const log=[], err={{}}, second={{}}, final={{}};
    const bad=()=>{{log.push('bad');throw err}};
    const ok=()=>{{log.push('ok');return 42}};
    const report=e=>{{assert.equal(e,err);log.push('caught')}};
    const after=()=>{{log.push('after');return 1}};
    const throws=()=>{{throw final}};
    for(const enabled of [false,true])for(const f of [ok,bad]){{
        log.push(m.silent(enabled,f,after),m.fallback(enabled,f,report,after));
    }}
    assert.throws(()=>m.silent(true,bad,throws),e=>e===final);
    assert.throws(()=>m.fallback(true,bad,throws,after),e=>e===final);
    assert.throws(()=>m.fallback(false,bad,report,throws),e=>e===final);
    for (const success of [0,1,2,3]) {{
        log.push(await m.retry(i=>{{
            log.push(['attempt',i]);
            if(i===success)return Promise.resolve(10+i);
            if(i===0)throw err;
            return Promise.reject(err);
        }},(e,i)=>{{assert.equal(e,err);log.push(['retry',i])}}));
    }}
    await assert.rejects(m.retry(bad,throws),e=>e===final);
    const notify=x=>log.push(x===second?'second':x);
    assert.equal(m.nested(ok,throws,throws,after),1);
    assert.equal(m.nested(bad,report,notify,after),1);
    assert.equal(m.nested(bad,e=>{{report(e);throw second}},notify,after),1);
    assert.throws(()=>m.nested(bad,report,throws,after),e=>e===final);
    assert.throws(()=>m.nested(bad,report,notify,throws),e=>e===final);
    return log;
}}
(async()=>assert.deepEqual(await run(await load({})), await run(await load({}))))()
    .catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(&source).unwrap(),
                serde_json::to_string(include_str!("fixtures/handler-continuations/source.js"))
                    .unwrap()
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
fn a_terminal_try_does_not_own_its_catch_and_finally_join() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/terminal-cleanup/o0.abc").as_slice(),
        include_bytes!("fixtures/terminal-cleanup/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&terminal_cleanup&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function load(src){
    const m=new vm.SourceTextModule(src);await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}
async function observe(m,name,flags,value){
    const log=[], reported={}, cleanup={}, result={};
    const read=()=>{log.push('read');if(flags&1)throw value;return result};
    const report=e=>{assert.equal(e,value);log.push('report');if(flags&2)throw reported};
    const finish=()=>{log.push('finish');if(flags&4)throw cleanup};
    try {
        const x=name==='close'?m.close(read,report,finish):
            await m.deferred(async()=>read(),async e=>report(e),async()=>finish());
        return [log,x===result?'success':x];
    } catch(e) {
        if(e===cleanup)return [log,'cleanup'];
        assert.equal(e,reported);return [log,'report'];
    }
}
(async()=>{
    const a=await load($ORIGINAL),b=await load($SOURCE);
    for (const name of ['close','deferred'])for(let flags=0;flags<8;flags++){
        // On an early return es2abc also protects the inlined await.
        // Its rejection follows the serialized table, unlike native JS.
        if(name==='deferred' && (flags&5)===4)continue;
        for (const value of [null,undefined,false,{},Symbol()])
            assert.deepEqual(await observe(b,name,flags,value),await observe(a,name,flags,value));
    }
    const order=[], failure={}, secondary={};
    await assert.rejects(b.deferred(async()=>{order.push('read');return 42},
      async err=>{assert.equal(err,failure);order.push('report');throw secondary},
      async()=>{order.push('cleanup');if(order.length===2)throw failure}),e=>e===secondary);
    assert.deepEqual(order,['read','cleanup','report','cleanup']);
})().catch(e=>{console.error(e);process.exitCode=1});
"#
                .replace("$ORIGINAL",&serde_json::to_string(include_str!("fixtures/terminal-cleanup/source.js")).unwrap())
                .replace("$SOURCE",&serde_json::to_string(&source).unwrap());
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
fn success_and_catch_can_leave_the_same_iteration_by_distinct_edges() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/split-catch-exits/o0.abc").as_slice(),
        include_bytes!("fixtures/split-catch-exits/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&split_catch_exits&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        index.values().unwrap().call_origins().unwrap();
        assert_eq!(
            m.lowered
                .exception_origins
                .iter()
                .filter(|o| o.proof.contains("split-catch-exit"))
                .count(),
            5
        );
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script=r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function run(src) {
    const m=new vm.SourceTextModule(src);await m.link(()=>assert.fail());await m.evaluate();
    const {filter,each,retry,ordered}=m.namespace, log=[], cause={}, other={};
    function read(x){log.push(['read',x]);if(x%2)throw cause;return x+1}
    function report(e){assert.equal(e,cause);log.push('catch')}
    function use(v){log.push(['write',v])}
    filter([1,2,3,4],read,report,use);
    assert.throws(()=>filter([2],read,()=>assert.fail(),()=>{throw other}),e=>e===other);
    for (const which of ['ok','catch','use']) {
        let closed=0;
        function *items(){try{yield 1;yield 2;yield 3;yield 4}finally{closed++}}
        const work=each(items(),async x=>read(x),e=>{
            report(e);if(which==='catch')throw other;
        },v=>{use(v);if(which==='use')throw other});
        if(which==='ok')await work;else await assert.rejects(work,e=>e===other);
        assert.equal(closed,1);
    }
    for (const stop of [0,1,2,3])for(const early of [false,true]) {
        log.push(await retry(async i=>{log.push(['try',i]);if(i<stop)throw cause;return i},
            e=>{report(e);return early},()=>-1));
    }
    let n=0;
    const value=await ordered(23,async v=>{
        assert.equal(v,23);++n;
        if(n===1)throw cause;
        if(n===2)return {skip:true};
        if(n===3)return {get value(){throw cause}};
        return {value:n};
    },async v=>{if(v===4)throw cause;return v+1},report,v=>v);
    assert.equal(value,6);
    return log;
}
(async()=>assert.deepEqual(await run($SRC),await run($ORIGINAL)))().catch(e=>{console.error(e);process.exitCode=1});
"#
                .replace("$ORIGINAL",&serde_json::to_string(include_str!("fixtures/split-catch-exits/source.js")).unwrap())
                .replace("$SRC",&serde_json::to_string(&src).unwrap());
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &script])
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
