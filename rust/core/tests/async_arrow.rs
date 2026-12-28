//! Async arrows use the ordinary async protocol but preserve lexical receivers.
use abcde::{
    abc::Abc,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

#[test]
fn async_arrows_adopt_promises_preserve_lexical_receiver_and_are_not_constructable() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/async-arrow/o0.abc").as_slice(),
        include_bytes!("fixtures/async-arrow/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::recover_module(&abc, "&arrows&1", &isa).unwrap();
        assert_eq!(module.lowered.async_origins.len(), 4);
        assert_eq!(
            module
                .lowered
                .closures
                .iter()
                .filter(|c| c.function_kind == 6)
                .count(),
            4
        );
        for source in [
            module.emit(ModuleFormat::EcmaScript).unwrap(),
            module.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert_eq!(source.matches("async (").count(), 4, "{source}");
            let script = format!(
                r#"
const assert=require("node:assert/strict"),vm=require("node:vm");
async function check(source){{
 const m=new vm.SourceTextModule(source);await m.link(()=>assert.fail());await m.evaluate();
 const {{twice,empty,adder,capture}}=m.namespace;
 assert.equal(twice.name,'twice');assert.equal(twice.length,1);
 assert.equal(await twice(Promise.resolve(4)),8);
 const marker={{}};await assert.rejects(twice(Promise.reject(marker)),e=>e===marker);
 assert.equal(await empty({{then(resolve){{resolve(17)}}}}),17);
 const a=adder(1),b=adder(5);
 assert.equal(await a(Promise.resolve(2),3),6);assert.equal(await b(2,3),10);
 const receiver={{f(x){{assert.equal(this,receiver);return x+1}}}};
 const captured=capture.call(receiver);
 assert.equal(await captured.call({{}},11),12);
 for (const fn of [twice,empty,a,captured]) {{
   assert.throws(()=>Reflect.construct(fn,[]),TypeError);
   assert.equal(Object.hasOwn(fn,'prototype'),false);
 }}
}}
(async()=>{{await check({original});await check({generated});}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                original =
                    serde_json::to_string(include_str!("fixtures/async-arrow/source.js")).unwrap(),
                generated = serde_json::to_string(&source).unwrap()
            );
            let result =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--experimental-vm-modules", "-e", &script])
                    .output()
                    .unwrap();
            assert!(
                result.status.success(),
                "{}\n{source}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
}

#[test]
fn implicit_this_and_invalid_async_protocol_still_fail() {
    let isa = Isa::load().unwrap();
    for hidden in [false, true] {
        let mut abc = Abc::parse(include_bytes!("fixtures/async-arrow/o2.abc").to_vec()).unwrap();
        let method = abc
            .methods
            .iter_mut()
            .find(|m| m.name.ends_with("#twice"))
            .unwrap();
        let code = method.code.as_mut().unwrap();
        let v = code.decode(&isa).unwrap();
        let mut bytes = code.bytes.read().unwrap();
        if hidden {
            let arg = v.iter().find(|i| i.name == "lda").unwrap();
            bytes[arg.offset as usize + 1] = u8::try_from(code.num_vregs + 2).unwrap();
        } else {
            let carrier = v
                .iter()
                .find(|i| i.name == "asyncfunctionawaituncaught")
                .unwrap();
            bytes[carrier.offset as usize + 1] = 1;
        }
        code.bytes = bytes.into();
        let err = module::recover_module(&abc, "&arrows&1", &isa)
            .err()
            .unwrap();
        let category = if hidden {
            "unsupported_arrow_implicit"
        } else {
            "unsupported_async_protocol"
        };
        assert!(format!("{err:#}").contains(category), "{err:#}");
    }
}
