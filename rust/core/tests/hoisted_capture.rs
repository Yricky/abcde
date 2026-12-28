use abcde::{
    abc::Abc,
    context::ContextIndex,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

#[test]
fn declaration_run_initializes_siblings_before_the_first_possible_call() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/hoisted-capture/o0.abc").as_slice(),
        include_bytes!("fixtures/hoisted-capture/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::recover_module(&abc, "&hoisted_capture&1", &isa).unwrap();
        let index = ContextIndex::build(&abc, &isa).unwrap();
        let even = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#even"))
            .unwrap();
        let context = index
            .contexts
            .iter()
            .find(|c| c.method == even.offset)
            .unwrap();
        let frames = context.capture.facts();
        let frame = frames.last().unwrap();
        assert!(frame.initialized_slots.is_empty());
        let store = frame.initialized_before_call[&0];
        let creator = abc.method(frame.owner_method).unwrap();
        let code = creator.code.as_ref().unwrap().decode(&isa).unwrap();
        let init = code.iter().find(|i| i.offset == store).unwrap();
        assert_eq!(init.name, "stlexvar");
        assert_eq!(init.operand(1).unwrap(), 0);
        let template = index.lower_template(&abc, &isa, &context.id).unwrap();
        assert_eq!(
            template
                .context
                .capture
                .facts()
                .last()
                .unwrap()
                .initialized_before_call[&0],
            store
        );

        for source in [
            include_str!("fixtures/hoisted-capture/source.js").to_owned(),
            module.emit(ModuleFormat::EcmaScript).unwrap(),
            module.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const assert = require("node:assert/strict"), vm = require("node:vm");
(async () => {{
    const mod = new vm.SourceTextModule({});
    await mod.link(() => assert.fail()); await mod.evaluate();
    const {{via, parity, factory}} = mod.namespace;
    assert.equal(via(41), 42);
    const even = parity();
    for (let n = 0; n <= 20; ++n) assert.equal(even(n), n % 2 === 0);
    const a = factory(), b = factory();
    assert.deepEqual([a(), b(), a(), a(), b()], [0, 0, 1, 2, 1]);
}})().catch(e=>{{ console.error(e); process.exitCode = 1; }});
"#,
                serde_json::to_string(&source).unwrap()
            );
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &script])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
