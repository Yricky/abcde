use abcde::{abc::Abc, isa::Isa};
use std::process::Command;

#[test]
fn reuse_after_await_preserves_fulfillment_rejection_and_catch_effects() {
    for bytes in [
        include_bytes!("fixtures/async-reused-constant/o0.abc").as_slice(),
        include_bytes!("fixtures/async-reused-constant/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#reused"))
            .unwrap();
        let result = abcde::decompile(&abc, method, &Isa::load().unwrap()).unwrap();
        assert_eq!(result.lowered.async_origins[0].await_offsets.len(), 3);
        for readable in [false, true] {
            let generated = if readable {
                abcde::emit::emit_with_imports(
                    &abcde::simplify::function(&result.lowered.function),
                    &result.lowered.imports,
                )
                .unwrap()
            } else {
                result.source.clone()
            };
            let source = include_str!("fixtures/async-reused-constant/source.js")
                .replace("export ", "")
                + "\nreturn reused;";
            let script = format!(
                r#"
const assert=require('node:assert/strict');
const original=new Function({source})(), recovered=new Function({generated}+{ret})();
async function observe(fn,fail) {{
 const log=[], marker={{}};
 const service={{}}; service.Helper=function(){{log.push('helper');return service}};
 for (const name of ['prepare','init','finish']) service[name]=value=>{{log.push(name);return {{then(resolve,reject){{log.push('then:'+name);if(name===fail)reject(marker);else resolve(name==='finish'?{{data:value}}:value)}}}}}};
 service.encode=value=>{{log.push('encode');if(fail==='encode')throw marker;return value+1}};
 service.log=error=>{{assert.equal(error,marker);log.push('caught');if(fail==='log')throw marker}};
 if(fail==='log')service.prepare=()=>Promise.reject(marker);
 if(fail==='log'){{await assert.rejects(fn(service,7),e=>e===marker);return log;}}
 const promise=fn(service,7);log.push('returned');const value=await promise;
 return [value,log];
}}
(async()=>{{for(const fail of ['', 'prepare','init','finish','encode','log'])assert.deepEqual(await observe(recovered,fail),await observe(original,fail));}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                source = serde_json::to_string(&source).unwrap(),
                generated = serde_json::to_string(&generated).unwrap(),
                ret = serde_json::to_string(&format!("\nreturn {};", result.lowered.function.name))
                    .unwrap()
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["-e", &script])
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
fn a_reuse_before_the_await_comparison_is_rejected() {
    let abc = Abc::parse(include_bytes!("fixtures/async-reused-constant/o2.abc").to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#reused"))
        .unwrap();
    let mut instructions = method
        .code
        .as_ref()
        .unwrap()
        .decode(&Isa::load().unwrap())
        .unwrap();
    let await_index = instructions
        .iter()
        .position(|i| i.name == "asyncfunctionawaituncaught")
        .unwrap();
    let constant = &instructions[await_index + 8];
    assert_eq!(constant.name, "lda");
    let register = constant.operand(0).unwrap();
    assert!(
        instructions
            .iter()
            .filter(|i| i.name == "sta" && i.operand(0).ok() == Some(register))
            .count()
            > 1
    );
    let clobber = instructions[..await_index]
        .iter_mut()
        .rev()
        .find(|i| i.name == "sta" && i.operand(0).ok() != Some(register))
        .unwrap();
    clobber.operands[0].value = register;
    let error = abcde::async_recovery::recover(method, &instructions)
        .err()
        .unwrap();
    assert!(error.to_string().contains("resume mode"), "{error:#}");
}
