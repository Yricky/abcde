use abcde::{abc::Abc, isa::Isa};
use std::process::Command;

#[test]
fn constants_defined_after_early_exits_preserve_await_and_error_behavior() {
    for bytes in [
        include_bytes!("fixtures/async-late-constant/o0.abc").as_slice(),
        include_bytes!("fixtures/async-late-constant/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#guarded"))
            .unwrap();
        let result = abcde::decompile(&abc, method, &Isa::load().unwrap()).unwrap();
        assert_eq!(result.lowered.async_origins[0].await_offsets.len(), 2);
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
            let source = include_str!("fixtures/async-late-constant/source.js")
                .replace("export ", "")
                + "\nreturn guarded;";
            let script = format!(
                r#"
const assert=require('node:assert/strict');
const original=new Function({source})(), recovered=new Function({generated}+{ret})();
async function observe(fn, scenario) {{
 const log=[], marker={{}}, outer={{}};
 const input={{get value(){{log.push('value');if(scenario==='getter')throw marker;return ['missing','failed-getter','failed-call'].includes(scenario)?undefined:scenario==='empty'?'':'abc';}}}};
 const service={{
  log(value){{log.push(value);if(scenario==='start')throw marker;}},
  prepare(value){{log.push('prepare');if(scenario==='prepare')throw marker;return scenario==='prepared-empty'?'':value;}},
  get failed(){{log.push('failed-get');if(scenario==='failed-getter')throw marker;return ()=>{{log.push('failed');if(scenario==='failed-call')throw marker;}};}}, done(value){{log.push('done:'+value);}},
  error(value){{assert.equal(value,marker);log.push('caught');if(scenario==='catch')throw outer;}}
 }};
 for(const name of ['decode','finish'])service[name]=value=>{{log.push(name);return {{then(resolve,reject){{log.push('then:'+name);if(scenario===name||(scenario==='catch'&&name==='decode'))reject(marker);else resolve(scenario==='false'?false:value);}}}};}};
 const promise=fn(service,input);log.push('returned');
 let result;
 if(['start','getter','prepare','catch','failed-getter','failed-call'].includes(scenario))await assert.rejects(promise,e=>e===(scenario==='catch'?outer:marker));
 else result=await promise;
 return [result,log];
}}
(async()=>{{for(const scenario of ['ok','missing','empty','prepared-empty','prepare','decode','finish','false','start','getter','catch','failed-getter','failed-call'])assert.deepEqual(await observe(recovered,scenario),await observe(original,scenario),scenario);}})().catch(e=>{{console.error(e);process.exitCode=1;}});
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
