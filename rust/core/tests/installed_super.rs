use abcde::{
    abc::Abc,
    analysis::{Access, Index},
    ir::Expr,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O2: &[u8] = include_bytes!("fixtures/installed-super/o2.abc");
const RECORD: &str = "&installed_super&1";

#[test]
fn installed_methods_capture_home_identity_and_consult_its_live_prototype() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/installed-super/o0.abc").as_slice(),
        O2,
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, RECORD, &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        index.values().unwrap().call_origins().unwrap();
        let accesses = index
            .properties
            .iter()
            .filter(|p| {
                matches!(
                    index.expressions[p.expression.0].node,
                    Expr::SuperProperty { .. }
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(accesses.len(), 6);
        assert_eq!(
            accesses
                .iter()
                .filter(|p| p.access == Access::Write)
                .count(),
            1
        );
        assert!(accesses.iter().all(|p| {
            index.references.iter().any(|r| {
                r.expression == p.object && r.binding.is_some_and(|b| index.bindings[b.0].captured)
            })
        }));
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = r#"
'use strict';
const assert=require('node:assert/strict'),vm=require('node:vm');
async function run(src) {
    const log=[], error={}, receiver={x:4}, marker={};
    globalThis.Parent=class {
        get value(){log.push('get');return this.x}
        set value(v){log.push('set');this.x=v}
        get read(){log.push('method');return function(x){return [this,x]}}
        static read(x){return [this,x]}
    };
    const mod=new vm.SourceTextModule(src);await mod.link(()=>assert.fail());await mod.evaluate();
    const C=mod.namespace.Child;
    const descriptor=Object.getOwnPropertyDescriptor(C.prototype,'value');
    const {read,later,again}=C.prototype;
    assert.equal(descriptor.get.call(receiver),4);
    descriptor.set.call(receiver,6);
    assert.equal(receiver.x,6);
    const f=later.call(receiver);
    assert.equal(f.call(null),6);
    assert.deepEqual(read.call(receiver,marker),[receiver,marker]);
    assert.deepEqual(C.read.call(receiver,marker),[receiver,marker]);
    assert.deepEqual(await again.call(receiver,marker),[receiver,marker]);
    assert.deepEqual(log,['get','set','get','method','method']);
    assert.throws(()=>new read(),TypeError);
    assert.equal(read.length,1);
    const proto={
        get value(){return this.x+1},
        read(x){return [x,this]}
    };
    Object.setPrototypeOf(C.prototype,proto);
    Object.setPrototypeOf(C,{read(x){return [x,this]}});
    assert.equal(f(),7);
    assert.deepEqual(read.call(receiver,marker),[marker,receiver]);
    assert.deepEqual(C.read.call(receiver,marker),[marker,receiver]);
    assert.deepEqual(await again.call(null,marker),[marker,null]);
    assert.throws(()=>descriptor.set.call(receiver,5),TypeError);
    Object.setPrototypeOf(C.prototype,new Proxy({},{
        get(o,key,target){assert.equal(target,receiver);throw error},
        set(o,key,v,target){assert.equal(target,receiver);throw error}
    }));
    assert.throws(f,e=>e===error);
    assert.throws(()=>descriptor.set.call(receiver,1),e=>e===error);
    Object.setPrototypeOf(C.prototype,null);
    assert.throws(()=>read.call(receiver,1),TypeError);
    assert.throws(f,TypeError);
}
(async()=>{await run($ORIG);await run($SRC)})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace(
                "$ORIG",
                &serde_json::to_string(include_str!("fixtures/installed-super/source.js")).unwrap(),
            )
            .replace("$SRC", &serde_json::to_string(&src).unwrap());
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
fn an_ordinary_argument_cannot_become_a_super_receiver() {
    let mut abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#read") && m.function_kind() == 0)
        .unwrap();
    let code = method.code.as_mut().unwrap();
    let mut bytes = code.bytes.read().unwrap();
    assert_eq!(bytes[1], 2);
    bytes[1] = 3;
    code.bytes = bytes.into();
    let err = module::recover_module(&abc, RECORD, &isa)
        .err()
        .expect("unproven receiver");
    assert!(
        format!("{err:#}").contains("unsupported_super_receiver"),
        "{err:#}"
    );
}
