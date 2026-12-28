use abcde::{
    abc::Abc,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/async-capture/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/async-capture/o2.abc");

#[test]
fn prelude_environment_survives_await_and_rejection() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&async_capture&1", &isa).unwrap();
        assert_eq!(m.lowered.async_origins.len(), 2);
        let origin = &m.lowered.async_origins[0];
        assert_eq!(origin.await_offsets.len(), 1);
        assert!(
            m.lowered
                .lexical_slots
                .iter()
                .any(|slot| slot.owner_method == origin.owner_method
                    && slot.environment_offset < origin.enter_offset)
        );
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const assert=require('node:assert/strict'), vm=require('node:vm');
async function observe(source) {{
 const mod=new vm.SourceTextModule(source);
 await mod.link(()=>assert.fail()); await mod.evaluate();
 const {{capture, snapshot}}=mod.namespace;
 const receiver={{}}, obj={{}};
 const check = read => {{ const pair=read();assert.equal(pair[0],receiver);assert.equal(pair[1],obj); }};
 const read=await snapshot.call(receiver,obj,check);
 check(read);
 let saved, resolve;
 const p=capture(3, read=>{{saved=read; return new Promise(r=>resolve=r)}});
 assert.equal(saved(),3);
 const other=await capture(4, read=>read()+1);
 assert.equal(other(),5); assert.equal(saved(),3);
 resolve(9);
 assert.equal(await p,saved);assert.equal(saved(),9);assert.equal(other(),5);
 const marker={{}}; let failed;
 await assert.rejects(capture(12,read=>{{failed=read;return Promise.reject(marker)}}),e=>e===marker);
 assert.equal(failed(),12);
 await assert.rejects(capture(4,()=>{{throw marker}}),e=>e===marker);
}}
(async()=>{{await observe({original}); await observe({generated});}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                original = serde_json::to_string(include_str!("fixtures/async-capture/source.js"))
                    .unwrap(),
                generated = serde_json::to_string(&source).unwrap()
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--experimental-vm-modules", "-e", &script])
                    .output()
                    .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn observable_preludes_carrier_access_and_invalid_slots_are_rejected() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O0.to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#capture"))
        .unwrap();
    let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
    assert_eq!(code[0].name, "newlexenv");
    let enter = code
        .iter()
        .position(|i| i.name == "asyncfunctionenter")
        .unwrap();
    let mut changed = code.clone();
    changed[1].operands[0].value = code[enter + 1].operands[0].value;
    let err = abcde::async_recovery::recover(method, &changed)
        .err()
        .unwrap();
    assert!(
        err.to_string().contains("carrier used before enter"),
        "{err}"
    );
    let mut changed = code.clone();
    changed[0].name = "callarg0".into();
    let err = abcde::async_recovery::recover(method, &changed)
        .err()
        .unwrap();
    assert!(err.to_string().contains("unsupported prelude"), "{err}");
    let mut changed = code;
    changed[0].operands[0].value = 0;
    let err = abcde::decompile_decoded_with_isa(&abc, method, &changed, &isa)
        .err()
        .unwrap();
    assert!(format!("{err:#}").contains("slot"), "{err:#}");
}

#[test]
fn parameter_snapshots_require_fresh_local_slots_and_public_arguments() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#snapshot"))
        .unwrap();
    let code = method.code.as_ref().unwrap();
    let instructions = code.decode(&Isa::load().unwrap()).unwrap();
    assert_eq!(instructions[2].name, "lda");
    assert_eq!(instructions[3].name, "stlexvar");
    let hidden = i64::from(code.num_vregs);
    for (at, argument, value) in [
        (2, 0, hidden),
        (2, 0, hidden + 1),
        (2, 0, hidden + 10),
        (3, 0, 1),
        (3, 1, 2),
        (5, 1, 1),
    ] {
        let mut modified = instructions.clone();
        modified[at].operands[argument].value = value;
        assert!(
            abcde::async_recovery::recover(method, &modified).is_err(),
            "{at} {argument} {value}"
        );
    }
}
