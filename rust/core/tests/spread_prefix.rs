use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/spread-prefix/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/spread-prefix/o2.abc");

#[test]
fn dense_prefix_evaluates_once_before_iteration_and_never_runs_the_array_iterator() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::recover_module(&abc, "&spread_prefix&1", &isa).unwrap();
        let index = Index::module(&module).unwrap();
        index.dataflow().unwrap();
        assert_eq!(
            index
                .calls
                .iter()
                .filter(|c| c.arguments_array.is_some())
                .count(),
            3
        );
        let full = module.emit(ModuleFormat::EcmaScript).unwrap();
        let simple = module.simplified_source(ModuleFormat::EcmaScript).unwrap();
        assert!(
            simple.contains("[42, ...arg1]") && simple.contains("[arg0(), ...arg1]"),
            "{simple}"
        );
        assert!(!simple.contains("[1]"));
        assert_eq!(full, module.emit(ModuleFormat::EcmaScript).unwrap());
        for source in [full, simple] {
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function check(src){{
    const mod=new vm.SourceTextModule(src);await mod.link(()=>assert.fail());await mod.evaluate();
    const m=mod.namespace, log=[], token={{}}, error={{}};
    const owner={{get call(){{log.push('lookup');return function(...args){{assert.equal(this,owner);log.push('call');return args}}}},
        get head(){{log.push('head');return token}}}};
    function next(){{log.push('next');return 2}}
    const iterable={{[Symbol.iterator](){{log.push('iterate');let i=2;return {{next(){{return {{value:++i,done:i>4}}}}}}}}}};
    const old=Array.prototype[Symbol.iterator];
    let result;
    try {{
        Array.prototype[Symbol.iterator]=()=>{{throw error}};
        result=m.compose(owner,next,iterable);
    }} finally {{Array.prototype[Symbol.iterator]=old}}
    assert.deepEqual(result,[token,2,3,4]);
    assert.deepEqual(log,['lookup','head','next','iterate','call']);
    assert.deepEqual(m.prefixed(token,'a😀'),['tag',token,'a','😀']);
    assert.deepEqual(m.maybe(token,null),[token]);
    assert.deepEqual(m.maybe(token,iterable),[token,3,4]);
    assert.deepEqual(m.forward(owner,1,2),[42,1,2]);
    assert.deepEqual(m.forwardOrEmpty(owner,undefined),[]);
    assert.deepEqual(m.forwardOrEmpty(owner,new Set([token])),[token]);
    const bad={{get [Symbol.iterator](){{throw error}}}};
    assert.equal(m.valuesOrFail(()=>token,bad,e=>e),error);
    assert.equal(m.valuesOrFail(()=>{{throw token}},bad,e=>e),token);
    assert.deepEqual(m.valuesOrFail(()=>token,iterable,()=>assert.fail()),[token,3,4]);
    log.length=0;assert.throws(()=>m.compose(owner,next,bad),e=>e===error);
    assert.deepEqual(log,['lookup','head','next']);
}}
(async()=>{{await check({});await check({});}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/spread-prefix/source.js")).unwrap(),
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
fn sparse_alias_and_observable_exception_paths_are_rejected() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    for (name, pc, value) in [
        ("compose", 0x12, 3),
        ("compose", 0x1b, 0),
        ("compose", 0x20, 1),
        ("compose", 0x17, 1),
        ("maybe", 0x19, 0),
        ("valuesOrFail", 0x25, 1),
    ] {
        let m = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(&format!("#{name}")))
            .unwrap();
        let mut code = m.code.as_ref().unwrap().decode(&isa).unwrap();
        let op = code.iter_mut().find(|i| i.offset == pc).unwrap();
        op.operands.last_mut().unwrap().value = value;
        let err = abcde::decompile_decoded(&abc, m, &code).err().unwrap();
        assert!(
            format!("{err:#}").contains("starrayspread"),
            "{name} {pc:x} {err:#}"
        );
    }
}
