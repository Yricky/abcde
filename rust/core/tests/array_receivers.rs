//! Private array literals across super guards and certified spread operations.
use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const FIXTURES: [&[u8]; 2] = [
    include_bytes!("fixtures/array-receivers/o0.abc"),
    include_bytes!("fixtures/array-receivers/o2.abc"),
];

#[test]
fn guards_and_suffix_writes_preserve_order_and_exception_timing() {
    let isa = Isa::load().unwrap();
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::recover_module(&abc, "&array_receivers&1", &isa).unwrap();
        Index::module(&module).unwrap().dataflow().unwrap();
        for source in [
            module.emit(ModuleFormat::EcmaScript).unwrap(),
            module.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
const log=[], marker={};
globalThis.ArrayBase=class {
    constructor(x){log.push('super'); this.x=x}
    get value(){log.push('get'); if(this.x===marker)throw marker; return this.x}
    read(){log.push('read'); return this.x + 1}
};
(async()=>{
    const m=new vm.SourceTextModule($SRC);
    await m.link(()=>assert.fail());await m.evaluate();
    const {Collector,suffix,prefixed}=m.namespace;
    assert.deepEqual(new Collector(3).items,[3,4]);
    assert.throws(()=>new Collector(marker),e=>e===marker);
    assert.deepEqual(log.splice(0),['super','get','read','super','get']);
    function* items(){log.push('spread');yield 2;log.push('done')}
    assert.deepEqual(suffix(items(),()=>{log.push('next');return 5}),[2,5,42]);
    assert.deepEqual(log.splice(0),['spread','done','next']);
    assert.deepEqual(prefixed(1,'😀',3),[1,'😀',3]);
    assert.deepEqual(suffix([],()=>0),[0,42]);
    const bad={get [Symbol.iterator](){throw marker}};
    assert.throws(()=>suffix(bad,()=>assert.fail()),e=>e===marker);
    assert.throws(()=>suffix([],()=>{throw marker}),e=>e===marker);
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

#[test]
fn arbitrary_keys_and_published_destinations_do_not_inherit_index_proof() {
    let isa = Isa::load().unwrap();
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#suffix"))
            .unwrap();
        let original = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let store = original
            .iter()
            .position(|i| i.name == "stownbyvalue")
            .unwrap();
        let array = original[store].operand(1).unwrap();
        let parameter = i64::from(method.code.as_ref().unwrap().num_vregs) + 3;
        for mutate_key in [true, false] {
            let mut changed = original.clone();
            if mutate_key {
                changed[store].operands[2].value = parameter;
            } else {
                // Let the intervening call consume the array as its callee.
                assert_eq!(changed[store - 2].name, "lda");
                changed[store - 2].operands[0].value = array;
            }
            let err = abcde::decompile_decoded(&abc, method, &changed)
                .err()
                .unwrap();
            assert!(
                format!("{err:#}").contains("unproven_own_property_receiver"),
                "{err:#}"
            );
        }
    }
}
