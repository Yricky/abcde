//! Execute only the checked-in public compiler fixtures, in both source views.
use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

fn check(source: &str, assertions: &str) {
    let script = r#"
const vm = require('node:vm'), assert = require('node:assert/strict');
const dep = new vm.SourceTextModule('export const observe = n => n * 2');
const subject = new vm.SourceTextModule($SRC);
(async () => {
    await subject.link(s => { assert.equal(s, 'dependency'); return dep });
    await subject.evaluate();
    $ASSERT
})().catch(e => { console.error(e); process.exitCode = 1 });
"#
    .replace("$SRC", &serde_json::to_string(source).unwrap())
    .replace("$ASSERT", assertions);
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

fn recover(bytes: &[u8], record: &str, assertions: &str) -> module::RecoveredModule {
    let abc = Abc::parse(bytes.to_vec()).unwrap();
    let m = module::recover_module(&abc, record, &Isa::load().unwrap()).unwrap();
    Index::module(&m).unwrap().dataflow().unwrap();
    for source in [
        m.emit(ModuleFormat::EcmaScript).unwrap(),
        m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
    ] {
        check(&source, assertions);
    }
    m
}

#[test]
fn methods_bind_to_each_new_object_and_capture_at_creation() {
    for bytes in [
        &include_bytes!("fixtures/object-methods/o0.abc")[..],
        &include_bytes!("fixtures/object-methods/o2.abc")[..],
    ] {
        let m = recover(
            bytes,
            "&object_methods&1",
            r#"
const { make, pair } = subject.namespace;
const a = make(1), b = make(10);
assert.deepEqual(Object.keys(a), ['tag','read','add','next','parent']);
assert.notEqual(a.read, b.read);
assert.equal(a.read.call({ tag: 5 }), 5);
assert.throws(() => (0,a.read)(), TypeError);
assert.throws(() => new a.read(), TypeError);
assert.deepEqual(Object.getOwnPropertyDescriptor(a,'add'),
    { value:a.add, enumerable:true, writable:true, configurable:true });
assert.equal(a.add.name, 'add');
assert.equal(a.add(2), 6);
assert.equal(b.add(1), 22);
assert.equal(await a.next(3), 12);
Object.setPrototypeOf(a, { read(){ return this.tag + '!' } });
assert.equal(a.parent.call({ tag:'other' }), 'other!');
Object.setPrototypeOf(a, { read(){ return 42 } });
assert.equal(a.parent(), 42);
const p = pair();
assert.equal(p.format.length, 1);
assert.equal(p.format(4), 7);
assert.equal(p.format(4, 8), 12);
assert.equal(p['two words'].length, 0);
assert.equal(p['two words'].name, 'two words');
assert.deepEqual(p['two words'](1,2), [1,2]);
"#,
        );
        let methods: Vec<_> = m
            .lowered
            .closures
            .iter()
            .filter(|c| c.creation_opcode == "createobjectwithbuffer")
            .collect();
        assert_eq!(methods.len(), 6);
        assert!(
            methods[..4]
                .iter()
                .all(|c| c.definition_offset == methods[0].definition_offset
                    && !c.environments.is_empty())
        );
    }
}
