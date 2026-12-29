//! Close failure must reach the user catch only after a normal break or
//! return. For a body throw or rejection the original error takes priority.
use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-outer-exit/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-outer-exit/o2.abc");

#[test]
fn outer_handlers_receive_the_right_completion_and_original_receiver() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_outer_exit&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js=r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function load(text){
  const m=new vm.SourceTextModule(text);
  await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}
async function record(m,fn,action,close) {
  const log=[],marker={},cleanup={};
  const kind=e=>e===marker?'body':e===cleanup?'close':e instanceof TypeError?'type':e;
  const receiver={
    report(e){assert.equal(this,receiver);log.push(['report',kind(e)]);return 'reported'},
    none(){assert.equal(this,receiver);log.push('none');return null}
  };
  let step=0;
  const iterator={
    [Symbol.iterator](){return this},
    next(){log.push('next');if(action==='next')throw marker;return step<2?{value:++step}:{done:true}},
    get return(){
      log.push('lookup');
      if(close==='absent')return null;
      if(close==='get')throw cleanup;
      return function(){assert.equal(this,iterator);log.push('close');
         if(close==='call')throw cleanup;
         return close==='bad'?0:{};
      }
    }
  };
  function test(x){
    log.push(x);
    if(x===1)return false;
    if(action==='throw')throw marker;
    if(action==='reject')return Promise.reject(marker);
    return action==='return';
  }
  try { return [log,'ok',kind(await m[fn].call(receiver,iterator,test))] }
  catch (e) {return [log,'threw',kind(e)]}
}
(async()=>{
 const a=await load($ORIGINAL),b=await load($SRC);
 for(const fn of Object.keys(a))for(const action of ['next','throw','miss','return','reject']){
   if(action==='reject' && fn!=='check')continue;
   for(const close of ['absent','ok','bad','get','call'])
     assert.deepEqual(await record(b,fn,action,close),await record(a,fn,action,close),[fn,action,close].join('/'));
 }
})().catch(e=>{console.error(e);process.exitCode=1});
"#.replace("$ORIGINAL",&serde_json::to_string(include_str!("fixtures/iterator-outer-exit/source.js")).unwrap())
.replace("$SRC",&serde_json::to_string(&src).unwrap());
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &js])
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
fn neither_a_live_accumulator_nor_a_jump_into_cleanup_can_be_dropped() {
    let isa = Isa::load().unwrap();
    for (bytes, pc, target) in [(O0, 0xe3, 0xe5), (O2, 0x91, 0xbc), (O2, 0xb9, 0x20)] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#find"))
            .unwrap();
        let mut ins = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let op = ins.iter_mut().find(|i| i.offset == pc).unwrap();
        assert_eq!(op.name, "jmp");
        op.operands[0].value = i64::from(target) - i64::from(pc);
        assert!(
            abcde::decompile_decoded(&abc, method, &ins).is_err(),
            "accepted {pc:x}"
        );
    }
}
