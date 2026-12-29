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

#[test]
fn install_accessors_in_order_while_preserving_the_other_half() {
    for bytes in [
        &include_bytes!("fixtures/object-accessors/o0.abc")[..],
        &include_bytes!("fixtures/object-accessors/o2.abc")[..],
    ] {
        recover(
            bytes,
            "&object_accessors&1",
            r#"
const a = subject.namespace.make(1), b = subject.namespace.make(2);
assert.deepEqual(Object.keys(a), ['tag', 'value', 'name', 'change']);
const d = Object.getOwnPropertyDescriptor(a, 'value');
assert.equal(d.get.name, 'get value');
assert.equal(d.set.name, 'set value');
assert.equal(d.get.length, 0);
assert.equal(d.set.length, 1);
assert.equal(d.enumerable, true);
assert.equal(d.configurable, true);
assert.throws(() => new d.get(), TypeError);
a.value = 4;
assert.equal(a.value, 4);
assert.equal(b.value, 2);
assert.equal(Object.getOwnPropertyDescriptor(a, 'name').set, undefined);
assert.equal(Object.getOwnPropertyDescriptor(a, 'change').get, undefined);
assert.equal(Reflect.set(a, 'name', 1), false);
a.change = 'changed';
assert.equal(a.name, 'changed');
assert.equal(b.name, 'sample');
"#,
        );
    }
}

#[test]
fn reject_own_store_to_accessor_even_before_first_getter_install() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(include_bytes!("fixtures/object-accessors/o2.abc").to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#make"))
        .unwrap();
    let mut ins = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let first = ins
        .iter()
        .position(|i| i.name == "definegettersetterbyvalue")
        .unwrap();
    let mut tail = isa.decode(&[120, 0, 0, 0, 100]).unwrap();
    for i in &mut tail {
        i.offset += ins[first].offset;
    }
    tail[0].operands[1].value = ins[first].operand(0).unwrap();
    tail[0].operands[2].value = ins[first].operand(1).unwrap();
    ins.truncate(first);
    ins.extend(tail);
    let graph = abcde::cfg::Graph::build(&ins).unwrap();
    let err = abcde::properties::recover(&abc, method, &ins, &graph)
        .err()
        .unwrap();
    assert!(
        err.to_string().contains("unproven_own_property_receiver"),
        "{err:#}"
    );
}

#[test]
fn index_links_each_method_to_its_creation_pc_without_detaching_it() {
    let isa = Isa::load().unwrap();
    for bytes in [
        &include_bytes!("fixtures/object-methods/o0.abc")[..],
        &include_bytes!("fixtures/object-methods/o2.abc")[..],
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let index = abcde::context::ContextIndex::build(&abc, &isa).unwrap();
        let m = module::recover_module(&abc, "&object_methods&1", &isa).unwrap();
        let methods: Vec<_> = index
            .contexts
            .iter()
            .filter(|c| c.role == "object_method")
            .collect();
        assert_eq!(methods.len(), 6, "{:?}", index.diagnostics);
        for context in methods {
            let edge = index
                .creations
                .iter()
                .find(|e| Some(&e.id) == context.creation_id.as_ref())
                .unwrap();
            let origin = m
                .lowered
                .closures
                .iter()
                .find(|c| c.method == context.method)
                .unwrap();
            assert_eq!(edge.owner_method, origin.parent_method);
            assert_eq!(edge.instruction_offset, origin.definition_offset);
            assert_eq!(context.creation_length, Some(origin.length));
            assert_eq!(context.capture.environments(), origin.environments);
            assert!(edge.ownership_proven);
            assert!(index.lower_template(&abc, &isa, &context.id).is_err());
        }
    }
}
