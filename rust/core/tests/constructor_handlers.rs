use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

#[test]
fn derived_catches_preserve_throw_points_iterator_close_and_receiver_identity() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/constructor-handlers/o0.abc").as_slice(),
        include_bytes!("fixtures/constructor-handlers/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&constructor_handlers&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        index.values().unwrap().call_origins().unwrap();
        // Ordinary calls still dispatch to their original handlers. The
        // final receiver guard must never be attributed to a user catch.
        let mut calls = 0;
        for origin in &m.lowered.exception_origins {
            let code = abc
                .method(origin.owner_method)
                .unwrap()
                .code
                .as_ref()
                .unwrap();
            let ins = code.decode(&isa).unwrap();
            assert!(
                code.tries
                    .iter()
                    .any(|r| r.start == origin.start && r.catches[0].handler_pc == origin.handler)
            );
            for pc in &origin.throw_offsets {
                let name = &ins.iter().find(|i| i.offset == *pc).unwrap().name;
                calls += usize::from(name == "callarg1");
            }
        }
        assert_eq!(calls, 2);
        for src in [
            include_str!("fixtures/constructor-handlers/source.js").into(),
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = r#"
'use strict';
const assert=require('node:assert/strict'),vm=require('node:vm');
(async()=>{
    const failure={}, other={}, order=[];
    let failSuper=false, replacement;
    globalThis.Parent=class {
        constructor(value) {
            order.push(value);
            if(failSuper)throw failure;
            if(replacement)return replacement;
            this.items=[];
        }
        add(x) {
            this.items.push(x);
            order.push(x);
            if(x===other)throw failure;
        }
    };
    const m=new vm.SourceTextModule($SRC);
    await m.link(()=>assert.fail());await m.evaluate();
    const {Guarded,Collect,Deferred}=m.namespace;
    const g=new Guarded(2,x=>x+1);
    assert.equal(g.value,3);assert.deepEqual(order,[2]);
    assert.equal(new Guarded(4,()=>{throw failure}).error,failure);
    failSuper=true;
    assert.throws(()=>new Guarded(6,()=>assert.fail()),e=>e===failure);
    failSuper=false;
    replacement={set value(v){throw other}};
    assert.equal(new Guarded(8,x=>x),replacement);
    assert.equal(replacement.error,other);replacement=undefined;
    const capture=new Deferred(f=>f);
    assert.equal(capture.take.call(null),capture);
    assert.equal(new Deferred(()=>{throw failure}).take(),failure);
    assert.deepEqual(new Collect([1,2,3]).items,[1,2,3]);
    order.length=0;
    function *items(){try{yield 1;yield other;yield 3}finally{order.push('close');throw other}}
    assert.throws(()=>new Collect(items()),e=>e===failure);
    assert.deepEqual(order,[undefined,1,other,'close']);
    assert.throws(()=>new Collect({[Symbol.iterator](){throw other}}),e=>e===other);
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SRC", &serde_json::to_string(&src).unwrap());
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
fn a_user_handler_cannot_invalidate_or_enter_a_receiver_check() {
    let isa = Isa::load().unwrap();
    let rejects = |edit: fn(&mut abcde::abc::Code, &mut [u8]), expected: &str| {
        let mut abc =
            Abc::parse(include_bytes!("fixtures/constructor-handlers/o2.abc").to_vec()).unwrap();
        let code = abc
            .methods
            .iter_mut()
            .find(|m| m.name.ends_with("#Guarded"))
            .unwrap()
            .code
            .as_mut()
            .unwrap();
        let mut bytes = code.bytes.read().unwrap();
        edit(code, &mut bytes);
        code.bytes = bytes.into();
        let error = module::recover_module(&abc, "&constructor_handlers&1", &isa)
            .err()
            .expect("must reject");
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    };
    // ACC holds the exception, even when every possible throw was
    // preceded by a load of the constructed receiver.
    rejects(|_, b| b[0x20] = 0, "unchecked receiver provenance");
    // The old hidden slot still contains the original uninitialized value.
    rejects(|_, b| b[0x22] = 5, "stale uninitialized this");
    rejects(
        |_, b| b[0x1e] = 0x35 - 0x1d,
        "branch enters rethrow handler",
    );
    rejects(
        |code, _| code.tries[0].length = 0x32 - 0xe,
        "unsupported_exception_region",
    );
    rejects(
        |code, _| {
            code.tries[0].start = 1;
            code.tries[0].length = 0x1c;
        },
        "unproven protected opcode supercall",
    );
}
