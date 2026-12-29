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

const COPIES: &[u8] = include_bytes!("fixtures/finally-copies/o2.abc");

#[test]
fn finally_keeps_reused_result_registers_and_handles_continue() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/finally-copies/o0.abc").as_slice(),
        COPIES,
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&finally_copies&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js=r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function run(src){
    const module=new vm.SourceTextModule(src);await module.link(()=>assert.fail());await module.evaluate();
    const {read,collect,nested}=module.namespace;
    const log=[];
    for(const marker of [undefined, null, false, Symbol(), {valueOf(){assert.fail()}}]){
        for(let flags=0;flags<4;++flags) {
            const failure={},value={};
            const service={read(){log.push('read');if(flags&1)throw marker;return value},
                done(x){assert.equal(x,value);log.push('done');return x}};
            const finish=()=>{log.push('finish');if(flags&2)throw failure};
            const expected=flags&2?failure:marker;
            const result=nested(service,finish,(e,current)=>{
                assert.equal(e,expected);assert.equal(current,flags&1?null:value);log.push('caught');return 1;
            });
            assert.equal(result,flags?1:value);
            const work=read(service,async()=>finish());
            if(flags)await assert.rejects(work,e=>e===expected);else assert.equal(await work,value);
        }
    }
    const input=[{active:true,n:0},{active:false,n:1},{active:true,n:2}];
    const visit=x=>{log.push(['visit',x.n]);if(!x.n)throw null};
    log.push(collect(input,visit,x=>{log.push(['apply',x.n]);return x.n}));
    const final={};
    assert.throws(()=>collect(input,visit,()=>{throw final}),e=>e===final);
    return log;
}
(async()=>assert.deepEqual(await run($SRC),await run($ORIGINAL)))().catch(e=>{console.error(e);process.exitCode=1});
"#.replace("$SRC",&serde_json::to_string(&source).unwrap())
                .replace("$ORIGINAL",&serde_json::to_string(include_str!("fixtures/finally-copies/source.js")).unwrap());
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
fn the_old_temporary_must_be_copied_before_reuse_and_never_exposed() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(COPIES.to_vec()).unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#nested"))
        .unwrap();
    let raw = m.code.as_ref().unwrap().decode(&isa).unwrap();
    abcde::decompile_decoded(&abc, m, &raw).unwrap();
    for (pc, operand, value) in [
        (0x23, 0, 0),           // no pending assignment before the overwrite
        (0x25, 1, 0),           // still reading the private temporary
        (0x25, 1, 5),           // copy exposes the pending marker
        (0x25, 0, 5),           // overwrite the pending exception register
        (0x41, 0, 0x3c - 0x41), // reenter the private comparison
    ] {
        let mut changed = raw.clone();
        changed
            .iter_mut()
            .find(|i| i.offset == pc)
            .unwrap()
            .operands[operand]
            .value = value;
        assert!(
            abcde::decompile_decoded(&abc, m, &changed).is_err(),
            "accepted {pc:x}"
        );
    }
}

#[test]
fn terminal_async_returns_keep_both_live_cleanup_calls_and_drop_only_the_dead_copy() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/terminal-async-cleanup/o0.abc").as_slice(),
        include_bytes!("fixtures/terminal-async-cleanup/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&terminal_async_cleanup&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        // Three close awaits still exist in the bytecode. Only the two
        // inlined copies have reachable exception origins in the source.
        assert_eq!(m.lowered.async_origins[0].await_offsets.len(), 4);
        assert_eq!(m.lowered.exception_origins.len(), 3);
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert_eq!(source.matches("await ").count(), 3);
            let script = r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
(async()=>{
    const m=new vm.SourceTextModule($SRC);await m.link(()=>assert.fail());await m.evaluate();
    for (const fail of [false,true])for(const failClose of [false,true]){
        let n=0;
        const value={},file={async close(){assert.equal(this,file);n++;if(failClose)throw null}};
        const output=await m.namespace.closeAfter(async()=>{if(fail)throw value;return value},file);
        assert.equal(n,1);assert.equal(output,fail?undefined:value);
    }
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SRC", &serde_json::to_string(&source).unwrap());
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
