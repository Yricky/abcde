//! Real es2abc loops. Node runs only the checked-in public fixtures.
use abcde::{
    abc::Abc,
    analysis::{BindingKind, Index},
    ir::Stmt,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

#[test]
fn iterator_protocol_becomes_native_for_of_with_original_close_semantics() {
    for bytes in [
        include_bytes!("fixtures/iteration/o0.abc").as_slice(),
        include_bytes!("fixtures/iteration/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let isa = Isa::load().unwrap();
        let m = module::recover_module(&abc, "&loops&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        let flow = index.dataflow().unwrap();
        let loops = index
            .statements
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(s.node.kind, Stmt::ForOf { .. }))
            .collect::<Vec<_>>();
        assert_eq!(loops.len(), 8);
        for (i, stmt) in loops {
            assert!(stmt.owner_method.is_some() && stmt.offsets.len() >= 34);
            assert_eq!(flow.control.edges[i].normal.len(), 2);
        }
        assert_eq!(
            index
                .bindings
                .iter()
                .filter(|b| b.kind == BindingKind::Iteration)
                .count(),
            8
        );
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert_eq!(src.matches("for (const ").count(), 8, "{src}");
            assert!(!src.contains("__abc_pc"));
            let script = format!(
                r#"
const vm=require('node:vm'), assert=require('node:assert/strict');
async function load(source){{
    const m=new vm.SourceTextModule(source);
    await m.link(()=>assert.fail());await m.evaluate();return m.namespace
}}
function observe(run,scenario){{
    const log=[], marker={{}}, closeError={{}}, item={{}};
    let count=0;
    const iterator={{
       get next(){{
         log.push('next-get');
         if(scenario==='next-get')throw marker;
         return function(){{
           assert.equal(this,iterator);log.push('next');
           if(scenario==='next')throw marker;
           if(scenario==='bad')return 0;
           const stop=count++>0;
           return {{
             get done(){{log.push('done');if(scenario==='done')throw marker;return stop?1:0}},
             get value(){{log.push('value');if(scenario==='value')throw marker;return item}}
           }}
         }}
       }},
       get return(){{
         log.push('close-get');
         if(scenario==='close-get')throw closeError;
         if(scenario==='absent')return null;
         return function(){{
           assert.equal(this,iterator);log.push('close');
           if(scenario==='close')throw closeError;
           return scenario==='primitive'?0:{{}};
         }}
       }}
    }};
    const iterable={{ [Symbol.iterator](){{log.push('iterator');return iterator}} }};
    const owner={{ get items(){{log.push('items');if(scenario==='items')throw marker;return iterable;}} }};
    const sink={{
       consume(x){{assert.equal(x,item);assert.equal(this,sink);log.push('consume');if(scenario!=='ok')throw marker}},
       done(){{assert.equal(this,sink);log.push('finished');return 42}}
    }};
    if(scenario==='ok')assert.equal(run(sink,owner),42);
    else assert.throws(()=>run(sink,owner),e=>scenario==='bad'?e instanceof TypeError:e===marker);
    return log;
}}
(async()=>{{
const original=await load({original}),recovered=await load({generated});
for(const scenario of ['items','ok','bad','next-get','next','done','value','body','close-get','close','absent','primitive']){{
   assert.deepEqual(observe(recovered.encode,scenario),observe(original.encode,scenario));
}}
assert.deepEqual(recovered.loop(new Set([1,2,3])),[1,2,3]);
assert.deepEqual(recovered.sequential([],[]),[]);
assert.deepEqual(recovered.sequential('abc',[42]),['a','b','c',42]);
function additional(ns){{
  let log=[];
  const sink={{a(x){{log.push(['a',x])}},b(x){{log.push(['b',x])}},write(x){{log.push(['write',x])}}}};
  ns.branch(sink,[0,1,'',null,true]);
  ns.skip(sink,[null,void 0,false,0,23]);
  ns.inner([{{foo:true,x:7,get y(){{throw Error('wrong branch')}}}},{{foo:false,y:8,get x(){{throw Error('wrong branch')}}}}],sink);
  return log;
}}
assert.deepEqual(additional(recovered),additional(original));
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                original =
                    serde_json::to_string(include_str!("fixtures/iteration/source.js")).unwrap(),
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
fn invalid_iterator_register_property_control_and_external_uses_are_rejected() {
    let abc = Abc::parse(include_bytes!("fixtures/iteration/o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#run"))
        .unwrap();
    let ins = m.code.as_ref().unwrap().decode(&isa).unwrap();
    let at = ins.iter().position(|i| i.name == "getiterator").unwrap();
    let step = ins[at + 8].operand(0).unwrap();
    let iter = ins[at + 1].operand(0).unwrap();
    let back = ins
        .iter()
        .position(|i| i.name == "jmp" && i.operand(0).unwrap() < 0)
        .unwrap();
    let exit = back + 18;
    assert!(abcde::decompile_decoded(&abc, m, &ins).is_ok());
    for (index, operand, value) in [
        (at + 9, 0, iter),
        (at + 10, 1, ins[at + 2].operand(1).unwrap()),
        (back + 16, 0, step),
        (at + 16, 0, iter),
        (
            back + 13,
            0,
            ins[back + 16].offset as i64 - ins[back + 13].offset as i64,
        ),
        (exit, 0, step),
    ] {
        let mut changed = ins.clone();
        changed[index].operands[operand].value = value;
        let err = abcde::decompile_decoded(&abc, m, &changed).err().unwrap();
        assert!(format!("{err:#}").contains("getiterator"), "{err:#}");
    }
}

#[test]
fn only_an_isolated_empty_catch_all_may_be_ignored() {
    let mut abc = Abc::parse(include_bytes!("fixtures/iteration/o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let m = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#run"))
        .unwrap();
    let code = m.code.as_mut().unwrap();
    let ins = code.decode(&isa).unwrap();
    let region = code.tries.iter().find(|t| t.length == 0).unwrap();
    let i = ins.iter().position(|i| i.offset == region.start).unwrap();
    let layout = |ins: &[_]| abcde::exception::ExceptionLayout::new(code, ins);
    assert_eq!(layout(&ins).unwrap().regions.len(), 2);
    let mut wrong = ins.clone();
    wrong[i + 2].operands[0].value += 1;
    assert!(layout(&wrong).is_err());
    let mut wrong = ins.clone();
    wrong[i].operands[0].value = 2;
    assert!(layout(&wrong).is_err());
    let mut wrong = ins.clone();
    let branch = wrong.iter_mut().find(|i| i.name == "jnez").unwrap();
    branch.operands[0].value = i64::from(region.catches[0].handler_pc) - i64::from(branch.offset);
    assert!(layout(&wrong).is_err());
    let mut wrong = ins.clone();
    wrong[i + 3].name = "return".into();
    assert!(layout(&wrong).is_err());
}

#[test]
fn unused_close_record_loads_must_be_overwritten_before_observation() {
    let mut abc = Abc::parse(include_bytes!("fixtures/iteration/o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let idx = abc
        .methods
        .iter()
        .position(|m| m.name.ends_with("#run"))
        .unwrap();
    let code = abc.methods[idx].code.as_mut().unwrap();
    let mut bytes = code.bytes.read().unwrap();
    // Replay the older optimizer's exceptional-close tail. Only the done
    // branches cross these three otherwise dead, single-byte constant loads.
    let insert = 0x48;
    for jump in [0x29, 0x46] {
        bytes[jump + 1] += 3;
    }
    bytes.splice(insert..insert, [2, 0, 112]); // ldtrue, ldundefined, ldhole
    code.bytes = bytes.into();
    for t in &mut code.tries {
        if t.start >= insert as u32 {
            t.start += 3;
        }
        for c in &mut t.catches {
            if c.handler_pc >= insert as u32 {
                c.handler_pc += 3;
            }
        }
    }
    let mut ins = code.decode(&isa).unwrap();
    let method = &abc.methods[idx];
    let valid = abcde::decompile_decoded(&abc, method, &ins).unwrap();
    assert!(valid.source.contains(" of "));
    let mut observed = isa.decode(&[97, 3]).unwrap().remove(0);
    let slot = ins.iter_mut().find(|i| i.offset == 0x49).unwrap();
    observed.offset = slot.offset;
    observed.size = slot.size;
    *slot = observed;
    assert!(abcde::decompile_decoded(&abc, method, &ins).is_err());
}
