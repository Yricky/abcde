use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O2: &[u8] = include_bytes!("fixtures/iterator-spills/o2.abc");

#[test]
fn each_caught_failure_restores_the_original_next_method_and_receiver() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/iterator-spills/o0.abc").as_slice(),
        O2,
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_spills&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = r#"
const assert = require('node:assert/strict'), vm = require('node:vm');
async function load(src) {
    const m = new vm.SourceTextModule(src);
    await m.link(()=>assert.fail()); await m.evaluate(); return m.namespace;
}
async function observe(fn, mode) {
    const log = [], failed = {}, handler = {};
    let n = 0;
    const iter = {
        [Symbol.iterator]() { return this },
        get next() {
            log.push('next');
            return function() {
                assert.equal(this, iter);
                log.push(++n);
                return {done:n>4,value:{id:n,kind:'K'+n}};
            };
        },
        return() { assert.equal(this,iter); log.push('close'); throw failed }
    };
    const receiver = {
        visit({id}) {
            assert.equal(this, receiver);
            if(id === 1) throw failed;
            if(id === 3) return Promise.reject(failed);
        },
        failed(err, item, text, kind) {
            assert.equal(err, failed); assert.equal(this, receiver);
            log.push([item.id,text,kind]);
            if(mode==='catch' && item.id===3) throw handler;
        }
    };
    try {
        await fn.call(receiver, iter, item=>{
            log.push('after'+item.id);
            if(mode==='after' && item.id===1)throw handler;
        });
    } catch(e) {
        assert.equal(e, handler); log.push('caught');
    }
    return log;
}
(async()=>{
    const a = await load($ORIGINAL), b = await load($RECOVERED);
    for (const name of ['visit','retain'])
        for (const mode of ['normal','catch','after'])
            assert.deepEqual(await observe(b[name],mode),await observe(a[name],mode));
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace(
                "$ORIGINAL",
                &serde_json::to_string(include_str!("fixtures/iterator-spills/source.js")).unwrap(),
            )
            .replace("$RECOVERED", &serde_json::to_string(&source).unwrap());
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
fn reject_uninitialized_misdirected_or_observable_restores() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    for (suffix, pc, operand, value) in [
        ("#visit", 0x51, 1, 16),            // next restored from iterator
        ("#visit", 0x53, 0, 7),             // skip the iterator restore
        ("#visit", 0x6b, 1, 7),             // first throwing site lacks a save
        ("#visit", 0x173, 0, 16),           // observe the iterator snapshot
        ("#visit", 0x179, 0, 16),           // overwrite the snapshot
        ("#visit", 0x1cd, 0, 0x2a - 0x1cd), // bypass catch updates
        ("#retain", 0x1eb, 1, 17),          // wrong in-body restore
        ("#retain", 0x1bb, 0, 5),           // read next before first public write
    ] {
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(suffix))
            .unwrap();
        let mut code = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let i = code.iter_mut().find(|i| i.offset == pc).unwrap();
        assert_ne!(i.operands[operand].value, value);
        i.operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, method, &code).is_err(),
            "accepted {suffix} at {pc:x}"
        );
    }
}
