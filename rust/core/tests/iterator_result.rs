use abcde::{
    abc::Abc,
    analysis::Index,
    ir::Stmt,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-result/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-result/o2.abc");

#[test]
fn iterator_break_results_survive_both_successful_close_paths() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_result&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        assert_eq!(
            index
                .statements
                .iter()
                .filter(|s| matches!(s.node.kind, Stmt::Break))
                .count(),
            4
        );
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const assert=require('node:assert/strict'), vm=require('node:vm');
async function load(source){{
    const m=new vm.SourceTextModule(source);await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}}
function observe(m,name,close,action){{
    const log=[], marker={{}}, other={{}}, initial={{}}, fallback={{}};
    const hit={{get value(){{log.push('value'); if(action==='value')throw marker;return initial}}}};
    let step=0;
    const input={{
        [Symbol.iterator](){{return this}},
        next(){{log.push('next');return step++===0 ? {{value:hit}} : {{done:true}}}},
        get return(){{
            log.push('lookup');
            if(close==='getter')throw other;
            if(close==='absent')return undefined;
            if(close==='null')return null;
            return function(){{
                assert.equal(this,input);log.push('close');
                if(close==='throw')throw other;
                return close==='primitive'?1:{{}};
            }}
        }}
    }};
    const test=x=>{{assert.equal(x,hit);log.push('test');if(action==='throw')throw marker;return action!=='miss'}};
    try {{
        const value=m[name](input,test,fallback);
        if(name==='two')return [log,'two',value[0]===hit,value[1]===initial];
        return [log,'result',value===hit,value===fallback,value===undefined];
    }}catch(e){{
        if(e===marker)return [log,'body'];
        if(e===other)return [log,'close'];
        assert.ok(e instanceof TypeError);return [log,'type'];
    }}
}}
(async()=>{{
    const a=await load({}),b=await load({});
    for(const name of ['find','pick','two'])for(const close of ['absent','null','getter','throw','primitive','object'])
        for(const action of ['hit','miss','value','throw'])
            assert.deepEqual(observe(b,name,close,action),observe(a,name,close,action),name+'/'+close+'/'+action);
    for(const limit of [0,2,9])assert.deepEqual(b.collect([1,2,3],limit),a.collect([1,2,3],limit));
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/iterator-result/source.js")).unwrap(),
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
fn mismatched_live_results_and_private_close_operands_are_rejected() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    for (name, pc, operand, value) in [
        ("find", 0x9d, 1, 8),
        ("find", 0x7e, 1, 1),
        ("pick", 0x73, 1, 7),
        ("pick", 0x92, 1, 0),
        ("pick", 0x73, 0, 11),
        ("collect", 0xa7, 1, 12),
    ] {
        let m = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(&format!("#{name}")))
            .unwrap();
        let mut code = m.code.as_ref().unwrap().decode(&isa).unwrap();
        code.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        let err = abcde::decompile_decoded(&abc, m, &code)
            .err()
            .unwrap_or_else(|| panic!("accepted {name} {pc:x}"));
        assert!(format!("{err:#}").contains("getiterator"), "{err:#}");
    }
}

#[test]
fn exhaustion_initializes_the_fallback_but_break_keeps_the_selected_item() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/iterator-split-exit/o0.abc").as_slice(),
        include_bytes!("fixtures/iterator-split-exit/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_split_exit&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = r#"
const vm=require('node:vm'), assert=require('node:assert/strict');
(async()=>{
    const m=new vm.SourceTextModule($SRC);
    await m.link(()=>assert.fail());await m.evaluate();
    const {choose}=m.namespace;
    const marker={},hit={},fallback={},log=[];
    function* items(fail=false) {
        try {yield 1;yield hit;log.push('end')}
        finally {log.push('close');if(fail)throw marker}
    }
    assert.deepEqual(choose(items(),x=>x===hit,fallback,false),[fallback,fallback]);
    assert.deepEqual(log,[]);
    assert.deepEqual(choose([],()=>true,fallback,true),[fallback,fallback]);
    const miss=choose(items(),()=>false,fallback,true);
    assert.equal(miss[0],fallback);assert.equal(miss[1],fallback);
    const found=choose(items(),x=>x===hit,fallback,true);
    assert.equal(found[0],hit);assert.equal(found[1],fallback);
    assert.throws(()=>choose(items(true),x=>x===hit,fallback,true),e=>e===marker);
    assert.deepEqual(log,['end','close','close','close']);
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SRC", &serde_json::to_string(&source).unwrap());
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
fn separate_break_and_done_edges_cannot_expose_the_iterator() {
    let abc = Abc::parse(include_bytes!("fixtures/iterator-split-exit/o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#choose"))
        .unwrap();
    let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
    for (pc, n, r) in [
        (0xc6, 1, 0),
        (0x94, 1, 0),
        (0x98, 0, 1),
        (0x9e, 0, 0xa2 - 0x9e),
    ] {
        let mut bad = code.clone();
        bad.iter_mut().find(|i| i.offset == pc).unwrap().operands[n].value = r;
        assert!(
            abcde::decompile_decoded(&abc, method, &bad).is_err(),
            "accepted {pc:x}"
        );
    }
}

#[test]
fn detached_break_results_match_the_successful_close_path() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/iterator-detached-break/o0.abc").as_slice(),
        include_bytes!("fixtures/iterator-detached-break/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_detached_break&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js=r#"
const vm=require('node:vm'), assert=require('node:assert/strict');
(async()=>{
    const m=new vm.SourceTextModule($SRC);
    await m.link(()=>assert.fail());await m.evaluate();
    const {choose}=m.namespace, mapped={}, other={}, marker={};
    for (const mode of ['absent','ok','throw','bad']) for(const hit of [true,false]){
        const log=[];
        let n=0;
        const items={
            [Symbol.iterator](){return this},
            next(){return {value:{ok:++n===2,value:other},done:n>2}},
            get return(){
                log.push('get');
                if(mode==='absent')return undefined;
                if(mode==='throw')throw marker;
                return function(){assert.equal(this,items);log.push('close');return mode==='ok'?{}:0};
            }
        };
        const run=()=>choose(items,()=>hit,()=>mapped);
        if(mode==='throw')assert.throws(run,e=>e===marker);
        else if(mode==='bad')assert.throws(run, TypeError);
        else assert.equal(run(),hit?mapped:other);
        assert.deepEqual(log,mode==='absent'||mode==='throw'?['get']:['get','close']);
        assert.equal(n,hit?1:2);
    }
})().catch(e=>{console.error(e);process.exitCode=1});
"#.replace("$SRC",&serde_json::to_string(&source).unwrap());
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
fn detached_result_must_match_and_rejoin_without_a_side_effect() {
    let abc =
        Abc::parse(include_bytes!("fixtures/iterator-detached-break/o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#choose"))
        .unwrap();
    let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
    for (pc, operand, value) in [(0x123, 1, 2), (0x125, 0, -2), (0x6b, 0, 0x108 - 0x6b)] {
        let mut bad = code.clone();
        bad.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, method, &bad).is_err(),
            "accepted {pc:x}"
        );
    }
}
