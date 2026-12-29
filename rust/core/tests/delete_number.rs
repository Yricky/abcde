use abcde::{
    abc::Abc,
    analysis::{Access, Index, values::Root},
    ir::Expr,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/delete-number/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/delete-number/o2.abc");

#[test]
fn deletion_does_not_read_the_property_and_numeric_coercion_preserves_exceptions() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&delete_number&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        let values = index.values().unwrap();
        assert_eq!(index.properties.len(), 4);
        for p in &index.properties {
            assert_eq!(p.access, Access::Delete);
            assert!(p.defined_value.is_none());
            let expression = &index.expressions[p.expression.0];
            assert!(matches!(expression.node, Expr::DeleteProperty { .. }));
            assert_eq!(index.expressions[p.object.0].role, "object");
            assert_eq!(index.expressions[p.key.0].role, "key");
            let trace = values.trace(p.expression).unwrap();
            assert_eq!(trace.origins[0].root, Root::Computed);
            assert!(trace.origins[0].path.is_empty());
            let stmt = &index.statements[expression.statement.0];
            let ops = abc
                .method(stmt.owner_method.unwrap())
                .unwrap()
                .code
                .as_ref()
                .unwrap()
                .decode(&isa)
                .unwrap();
            assert!(
                ops.iter()
                    .any(|i| i.name == "delobjprop" && stmt.offsets.contains(&i.offset))
            );
        }
        assert!(index.references.iter().all(|r| r.access != Access::Delete));
        for generated in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = r#"
const assert = require("node:assert/strict");
const load = s => import("data:text/javascript;base64," + Buffer.from(s).toString("base64"));
function observe(m) {
    const log = [], marker = {}, symbol = Symbol("key");
    const base = Object.create({inherited: 1});
    Object.defineProperty(base, "name", {configurable:true, get(){throw new Error("read")}});
    Object.defineProperty(base, "fixed", {configurable:false,value:1});
    const obj = new Proxy(base, {
        get(){ throw new Error("unexpected Get"); },
        deleteProperty(target, prop) {
            log.push(["delete",String(prop)]);
            if(prop==="error") throw marker;
            if(prop==="deny") return false;
            return Reflect.deleteProperty(target,prop);
        }
    });
    const key = { [Symbol.toPrimitive](hint) { log.push(["key", hint]); return symbol; } };
    const value = { [Symbol.toPrimitive](hint) { log.push(["value",hint]); return "7"; } };
    assert.equal(m.removeName(obj),true);
    assert.equal(Object.hasOwn(base,"name"),false);
    assert.equal(m.remove(obj,"inherited"),true);
    assert.equal(base.inherited,1);
    assert.equal(m.remove(obj,key),true);
    assert.equal(m.guarded(obj,"error"),marker);
    assert.ok(m.guarded(obj,"deny") instanceof TypeError);
    assert.throws(()=>m.remove(obj,"fixed"),TypeError);
    assert.throws(()=>m.remove("abc",1),TypeError);
    assert.throws(()=>m.remove(null,key),TypeError);
    assert.equal(m.guarded(obj,{toString(){throw marker}}),marker);
    assert.equal(m.cast(value),7);
    assert.ok(Object.is(m.cast("-0"),-0));
    assert.ok(Number.isNaN(m.cast("xyz")));
    assert.throws(()=>m.cast(7n),TypeError);
    assert.ok(m.castGuarded(Symbol()) instanceof TypeError);
    assert.equal(m.castGuarded({valueOf(){throw marker}}),marker);
    m.sideEffects(obj,key,value);
    assert.throws(()=>m.sideEffects(obj,"error",value),e=>e===marker);
    return log;
}
(async()=>{
    const original=await load($ORIGINAL), recovered=await load($GENERATED);
    assert.deepEqual(observe(recovered),observe(original));
    const saved=globalThis.Number;
    globalThis.Number=()=>{throw new Error("must not look up Number")};
    try {assert.equal(recovered.cast("8"),8)} finally {globalThis.Number=saved}
})().catch(e=>{console.error(e); process.exitCode=1});
"#
            .replace(
                "$ORIGINAL",
                &serde_json::to_string(include_str!("fixtures/delete-number/source.js")).unwrap(),
            )
            .replace("$GENERATED", &serde_json::to_string(&generated).unwrap());
            let result =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["-e", &script])
                    .output()
                    .unwrap();
            assert!(
                result.status.success(),
                "{}\n{generated}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
}
