use abcde::{
    abc::Abc,
    browse::{AbcBrowser, ObjectKind},
    isa::{Isa, OperandKind},
    module,
};
use std::process::Command;

const FIXTURES: [&[u8]; 2] = [
    include_bytes!("fixtures/abc24/o0.abc"),
    include_bytes!("fixtures/abc24/o2.abc"),
];

#[test]
fn real_abc24_container_browsing_decoding_and_module_source_agree() {
    let isa = Isa::load().unwrap();
    assert_eq!(isa.version, "24.0.0.0");
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        assert_eq!(abc.version, [24, 0, 0, 0]);
        let browser = AbcBrowser::parse(bytes.to_vec()).unwrap();
        assert_eq!(browser.header().unwrap().version_string, "24.0.0.0");
        for method in &abc.methods {
            let detail = browser.method(method.offset).unwrap();
            assert_eq!(detail.name, method.name);
            if let Some(code) = &method.code {
                let viewed = browser
                    .code(detail.reference(ObjectKind::Code).unwrap().offset)
                    .unwrap();
                assert_eq!(viewed.num_vregs, code.num_vregs);
                assert_eq!(viewed.num_args, code.num_args);
                assert_eq!(
                    browser.read_range(viewed.instructions).unwrap(),
                    code.bytes.read().unwrap()
                );
                assert!(!code.decode(&isa).unwrap().is_empty());
            }
        }
        let result = module::decompile(&abc, "&abc24&1", &isa).unwrap();
        let simple = result.simplified_source().unwrap();
        assert!(result.source.contains("defineProperties"));
        assert!(
            simple.contains("let plus = function(arg0, arg1)")
                && simple.contains("let Box = class {"),
            "{simple}"
        );
        assert!(
            !simple.contains("defineProperties") && !simple.contains(".prototype;"),
            "{simple}"
        );
        for generated in [result.source.clone(), simple] {
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function observe(source) {{
 const m=new vm.SourceTextModule(source);await m.link(request=>{{assert.equal(request,'./dep.js');return new vm.SourceTextModule('export const seed=37;');}});await m.evaluate();const ns=m.namespace;
 const log=[],marker={{}};const receiver={{tag:5,get method(){{log.push('get');return function(value){{log.push('call');assert.equal(this,receiver);return this.tag+value}}}}}};
 assert.equal(ns.invoke(receiver,7),12);assert.deepEqual(log,['get','call']);
 assert.throws(()=>ns.invoke({{get method(){{throw marker}}}},1),e=>e===marker);
 const first=ns.factory(19),second=ns.factory(23);assert.equal(first(),19);assert.equal(second(),23);
 assert.equal(first.name,'');assert.equal(first.length,0);
 for (const [key,arity] of [['Box',1],['plus',2],['invoke',2],['factory',1]]) {{
   for (const [property,value] of [['name',key],['length',arity]]) {{
     assert.deepEqual(Object.getOwnPropertyDescriptor(ns[key],property),{{value,writable:false,enumerable:false,configurable:true}});
   }}
 }}
 const box=new ns.Box(31);assert.equal(box.read(),31);assert.equal(Object.getOwnPropertyDescriptor(ns.Box.prototype,'read').enumerable,false);
 return [ns.imported(3),ns.plus(2,3),ns.plus('a','b'),ns.plus(2n,3n),box.value];
}}
(async()=>assert.deepEqual(await observe({generated}),await observe({original})))().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                generated = serde_json::to_string(&generated).unwrap(),
                original = serde_json::to_string(include_str!("fixtures/abc24/source.js")).unwrap()
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--experimental-vm-modules", "-e", &script])
                    .output()
                    .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn version_whitelist_remains_exact_in_both_readers() {
    for version in [[24, 0, 0, 1], [25, 0, 0, 0], [13, 0, 2, 0], [11, 0, 0, 0]] {
        let mut bytes = FIXTURES[0].to_vec();
        bytes[12..16].copy_from_slice(&version);
        assert!(
            Abc::parse(bytes.clone())
                .unwrap_err()
                .to_string()
                .contains("unsupported ABC version")
        );
        assert!(
            AbcBrowser::parse(bytes)
                .err()
                .unwrap()
                .to_string()
                .contains("unsupported ABC version")
        );
    }
}

#[test]
fn isa24_named_call_encodings_preserve_names_ids_registers_and_bounds() {
    let isa = Isa::load().unwrap();
    let cases: Vec<(&str, Vec<u8>, Vec<i64>)> = vec![
        (
            "callthis0withname",
            vec![221, 7, 0x34, 0x12, 9],
            vec![7, 0x1234, 9],
        ),
        (
            "callthis1withname",
            vec![222, 7, 0x34, 0x12, 9, 10],
            vec![7, 0x1234, 9, 10],
        ),
        (
            "callthis2withname",
            vec![223, 7, 0x34, 0x12, 9, 10, 11],
            vec![7, 0x1234, 9, 10, 11],
        ),
        (
            "callthis3withname",
            vec![224, 7, 0x34, 0x12, 9, 10, 11, 12],
            vec![7, 0x1234, 9, 10, 11, 12],
        ),
        (
            "callthisrangewithname",
            vec![225, 7, 4, 0x34, 0x12, 9],
            vec![7, 4, 0x1234, 9],
        ),
        (
            "wide.callthisrangewithname",
            vec![253, 20, 0, 1, 0x34, 0x12, 9],
            vec![256, 0x1234, 9],
        ),
    ];
    for (name, bytes, values) in cases {
        let decoded = isa.decode(&bytes).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].name, name);
        assert_eq!(decoded[0].size, bytes.len() as u32);
        assert_eq!(
            decoded[0]
                .operands
                .iter()
                .map(|o| o.value)
                .collect::<Vec<_>>(),
            values
        );
        assert_eq!(
            decoded[0]
                .operands
                .iter()
                .filter(|o| o.kind == OperandKind::StringId)
                .count(),
            1
        );
        assert_eq!(
            decoded[0].operands.last().unwrap().kind,
            OperandKind::Register
        );
        for end in 1..bytes.len() {
            assert!(isa.decode(&bytes[..end]).is_err(), "{name} at {end}");
        }
    }
}
