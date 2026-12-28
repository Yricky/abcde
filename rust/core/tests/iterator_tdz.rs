//! A compiler snapshot refresh may be read by a handler after a TDZ throw.
//! Run only public methods, including calls after link and before evaluation.
use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-tdz/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-tdz/o2.abc");

#[test]
fn import_tdz_and_callback_errors_preserve_close_and_catch_order() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_tdz&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert!(source.contains("from \"dependency\""));
        }
        // A function declaration is callable at link time, before the
        // dependency's let has initialized. Module slot exports may be let.
        for name in ["scan", "report"] {
            let method = abc
                .methods
                .iter()
                .find(|m| m.name.ends_with(&format!("#{name}")))
                .unwrap();
            let d = abcde::decompile(&abc, method, &isa).unwrap();
            for src in [d.source, d.lowered.simplified_source().unwrap()] {
                let module_source =
                    format!("{src}\nexport {{ {} as run }};", d.lowered.function.name);
                let script = r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
const dep=new vm.SourceTextModule('export let observe=x=>x()');
const subject=new vm.SourceTextModule($SRC);
const asyncMode=$ASYNC;
async function check(mode){
    const log=[], marker={}, closeError={};
    function* items(){
        try{
            yield ()=>{log.push('visit');if(mode==='throw')throw marker;
                if(mode==='reject')return Promise.reject(marker)};
            log.push('done');
        }finally{log.push('close');if(mode!=='ok')throw closeError}
    }
    let result;
    if(asyncMode){
        try{result=await subject.namespace.run(items())}catch(e){result=e}
    }else{
        result=subject.namespace.run(items(),e=>{log.push('catch');return e});
    }
    if(mode==='ok')assert.equal(result,asyncMode?undefined:true);
    else if(mode==='tdz')assert.ok(result instanceof ReferenceError);
    else assert.equal(result,marker);
    const expected=mode==='ok'?['visit','done','close']:mode==='tdz'?['close']:['visit','close'];
    if(!asyncMode&&mode!=='ok')expected.push('catch');
    assert.deepEqual(log,expected);
}
(async()=>{
    await subject.link(spec=>{assert.equal(spec,'dependency');return dep});
    await check('tdz');
    await subject.evaluate();
    await check('ok');await check('throw');if(asyncMode)await check('reject');
})().catch(e=>{console.error(e);process.exitCode=1});
"#
                .replace("$SRC", &serde_json::to_string(&module_source).unwrap())
                .replace("$ASYNC", if name == "scan" { "true" } else { "false" });
                let out =
                    Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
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
}

#[test]
fn a_live_snapshot_cannot_be_changed_between_load_and_guard() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#report"))
        .unwrap();
    let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let pos = code.iter().position(|i| i.offset == 0x54).unwrap();
    let base = code.iter().position(|i| i.offset == 0x48).unwrap();
    assert_eq!(code[pos].name, "mov");
    assert_eq!(code[pos].operand(1).unwrap(), 15);
    // Alter the incoming snapshot, the purported refresh or the
    // accumulator store. The catch reads v6 through a later restore.
    for (which, operand, value) in [(pos, 1, 14), (base, 1, 14), (pos - 1, 0, 6)] {
        let mut bad = code.clone();
        bad[which].operands[operand].value = value;
        let err = abcde::bindings::recover(&abc, method, &bad).err().unwrap();
        assert!(
            format!("{err:#}").contains("unproven_import_tdz"),
            "{err:#}"
        );
    }
}
