use abcde::{abc::Abc, async_recovery, isa::Isa, module};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/async-alias/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/async-alias/o2.abc");

#[test]
fn outer_reject_copy_preserves_promise_and_inner_dispatch() {
    let isa = Isa::load().unwrap();
    for (bytes, copies) in [(O0, 0), (O2, 3)] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::decompile(&abc, "&alias&1", &isa).unwrap();
        let origin = &m.lowered.async_origins[0];
        assert_eq!(origin.reject_carrier_copies.len(), copies);
        assert!(
            origin
                .reject_carrier_copies
                .iter()
                .all(|pc| origin.removed_offsets.contains(pc))
        );
        assert_eq!(origin.await_offsets.len(), 3);
        for source in [&m.source, &m.simplified_source().unwrap()] {
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function load(source){{
  const m=new vm.SourceTextModule(source);await m.link(()=>assert.fail());await m.evaluate();return m.namespace.run
}}
async function observe(fn,scenario){{
  const log=[], marker={{}}, thrown={{}}, input={{}};
  const s={{
    test(x){{assert.equal(this,s);assert.equal(x,input);log.push('test');if(scenario==='sync')throw marker;return scenario==='early'}},
    failure(e){{log.push('catch');assert.equal(e,marker);if(scenario==='catch')throw thrown}}
  }};
  for(const op of ['read','second','end'])s[op]=function(x){{
    assert.equal(this,s);assert.equal(x,input);log.push(op);
    return {{then(resolve,reject){{log.push('then:'+op);if(op===scenario || (op==='second' && scenario==='catch'))reject(marker);else resolve(13)}}}};
  }};
  const promise=fn(s,input);log.push('return');
  if(['read','sync','end','catch'].includes(scenario))await assert.rejects(promise,e=>e===(scenario==='catch'?thrown:marker));
  else assert.equal(await promise,scenario==='early'?1:13);
  return log;
}}
(async()=>{{
const before=await load({original}),after=await load({generated});
for(const state of ['ok','sync','early','read','second','end','catch'])assert.deepEqual(await observe(after,state),await observe(before,state));
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                original =
                    serde_json::to_string(include_str!("fixtures/async-alias/source.js")).unwrap(),
                generated = serde_json::to_string(source).unwrap()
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
fn reject_copy_must_dominate_all_throws_and_stay_isolated() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let method = abc.methods.iter().find(|m| m.function_kind() == 4).unwrap();
    let isa = Isa::load().unwrap();
    let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let copies: Vec<_> = code
        .iter()
        .enumerate()
        .filter_map(|(n, i)| (i.name == "mov").then_some(n))
        .collect();
    assert_eq!(copies.len(), 3);
    let run = |ops: &[_]| assert!(async_recovery::recover(method, ops).is_err());
    let mut ops = code.clone();
    ops[copies[0]].name = "nop".into();
    ops[copies[0]].operands.clear();
    run(&ops);
    for &pc in &copies {
        let mut ops = code.clone();
        ops[pc].operands[1].value = 3;
        run(&ops);
    }
    let mut ops = code.clone();
    ops[copies[0] + 1].operands[0].value = 1;
    run(&ops);
    let mut ops = code.clone();
    let at = copies[0] + 1;
    let replacement = isa.decode(&[115, 0, 2, 0]).unwrap().remove(0);
    ops[at].name = replacement.name;
    ops[at].operands = replacement.operands;
    run(&ops);
    let mut ops = code.clone();
    let end = ops.len();
    ops[end - 4].operands[0].value = 1;
    ops[end - 3].operands[0].value = 1;
    run(&ops);
    let mut ops = code.clone();
    ops[copies[2] - 1].operands[0].value = 6;
    run(&ops);
}
