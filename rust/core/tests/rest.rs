#[allow(dead_code)]
mod common;
use abcde::{
    abc::Abc,
    analysis::{BindingKind, Index},
    context::ContextIndex,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/rest/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/rest/o2.abc");

#[test]
fn native_rest_preserves_arity_actual_count_captures_and_receiver() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&rest&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        assert_eq!(
            index
                .bindings
                .iter()
                .filter(|b| b.kind == BindingKind::RestParameter)
                .count(),
            9
        );
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#partition"))
            .unwrap();
        let single = abcde::decompile(&abc, method, &isa).unwrap();
        assert!(single.source.starts_with("\"use strict\";"));
        assert!(single.source.contains("arg0, ...arg1"));
        assert!(
            Index::method(&single.lowered)
                .unwrap()
                .bindings
                .iter()
                .any(|b| b.kind == BindingKind::RestParameter && b.name == "arg1")
        );
        let contexts = ContextIndex::build(&abc, &isa).unwrap();
        let ctx = contexts
            .contexts
            .iter()
            .find(|c| c.method == method.offset)
            .unwrap();
        let template = contexts.lower_template(&abc, &isa, &ctx.id).unwrap();
        assert!(
            Index::template(&template)
                .unwrap()
                .bindings
                .iter()
                .any(|b| b.kind == BindingKind::RestParameter)
        );
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert_eq!(source.matches("...arg").count(), 9);
            let script = format!(
                r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function check(source){{
    const mod=new vm.SourceTextModule(source);await mod.link(()=>assert.fail());await mod.evaluate();
    const m=mod.namespace, token={{}},marker={{}},x=Symbol();
    assert.equal(m.rest.length,0);assert.equal(m.partition.length,1);assert.equal(m.defaults.length,0);
    assert.equal(m.counted.length,2);assert.equal(m.later.length,1);
    assert.equal(m.Values.length,0);assert.equal(m.Values.prototype.pair.length,1);
    assert.deepEqual(m.rest(),[]);assert.notEqual(m.rest(token),m.rest(token));
    assert.deepEqual(m.counted(),[undefined,undefined,[],0]);
    assert.deepEqual(m.counted(1,2,3,undefined,x),[1,2,[3,undefined,x],5]);
    assert.deepEqual(m.defaults(undefined,x),[42,[x]]);
    assert.deepEqual(m.partition(1,token,x),{{first:1,others:[token,x]}});
    const fn=m.scoped((a,xs)=>[a,xs]);assert.equal(fn.length,1);assert.throws(()=>new fn(),TypeError);
    assert.deepEqual(fn(1,token,x),[1,[token,x]]);
    assert.deepEqual(await m.later(async()=>{{}},1,token),[1,token]);
    await assert.rejects(m.later(()=>{{throw marker}},1,2),e=>e===marker);
    const v=new m.Values(1,2);assert.deepEqual(v.xs,[1,2]);assert.deepEqual(v.pair(1,x),[1,[x]]);
    const saved=m.saved(token,x);assert.equal(saved(),saved());assert.deepEqual(saved(),[token,x]);
    const old=Array.prototype[Symbol.iterator];
    let xs;
    try {{
        Array.prototype[Symbol.iterator]=()=>{{throw marker}};
        xs=m.rest(token,x);
    }} finally {{Array.prototype[Symbol.iterator]=old}}
    assert.deepEqual(xs,[token,x]);
}}
(async()=>{{await check({});await check({});}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/rest/source.js")).unwrap(),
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
fn reject_wrong_arity_multiple_copies_backedges_and_raw_slot_observation() {
    let isa = Isa::load().unwrap();
    for code in [
        &[207, 1, 100][..], // start is after the last slot
        &[207, 0, 207, 0, 100],
        &[207, 0, 77, 254], // backedge
        &[96, 3, 207, 0, 100],
        &[207, 0, 97, 3, 100],
    ] {
        let abc = Abc::parse(common::fixture(code, 0, 4, &[], false)).unwrap();
        let err = abcde::decompile(&abc, &abc.methods[0], &isa).err().unwrap();
        assert!(
            format!("{err:#}").contains("unsupported_rest_parameters"),
            "{err:#}"
        );
    }
}

#[test]
fn wide_rest_uses_the_encoded_start_and_does_not_truncate_fixed_parameters() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(common::fixture(&[253, 11, 0, 1, 100], 0, 260, &[], false)).unwrap();
    let result = abcde::decompile(&abc, &abc.methods[0], &isa).unwrap();
    assert!(result.source.contains("arg255, ...arg256"));
    common::execute(
        &result,
        "assert.equal($FN.length,256);assert.deepEqual($FN(...Array(256),1,2),[1,2]);",
    );
}
