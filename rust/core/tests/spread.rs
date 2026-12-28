use abcde::{
    abc::Abc,
    analysis::{CallKind, Index},
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

#[test]
fn only_the_input_is_iterated_and_receiver_getter_precedes_expansion() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/spread/o0.abc").as_slice(),
        include_bytes!("fixtures/spread/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&spread&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        let calls = index
            .calls
            .iter()
            .filter(|c| c.arguments_array.is_some())
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.kind == CallKind::Construct)
                .count(),
            1
        );
        let values = index.values().unwrap();
        for c in calls {
            assert!(c.arguments.is_empty());
            let op = c.invocation.unwrap();
            assert_eq!(
                op.opcode,
                if c.kind == CallKind::Construct {
                    "newobjapply"
                } else {
                    "apply"
                }
            );
            assert!(
                abc.method(op.method)
                    .unwrap()
                    .code
                    .as_ref()
                    .unwrap()
                    .decode(&isa)
                    .unwrap()
                    .iter()
                    .any(|i| i.offset == op.pc && i.name == op.opcode)
            );
            assert!(
                !values
                    .trace(c.arguments_array.unwrap())
                    .unwrap()
                    .origins
                    .is_empty()
            );
        }
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert_eq!(src.matches("[...").count(), 6, "{src}");
            if !src.contains("defineProperties") {
                assert!(!src.contains(".length;"), "{src}");
            }
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function check(source) {{
 const m=new vm.SourceTextModule(source);await m.link(()=>assert.fail());await m.evaluate();
 const api=m.namespace, log=[], marker={{}};
 const values={{[Symbol.iterator](){{log.push('iterate');let i=0;return{{next(){{return i<2?{{value:++i}}:{{done:true}}}}}}}}}};
 const receiver={{get fn(){{log.push('getter');return function(a,b){{assert.equal(this,receiver);log.push('call');return a+b}}}}}};
 function detached(a,b){{'use strict';assert.equal(this,undefined); return a*b}}
 class Target {{constructor(a,b){{assert.equal(new.target,Target);this.total=a+b}}}}
 const old=Array.prototype[Symbol.iterator];
 const poison=function(){{throw new Error('materialized argument list must not be iterated')}};
 let first, second, third;
 try {{
   Array.prototype[Symbol.iterator]=poison;
   first=api.method(receiver,values);
   second=api.invoke(detached,values);
   third=api.construct(Target,values);
 }} finally {{Array.prototype[Symbol.iterator]=old;}}
 assert.equal(first,3);assert.equal(second,2);assert.equal(third.total,3);
 assert.deepEqual(log,['getter','iterate','call','iterate','iterate']);
 assert.deepEqual(api.copy({{items:'A😀B'}}),['A','😀','B']);
 const owner={{items(){{assert.equal(this,owner);return new Set([3,5]);}}}};
 assert.deepEqual(api.copyResult(owner),[3,5]);
 api.assign(owner,values);assert.deepEqual(owner.values,[1,2]);
 assert.throws(()=>api.assign(owner,{{[Symbol.iterator](){{throw marker}}}}),e=>e===marker);
 assert.deepEqual(owner.values,[1,2]);
 assert.throws(()=>api.copy({{items:null}}),TypeError);
}}
(async()=>{{await check({original});await check({generated});}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                original =
                    serde_json::to_string(include_str!("fixtures/spread/source.js")).unwrap(),
                generated = serde_json::to_string(&src).unwrap()
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--experimental-vm-modules", "-e", &script])
                    .output()
                    .unwrap();
            assert!(
                output.status.success(),
                "{}\n{src}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn nonzero_index_destination_alias_and_mismatched_apply_are_rejected() {
    let abc = Abc::parse(include_bytes!("fixtures/spread/o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#method"))
        .unwrap();
    let ops = m.code.as_ref().unwrap().decode(&isa).unwrap();
    let spread = ops
        .iter()
        .position(|op| op.name == "starrayspread")
        .unwrap();
    let array = ops[spread].operand(0).unwrap();
    let index = ops[spread].operand(1).unwrap();
    let call = ops.iter().position(|op| op.name == "apply").unwrap();
    let ldai = ops.iter().position(|op| op.name == "ldai").unwrap();
    for (pc, operand, value) in [
        (ldai, 0, 1),
        (spread - 1, 0, array),
        (spread, 1, array),
        (spread + 1, 0, index),
        (call, 2, index),
    ] {
        let mut changed = ops.clone();
        changed[pc].operands[operand].value = value;
        let err = abcde::decompile_decoded(&abc, m, &changed).err().unwrap();
        let text = format!("{err:#}");
        assert!(
            text.contains("unsupported_instruction: starrayspread")
                || text.contains("unsupported_instruction: apply"),
            "{err:#}"
        );
    }
}
