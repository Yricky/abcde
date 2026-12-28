use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;
const O0: &[u8] = include_bytes!("fixtures/super-lexical/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/super-lexical/o2.abc");
const RECORD: &str = "&super_lexical&1";

#[test]
fn lexical_super_keeps_the_original_home_and_the_dynamic_receiver() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::recover_module(&abc, RECORD, &isa).unwrap();
        let index = Index::module(&module).unwrap();
        index.dataflow().unwrap();
        for source in [
            module.emit(ModuleFormat::EcmaScript).unwrap(),
            module.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function run(src){{
    const log=[];
    globalThis.LexicalBase=class {{
        get read(){{log.push(this);return function(x){{return [this,x]}}}}
        set value(v){{this.saved=v}}
        get value(){{return this.saved}}
        static read(x){{return [this,x]}}
    }};
    const mod=new vm.SourceTextModule(src);await mod.link(()=>assert.fail());await mod.evaluate();
    const C=mod.namespace.Local, obj=new C(), other={{value:3}}, marker={{}};
    let f;
    assert.deepEqual(C.prototype.read.call(other,cb=>{{f=cb}}),[other,undefined]);
    assert.equal(f.call(null),3);assert.equal(log[0],other);
    const update=obj.setValue(17);assert.equal(update.call(other),17);
    const call=C.prototype.later.call(other,marker),nested=obj.nested()(42);
    assert.deepEqual(call.call(null),[other,marker]);
    assert.deepEqual(nested.call(other),[obj,42]);
    const inherited=C.inherited.call(other);
    assert.deepEqual(inherited.call(null),[other,42]);
    Object.setPrototypeOf(C.prototype,{{read(x){{return [x,this]}}}});
    Object.setPrototypeOf(C,{{read(x){{return [x,this]}}}});
    assert.deepEqual(call(),[marker,other]);assert.deepEqual(nested(),[42,obj]);
    assert.deepEqual(inherited(),[42,other]);
    Object.setPrototypeOf(C.prototype,null);
    assert.throws(call,TypeError);
}}
(async()=>{{await run({});await run({});}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/super-lexical/source.js")).unwrap(),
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
fn parameter_slots_and_nested_writes_do_not_establish_a_super_receiver() {
    let isa = Isa::load().unwrap();
    for (name, edit) in [
        ("#read", 0),
        ("#~@0>@2*#", 1),
        ("#~@0>@2*#", 2),
        ("#~@0>@2*#", 3),
    ] {
        let mut abc = Abc::parse(O2.to_vec()).unwrap();
        let method = abc
            .methods
            .iter_mut()
            .find(|m| m.name.ends_with(name))
            .unwrap();
        let code = method.code.as_mut().unwrap();
        let mut b = code.bytes.read().unwrap();
        match edit {
            0 => b[3] = 5, // seed a normal argument
            1 => b[1] = 0, // read the captured key as receiver
            2 => {
                b.splice(0..0, [0, 0x3d, 0x10]);
            } // write the parent's slot
            _ => {
                b.splice(2..2, [254, 7, 0]);
            } // ordinary receivers do not certify a derived guard
        }
        code.bytes = b.into();
        let err = module::recover_module(&abc, RECORD, &isa).err().unwrap();
        assert!(
            format!("{err:#}").contains("unsupported_super"),
            "{name}/{edit}: {err:#}"
        );
    }
}
