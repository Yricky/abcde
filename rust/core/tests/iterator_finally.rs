//! Separate IteratorClose from the surrounding pending exception protocol.
use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-finally/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-finally/o2.abc");

#[test]
fn iterator_close_precedes_recovery_and_cleanup_and_does_not_replace_body_failure() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_finally&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        let full = m.emit(ModuleFormat::EcmaScript).unwrap();
        let simple = m.simplified_source(ModuleFormat::EcmaScript).unwrap();
        assert_eq!(full.matches("let __abc_pending_").count(), 2);
        if bytes == O0 {
            assert_eq!(simple.matches("finally {").count(), 2);
        }
        for source in [full, simple] {
            let script=r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function load(src){
    const m=new vm.SourceTextModule(src);await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}
async function observe(m,asyncMode,value,flags){
    const log=[], cleanup={}, replacement={}, close={};
    const run=x=>{log.push(x);if(x===2&&(flags&1)){if(asyncMode)return Promise.reject(value);throw value}};
    const recover=e=>{assert.equal(e,value);log.push('recover');if(flags&2)throw replacement};
    const finish=()=>{log.push('finish');if(flags&4)throw cleanup};
    function* items(){try{yield 1;yield 2;yield 3;}finally{log.push('close');if(flags&8)throw close}}
    try{
        if(asyncMode)await m.load(items(),run,finish);else m.visit(items(),run,recover,finish);
        return [log,'return']
    }catch(e){
        if(e===cleanup)return [log,'cleanup'];
        if(e===replacement)return [log,'replacement'];
        assert.equal(e,value);return [log,'initial'];
    }
}
(async()=>{
    const a=await load($ORIGINAL),b=await load($SOURCE);
    for(const asyncMode of [false,true])for(let flags=0;flags<16;flags++){
        if((flags&8)&&!(flags&1))continue;
        for(const v of [undefined,null,0,Symbol(),{valueOf(){throw Error('coerced')}}])
            assert.deepEqual(await observe(b,asyncMode,v,flags),await observe(a,asyncMode,v,flags));
    }
})().catch(e=>{console.error(e);process.exitCode=1});
"#.replace("$ORIGINAL",&serde_json::to_string(include_str!("fixtures/iterator-finally/source.js")).unwrap())
  .replace("$SOURCE",&serde_json::to_string(&source).unwrap());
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
fn restored_locals_cannot_consume_or_replace_the_pending_value() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#visit"))
        .unwrap();
    for (pc, operand, value) in [
        (0x1b1, 0, 3),
        (0x1b4, 1, 3),
        (0x1ab, 1, 6),
        (0x1ad, 0, 0x1c0 - 0x1ad),
    ] {
        let mut code = method.code.as_ref().unwrap().decode(&isa).unwrap();
        code.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, method, &code).is_err(),
            "{pc:x}"
        );
    }
}
