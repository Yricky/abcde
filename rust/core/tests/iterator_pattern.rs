//! Compare observable events against the original public source, including
//! partial exhaustion, close failures and enclosing for-of cleanup.
use abcde::{
    abc::Abc,
    analysis::Index,
    ir::Stmt,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-pattern/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-pattern/o2.abc");

#[test]
fn native_array_patterns_stop_after_the_requested_count_and_close_once() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_pattern&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        let patterns: Vec<_> = index
            .statements
            .iter()
            .filter(|s| matches!(s.node.kind, Stmt::Destructure { .. }))
            .collect();
        assert_eq!(patterns.len(), 6);
        for s in patterns {
            assert!(s.owner_method.is_some());
            assert!(s.offsets.windows(2).all(|p| p[0] < p[1]));
            assert!(s.offsets.len() > 70);
        }
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script=r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function load(text){
  const m=new vm.SourceTextModule(text);
  await m.link(()=>assert.fail()); await m.evaluate(); return m.namespace;
}
function events(m,fn,size,fail,close){
  let n=0;
  const log=[], stepError={}, closeError={}, outerError={};
  const kind=x=>x===stepError?'step':x===closeError?'close':x===outerError?'outer':x instanceof TypeError?'type':x;
  const input={
    [Symbol.iterator](){log.push('iterator');if(fail==='iterator')throw stepError;return this},
    get next(){
      log.push('lookup');if(fail==='lookup')throw stepError;
      return function(){
        assert.equal(this,input); const k=n++;
        log.push('next'+k);
        if(fail==='next'+k)throw stepError;
        if(fail==='primitive'+k)return 42;
        return {
          get done(){log.push('done'+k);if(fail==='done'+k)throw stepError;return k>=size?'end':0},
          get value(){log.push('value'+k);if(fail==='value'+k)throw stepError;return k+1}
        };
      }
    },
    get return(){
      log.push('return');
      if(close==='lookup')throw closeError;
      if(close==='absent')return undefined;
      if(close==='null')return null;
      if(close==='invalid')return 1;
      return function(...args){
        assert.equal(this,input);assert.deepEqual(args,[]);log.push('call');
        if(close==='call')throw closeError;
        return close==='primitive'?false:{get done(){throw Error('observed close result')}};
      }
    }
  };
  function* rows(){try{yield input}finally{log.push('outer');if(fail==='visit')throw outerError}}
  try{
    const result=fn==='consume'?m.consume(rows(),(a,b)=>{log.push([a,b]);if(fail==='visit')throw stepError}):m[fn](input);
    return [log,'returned',kind(result)];
  }catch(e){return [log,'threw',kind(e)]}
}
(async()=>{
  const a=await load($ORIGINAL),b=await load($RECOVERED);
  for(const fn of Object.keys(a))for(const size of [0,1,2,3,4])
    for(const fail of ['ok','iterator','lookup','next0','primitive0','done0','value0','next1','primitive1','done1','value1','next2','value2','visit'])
      for(const close of ['ok','absent','null','invalid','lookup','call','primitive'])
        assert.deepEqual(events(b,fn,size,fail,close),events(a,fn,size,fail,close),[fn,size,fail,close].join('/'));
})().catch(e=>{console.error(e);process.exitCode=1});
"#.replace("$ORIGINAL",&serde_json::to_string(include_str!("fixtures/iterator-pattern/source.js")).unwrap())
.replace("$RECOVERED",&serde_json::to_string(&src).unwrap());
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &script])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}\n{src}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn reject_escaped_scratch_wrong_step_values_and_changed_dispatch() {
    let mut abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let index = abc
        .methods
        .iter()
        .position(|m| m.name.ends_with("#pair"))
        .unwrap();
    let method = &abc.methods[index];
    let ins = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let at = |pc| ins.iter().position(|i| i.offset == pc).unwrap();
    assert!(abcde::decompile_decoded(&abc, method, &ins).is_ok());
    for (pc, operand, value) in [
        (0x20, 1, 3),                                 // next receives done instead of iterator
        (0x25, 0, 0),                                 // wrong result check
        (0x3e, 1, ins[at(0x28)].operand(1).unwrap()), // read done twice
        (0x4b, 0, 6),                                 // first output uninitialized on empty input
        (0x65, 0, 2),                                 // next after exhaustion
        (0x94, 0, 6),                                 // second output uninitialized after one value
        (0xaa, 0, 0xb5 - 0xaa),                       // close even when done
        (0xcb, 1, 2),                                 // close with wrong receiver
        (0xe8, 0, 3),                                 // validate a sentinel instead of the result
        (0x122, 0, 4),                                // read internal done flag on exit
    ] {
        let mut bad = ins.clone();
        bad[at(pc)].operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, method, &bad).is_err(),
            "accepted {pc:#x}"
        );
    }
    // A catch intercepting next() before the step handler would look
    // up return and potentially mask the original error.
    abc.methods[index]
        .code
        .as_mut()
        .unwrap()
        .tries
        .rotate_right(1);
    assert!(abcde::decompile(&abc, &abc.methods[index], &isa).is_err());
}
