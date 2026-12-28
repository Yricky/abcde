use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/constructor-capture/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/constructor-capture/o2.abc");
const RECORD: &str = "&constructor_capture&1";

#[test]
fn derived_arrows_read_the_bound_receiver_through_owned_environments() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, RECORD, &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function run(source){{
    const marker={{}},shared={{value:17}};
    let mode;
    globalThis.ReceiverBase=class {{
        constructor(value){{
            if(mode==='throw')throw marker;
            if(mode==='replace')return shared;
            this.target=new.target;this.value=value;this.argc=arguments.length;
        }}
        combine(f){{return this.value+f()}}
    }};
    const mod=new vm.SourceTextModule(source);await mod.link(()=>assert.fail());await mod.evaluate();
    const m=mod.namespace;
    class Child extends m.Generated{{}}
    const child=new Child(1,undefined,3);
    assert.equal(child.target,Child);assert.equal(child.argc,3);assert.equal(child.read.call(null),1);
    const second=new m.Generated(2);
    child.value=9;assert.equal(child.read(),9);assert.equal(second.read(),2);
    const nested=new m.Nested(10);const one=nested.make(1),two=nested.make(2);
    nested.value=7;assert.equal(one(),8);assert.equal(two(),9);
    assert.equal(new m.Chained(4).make(8),12);
    mode='replace';
    assert.equal(new m.Generated(3),shared);assert.equal(shared.read(),17);
    assert.equal(new m.Nested(4),shared);assert.equal(shared.make(11)(),28);
    mode='throw';
    assert.throws(()=>new m.Generated(9),e=>e===marker);
    assert.throws(()=>new m.Nested(9),e=>e===marker);
}}
(async()=>{{await run({});await run({});}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/constructor-capture/source.ts"))
                    .unwrap(),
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
fn only_a_certified_receiver_allows_the_guard_to_be_removed() {
    let isa = Isa::load().unwrap();
    for (name, byte, replacement) in [
        ("#Generated", 4, 5),    // argument instead of the initial hidden receiver
        ("#Generated", 9, 3),    // new.target instead of the constructor
        ("#Generated", 0x12, 1), // wrong result snapshot
        ("#~@2=@2*#", 0x0e, 0),  // an ordinary slot in the new local frame
    ] {
        let mut abc = Abc::parse(O2.to_vec()).unwrap();
        let c = abc
            .methods
            .iter_mut()
            .find(|m| m.name.ends_with(name))
            .unwrap()
            .code
            .as_mut()
            .unwrap();
        let mut bytes = c.bytes.read().unwrap();
        assert_ne!(bytes[byte], replacement);
        bytes[byte] = replacement;
        c.bytes = bytes.into();
        let err = module::recover_module(&abc, RECORD, &isa).err().unwrap();
        assert!(
            format!("{err:#}").contains("unsupported_super"),
            "{name} {byte:x} {err:#}"
        );
    }
}
