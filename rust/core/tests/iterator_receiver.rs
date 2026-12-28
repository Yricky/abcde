//! O2 uses saved receiver and argument aliases across calls and iterator cleanup.
use abcde::{
    abc::Abc,
    analysis::Index,
    ir::Stmt,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-receiver/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-receiver/o2.abc");

#[test]
fn receiver_and_argument_snapshots_survive_throw_reject_and_adjacent_loops() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_receiver&1", &isa).unwrap();
        let idx = Index::module(&m).unwrap();
        idx.dataflow().unwrap();
        if bytes == O2 {
            let owner = abc
                .methods
                .iter()
                .find(|m| m.name.ends_with("#siblings"))
                .unwrap()
                .offset;
            for pc in [0xb8, 0xca] {
                let s = idx
                    .statements
                    .iter()
                    .find(|s| s.owner_method == Some(owner) && s.offsets.contains(&pc))
                    .unwrap();
                assert!(matches!(s.node.kind, Stmt::Assign { .. }));
            }
        }
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script=r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function run(src){
    const mod=new vm.SourceTextModule(src);
    await mod.link(()=>assert.fail());await mod.evaluate();
    const {visit,load,siblings}=mod.namespace;
    for(const fn of [visit,load])for(const fail of [false,true]){
        const log=[], marker={};
        const receiver={
            visit(x){
                assert.equal(this,receiver);log.push(x);
                if(fail&&x===2){if(fn===load)return Promise.reject(marker);throw marker}
            },
            failed(e){assert.equal(this,receiver);assert.equal(e,marker);log.push('caught')}
        };
        function* items(){try{yield 1; yield 2; yield 3}finally{log.push('closed');if(fail)throw {}}}
        await fn.call(receiver,items());
        assert.deepEqual(log,fail?[1,2,'closed','caught']:[1,2,3,'closed']);
    }
    for(const fail of [1,0,3,9]){
        const log=[], marker={};
        function* items(n){try{yield n;yield n+1}finally{log.push('close'+n)}}
        const result=siblings(items(1),items(3),x=>{
            if(x===marker){log.push('caught');return 'handled'}
            log.push(x);if(x===fail)throw marker;
        });
        const all=[1,2,'close1',0,3,4,'close3'];
        assert.deepEqual(log,fail===1?[1,'close1','caught']:fail===0?[1,2,'close1',0,'caught']:
            fail===3?[1,2,'close1',0,3,'close3','caught']:all);
        assert.equal(result,fail===9?undefined:'handled');
    }
}
(async()=>{await run($ORIGINAL);await run($SOURCE)})().catch(e=>{console.error(e);process.exitCode=1});
"#.replace("$ORIGINAL",&serde_json::to_string(include_str!("fixtures/iterator-receiver/source.js")).unwrap())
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
fn replacing_the_receiver_on_a_refresh_is_observable() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#visit"))
        .unwrap();
    let mut code = m.code.as_ref().unwrap().decode(&isa).unwrap();
    let copy = code.iter_mut().find(|i| i.offset == 0x13).unwrap();
    assert_eq!(copy.name, "mov");
    assert_eq!(copy.operand(1).unwrap(), 13);
    copy.operands[1].value = 14;
    assert!(abcde::decompile_decoded(&abc, m, &code).is_err());
}
