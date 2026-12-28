use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/spread-index/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/spread-index/o2.abc");

#[test]
fn hoisted_zero_flows_over_calls_branches_and_backedges() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&spread_index&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        assert_eq!(
            index
                .calls
                .iter()
                .filter(|c| c.arguments_array.is_some() && c.invocation.unwrap().opcode == "apply")
                .count(),
            3
        );
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function check(source){{
    const mod=new vm.SourceTextModule(source);await mod.link(()=>assert.fail());await mod.evaluate();
    const m=mod.namespace, log=[], marker={{}};
    const receiver={{add(...xs){{assert.equal(this,receiver);log.push(xs)}}}};
    m.twice([],[],receiver);m.twice([1],[2,3],receiver);m.twice([],'hello',receiver);
    m.collect([[],[4,5],new Set([6,7])],(...xs)=>log.push(xs));
    assert.deepEqual(log,[[1],[2,3],['h','e','l','l','o'],[],[4,5],[6,7]]);
    assert.equal(m.when(false,null),null);assert.deepEqual(m.when(true,'😀abc'),['😀','a','b','c']);
    const bad={{length:1,get [Symbol.iterator](){{throw marker}}}};
    assert.throws(()=>m.twice(bad,[8],receiver),e=>e===marker);assert.equal(log.length,6);
}}
check({}).catch(e=>{{console.error(e);process.exitCode=1}});
"#,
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
fn changing_index_on_one_incoming_edge_invalidates_the_proof() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    for (name, pc) in [("collect", 0x33), ("twice", 0x1c)] {
        let m = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(&format!("#{name}")))
            .unwrap();
        let mut code = m.code.as_ref().unwrap().decode(&isa).unwrap();
        let store = code.iter_mut().find(|i| i.offset == pc).unwrap();
        assert_eq!(store.name, "sta");
        store.operands[0].value = 0;
        let err = abcde::decompile_decoded(&abc, m, &code).err().unwrap();
        assert!(format!("{err:#}").contains("starrayspread"), "{err:#}");
    }
}
