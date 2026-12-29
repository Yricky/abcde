use abcde::{
    abc::Abc,
    analysis::Index,
    ir::{BigIntLiteral, Expr},
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const ENTRY: &str = "&bigint&1";
const O0: &[u8] = include_bytes!("fixtures/bigint/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/bigint/o2.abc");

#[test]
fn exact_integer_literals_survive_ir_serialization_and_both_source_views() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, ENTRY, &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        let values = index
            .expressions
            .iter()
            .filter(|e| e.kind == "BigInt")
            .collect::<Vec<_>>();
        assert_eq!(values.len(), 9);
        assert!(values.iter().all(|v| matches!(v.node, Expr::BigInt(_))));
        assert!(
            values
                .iter()
                .any(|e| serde_json::to_value(e.node).unwrap()["BigInt"] == "18446744073709551617")
        );
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert!(source.contains("18446744073709551615n"));
            assert!(!source.contains("BigInt("));
            let script = r#"
const assert = require('node:assert/strict');
const load = s => import('data:text/javascript;base64,' + Buffer.from(s).toString('base64'));
(async()=>{
    const saved = globalThis.BigInt;
    globalThis.BigInt = () => { throw new Error('literal must not call the global'); };
    try {
        const original = await load($ORIGINAL), m = await load($RECOVERED);
        assert.equal(m.max, original.max);
        assert.equal(m.huge, original.huge);
        assert.deepEqual(m.literals(), original.literals());
        assert.equal(m.compute(-123n), original.compute(-123n));
        assert.ok(m.compute(1) instanceof TypeError);
        const marker = {};
        assert.equal(m.compute({valueOf(){throw marker}}), marker);
    } finally { globalThis.BigInt = saved; }
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace(
                "$ORIGINAL",
                &serde_json::to_string(include_str!("fixtures/bigint/source.js")).unwrap(),
            )
            .replace("$RECOVERED", &serde_json::to_string(&source).unwrap());
            let result =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["-e", &script])
                    .output()
                    .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
}

#[test]
fn malformed_or_unbounded_constants_never_reach_the_ast() {
    for text in [
        "", " ", "1n", "0x", "0b2", "0o8", "0xZ", "-1", "+0", "1_2", "1e9", "１", "1.5", "1n;foo()",
    ] {
        assert!(BigIntLiteral::parse(text).is_err(), "{text}");
    }
    for (text, decimal) in [
        ("0xAf", "175"),
        ("0B111", "7"),
        ("0O71", "57"),
        ("0007", "7"),
        ("0", "0"),
    ] {
        assert_eq!(BigIntLiteral::parse(text).unwrap().decimal(), decimal);
    }
    assert!(BigIntLiteral::parse(&"1".repeat(4097)).is_err());
    let mut bytes = O2.to_vec();
    let pos = bytes.windows(8).position(|w| w == b"0b101001").unwrap();
    bytes[pos + 7] = b'2';
    let abc = Abc::parse(bytes).unwrap();
    let error = module::recover_module(&abc, ENTRY, &Isa::load().unwrap())
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("unsupported_bigint_literal"));
}
