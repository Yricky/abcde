use abcde::{abc::Abc, isa::Isa, module};
use std::process::Command;

#[test]
fn private_array_survives_calls_construction_coercion_and_joins() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/array-flow/o0.abc").as_slice(),
        include_bytes!("fixtures/array-flow/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::decompile(&abc, "&arrayflow&1", &isa).unwrap();
        let simplified = module.simplified_source().unwrap();
        assert!(
            simplified.contains("arg2 ? arg0.left() : arg0.right()"),
            "{simplified}"
        );
        assert_eq!(simplified.matches("return [").count(), 2, "{simplified}");
        assert!(!simplified.contains("defineProperty"), "{simplified}");
        assert!(!simplified.contains("__abc_v"), "{simplified}");
        assert!(module.source.contains("defineProperty"));
        for source in [&module.source, &simplified] {
            let script = format!(
                r#"
const vm=require("node:vm"),assert=require("node:assert/strict");
async function observe(source){{
  const m=new vm.SourceTextModule(source);await m.link(()=>assert.fail());await m.evaluate();
  const {{create,createProtected}}=m.namespace;
  const log=[],marker={{}}, input={{valueOf(){{log.push('coerce');return 8}}}};
  class Maker {{ constructor(v){{log.push('construct');assert.equal(v,input);}} }}
  const factory={{
    get read(){{log.push('get');return function(v){{assert.equal(this,factory);log.push('call');return v}}}},
    left(){{log.push('left');return 'L'}},right(){{log.push('right');return 'R'}},
    wrap(v){{log.push('wrap');return v}},
    many(...args){{assert.equal(this,factory);assert.deepEqual(args,[1,2,3,input]);log.push('many');return args.length}}
  }};
  for(const flag of [true,false]){{
    const a=create(factory,Maker,flag,input);
    assert.equal(a.length,6);assert.equal(a[0],input);assert(a[1] instanceof Maker);assert.equal(a[2],flag?'L':'R');
    assert.equal(a[3].value,input);assert.equal(a[4],9);assert.equal(a[5],4);
    const desc=Object.getOwnPropertyDescriptor(a,'3');
    assert(desc.enumerable && desc.writable && desc.configurable);
  }}
  assert.deepEqual(createProtected(factory,input),[input,input]);
  const bad={{get read(){{throw marker}}}};
  assert.equal(createProtected(bad,1),marker);
  assert.throws(()=>create(bad,Maker,true,input),e=>e===marker);
  assert.equal(createProtected({{read(){{return 1}},wrap(){{throw marker}}}},2),marker);
  return log;
}}
(async()=>assert.deepEqual(await observe({generated}),await observe({original})))().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                generated = serde_json::to_string(source).unwrap(),
                original =
                    serde_json::to_string(include_str!("fixtures/array-flow/source.js")).unwrap()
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
