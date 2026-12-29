use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-nested-return/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-nested-return/o2.abc");

#[test]
fn nested_return_closes_inside_out_and_preserves_the_first_error() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_nested_return&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = r#"
const vm=require('node:vm'), assert=require('node:assert/strict');
async function load(src) {
    const m=new vm.SourceTextModule(src);
    await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}
function observe(fn, modes, event) {
    const log=[], key={}, errors=[{},{},{}], failure={};
    const hit={get id(){log.push('id');if(event==='body')throw failure;return key}};
    function make(n, value) {
        const mode=modes[n];let step=0;
        const iterator={
            [Symbol.iterator](){log.push('open'+n);return this},
            next(){
                log.push('next'+n);
                if(n===0 && event==='step')throw failure;
                return {done:step++>0,value};
            },
            get return(){
                assert.equal(this,iterator);log.push('get'+n);
                if(mode==='get')throw errors[n];
                if(mode==='absent')return null;
                return function(){
                    assert.equal(this,iterator);assert.equal(arguments.length,0);
                    log.push('call'+n);
                    if(mode==='call')throw errors[n];
                    return mode==='primitive'?1:{};
                };
            }
        };
        return iterator;
    }
    const items=make(0,hit);
    const groups=modes.length===2?make(1,{items}):make(2,{rows:make(1,{items})});
    try {
        const result=fn(groups,event==='miss'?{}:key);
        assert.ok(result===hit || result===undefined);
        return [log,'ok',result===hit];
    } catch(err) {
        if(err===failure)return [log,'body'];
        if(err instanceof TypeError)return [log,'type'];
        const index=errors.indexOf(err);
        if(index<0)throw err;
        return [log,'close',index];
    }
}
(async()=>{
    const a=await load($ORIGINAL), b=await load($RECOVERED);
    const choices=['ok','absent','get','call','primitive'];
    for(const inner of choices)for(const middle of choices)for(const outer of choices)
        for(const event of ['return','miss','step','body']) {
            for(const [name,modes] of [['search',[inner,outer]],['deep',[inner,middle,outer]]])
                assert.deepEqual(observe(b[name],modes,event),observe(a[name],modes,event),
                    [name,event,...modes].join('/'));
        }
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace(
                "$ORIGINAL",
                &serde_json::to_string(include_str!("fixtures/iterator-nested-return/source.js"))
                    .unwrap(),
            )
            .replace("$RECOVERED", &serde_json::to_string(&source).unwrap());
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &js])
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
fn each_frame_requires_its_own_receiver_pending_exception_and_result() {
    let isa = Isa::load().unwrap();
    for (bytes, mutations) in [
        (
            O0,
            &[
                (0xb7, 0, 10),  // outer iterator first
                (0xed, 0, 16),  // consult the inner done flag twice
                (0xf5, 0, 16),  // outer exception would close again
                (0x10f, 1, 18), // wrong receiver
                (0x131, 0, 8),  // private return
            ][..],
        ),
        (
            O2,
            &[
                (0xc0, 1, 8),              // a throwing inner getter would close twice
                (0xbd, 1, 3),              // lose outer iterator when the first close throws
                (0x104, 1, 3),             // lose it only on absent return
                (0x150, 1, 3),             // inner receiver for the outer call
                (0x15c, 0, 0x18d - 0x15c), // swallow the outer error
                (0x18a, 0, 16),            // invalid result check
                (0x19d, 0, 0),             // expose outer iterator
            ][..],
        ),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#search"))
            .unwrap();
        let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
        abcde::decompile_decoded(&abc, method, &code).unwrap();
        for &(pc, operand, value) in mutations {
            let mut bad = code.clone();
            let op = bad.iter_mut().find(|i| i.offset == pc).unwrap();
            assert_ne!(op.operands[operand].value, value);
            op.operands[operand].value = value;
            assert!(
                abcde::decompile_decoded(&abc, method, &bad).is_err(),
                "accepted {pc:x}"
            );
        }
    }
}
