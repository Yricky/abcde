use abcde::{
    abc::Abc,
    analysis::Index,
    ir::Expr,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/multi-spread/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/multi-spread/o2.abc");

#[test]
fn consecutive_spreads_iterate_only_the_inputs_at_their_original_positions() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&multi_spread&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        assert_eq!(
            index
                .expressions
                .iter()
                .filter(|e| matches!(e.node, Expr::AppendSpread { .. }))
                .count(),
            7
        );
        let full = m.emit(ModuleFormat::EcmaScript).unwrap();
        let simple = m.simplified_source(ModuleFormat::EcmaScript).unwrap();
        assert!(
            simple.contains("[...arg0, ...arg1]") && simple.contains("[...arg0, ...arg1()]"),
            "{simple}"
        );
        assert!(
            !simple.contains("__abc_spread_item") && !simple.contains("[arg0][0]"),
            "{simple}"
        );
        for source in [full, simple] {
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function check(source){{
    const mod=new vm.SourceTextModule(source);await mod.link(()=>assert.fail());await mod.evaluate();
    const m=mod.namespace, log=[], token={{}},marker={{}};
    function* input(x){{log.push(x);yield x;yield token;log.push('done')}}
    const a={{get items(){{log.push('get-a');return input(1)}}}},b={{get items(){{log.push('get-b');return input(2)}}}};
    assert.deepEqual(m.fetched(a,b),[1,token,2,token]);
    assert.deepEqual(log,['get-a',1,'done','get-b',2,'done']);log.length=0;
    assert.deepEqual(m.evaluate(input('a'),()=>{{log.push('call');return input('b')}}),['a',token,'b',token]);
    assert.deepEqual(log,['a','done','call','b','done']);
    const owner={{call(...xs){{assert.equal(this,owner);return xs}}}};
    const bad={{[Symbol.iterator](){{throw marker}}}};
    assert.throws(()=>m.evaluate(bad,()=>assert.fail()),e=>e===marker);
    assert.equal(m.caught(input(1),bad,e=>e),marker);
    assert.equal(m.caught(bad,input(2),e=>e),marker);
    const old=Array.prototype[Symbol.iterator]; let pair,triple,merge;
    try {{
        Array.prototype[Symbol.iterator]=()=>{{throw Error('extra iteration')}};
        pair=m.pair(input(1),input(2));
        triple=m.triple(token,input(1),input(2),input(3));
        merge=m.merge(input(1),input(2),owner);
    }} finally {{Array.prototype[Symbol.iterator]=old;}}
    assert.deepEqual(pair,[1,token,2,token]);assert.deepEqual(merge,pair);
    assert.deepEqual(triple,[token,1,token,2,token,3,token]);
    // Array spread defines own properties without triggering inherited setters.
    const descriptor=Object.getOwnPropertyDescriptor(Array.prototype,'1');
    let seen=0, value;
    try {{
        Object.defineProperty(Array.prototype,'1',{{configurable:true,set(){{seen++}}}});
        value=m.pair('a','b');
    }} finally {{
        if (descriptor) Object.defineProperty(Array.prototype,'1',descriptor);
        else delete Array.prototype[1];
    }}
    assert.equal(seen,0);assert.deepEqual(value,['a','b']);
}}
(async()=>{{await check({});await check({});}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/multi-spread/source.js")).unwrap(),
                serde_json::to_string(&source).unwrap()
            );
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
fn old_length_or_destination_alias_cannot_authorize_the_next_expansion() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#pair"))
        .unwrap();
    for (pc, value) in [(0x16, 0), (0x18, 0), (0x1a, 2)] {
        let mut ins = m.code.as_ref().unwrap().decode(&isa).unwrap();
        ins.iter_mut()
            .find(|i| i.offset == pc)
            .unwrap()
            .operands
            .last_mut()
            .unwrap()
            .value = value;
        assert!(
            abcde::decompile_decoded(&abc, m, &ins).is_err(),
            "accepted {pc:x}"
        );
    }
}
