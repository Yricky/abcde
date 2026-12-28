use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-handler-exit/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-handler-exit/o2.abc");

#[test]
fn local_handlers_do_not_intercept_close_or_swallow_the_original_exception() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::recover_module(&abc, "&iterator_handler_exit&1", &isa).unwrap();
        let index = Index::module(&module).unwrap();
        index.dataflow().unwrap();
        assert_eq!(module.lowered.exception_origins.len(), 4);
        for source in [
            module.emit(ModuleFormat::EcmaScript).unwrap(),
            module.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const assert=require('node:assert/strict'), vm=require('node:vm');
async function load(src){{
    const m=new vm.SourceTextModule(src);await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}}
async function observe(fn,asyncBody,failed,stop,reportFails,closeFails){{
    const log=[], original={{}},handler={{}},close={{}};
    function* input(){{try{{yield 1;yield 2;yield 3;log.push('exhausted')}}finally{{log.push('close');if(closeFails)throw close}}}}
    const visit=x=>{{log.push(x);if(x===failed){{if(asyncBody)return Promise.reject(original);throw original}}}};
    const report=e=>{{assert.equal(e,original);log.push('report');if(reportFails)throw handler}};
    const test=x=>{{log.push(['test',x]);return stop===x}};
    try{{const value=await fn(input(),visit,report,test);return [log,'normal',value]}}
    catch(e){{if(e===close)return [log,'close'];if(e===handler)return [log,'handler'];assert.equal(e,original);return [log,'original']}}
}}
(async()=>{{
    const a=await load({}), b=await load({});
    for(const name of Object.keys(a))for(const failed of [0,1,3])for(const stop of [0,1,2])
      for(const reportFails of [false,true])for(const closeFails of [false,true]){{
        const check=fn=>observe(fn,name==='reject',failed,stop,reportFails,closeFails);
        assert.deepEqual(await check(b[name]),await check(a[name]),name);
      }}
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/iterator-handler-exit/source.js"))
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
fn user_handler_cannot_clobber_next_before_a_continue_or_use_unproved_snapshots() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    for (name, pc, operand, value) in [
        ("before", 0x92, 0, 1),
        ("after", 0x3f, 0, 1),
        ("reject", 0x7b, 1, 22),
        ("reject", 0x7b, 0, 22),
        ("reject", 0x7b, 1, 19),
    ] {
        let m = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(&format!("#{name}")))
            .unwrap();
        let mut ins = m.code.as_ref().unwrap().decode(&isa).unwrap();
        ins.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, m, &ins).is_err(),
            "{name} {pc:x}"
        );
    }
}
