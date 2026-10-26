mod common;
use abcde::{abc::Abc, cfg::Graph, isa::Isa};
use std::process::Command;

const FIXTURES: [&[u8]; 2] = [
    include_bytes!("fixtures/nested-array/o0.abc"),
    include_bytes!("fixtures/nested-array/o2.abc"),
];

#[test]
fn nested_private_objects_and_function_creation_preserve_array_initialization() {
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        for readable in [false, true] {
            let mut generated = String::new();
            let mut names = vec![];
            for name in ["nested", "caught", "functions"] {
                let method = abc
                    .methods
                    .iter()
                    .find(|m| m.name.ends_with(&format!("#{name}")))
                    .unwrap();
                let result = abcde::decompile(&abc, method, &Isa::load().unwrap()).unwrap();
                generated.push_str(&if readable {
                    abcde::emit::emit_with_imports(
                        &abcde::simplify::function(&result.lowered.function),
                        &result.lowered.imports,
                    )
                    .unwrap()
                } else {
                    result.source
                });
                names.push(format!("{name}:{}", result.lowered.function.name));
            }
            generated.push_str(&format!("\nreturn {{{}}};", names.join(",")));
            let source = include_str!("fixtures/nested-array/source.js").replace("export ", "")
                + "\nreturn {nested,caught,functions};";
            let script = format!(
                r#"
const assert = require('node:assert/strict');
const original = new Function({source})(), recovered = new Function({generated})();
function observe(f) {{
 let reads = 0;
 const input = {{ get name() {{ reads++; return 'route'; }} }};
 const a = f.nested(input), b = f.caught(input);
 const d = Object.getOwnPropertyDescriptor(a[0], 'builder');
 const marker = {{}};
 assert.equal(f.caught({{get name(){{throw marker}}}}), marker);
 assert.throws(() => f.nested({{get name(){{throw marker}}}}), e => e === marker);
 assert.notEqual(a[0].builder, b[0].builder);
 assert.throws(() => Reflect.construct(a[0].builder, []), TypeError);
 return [reads, a.length, a[0].routeName, a[0].builder(), a[0].builder.name,
  a[0].builder.length, d.enumerable, d.writable, d.configurable, f.functions()[0]()];
}}
assert.deepEqual(observe(recovered), observe(original));
// Named own definitions on the nested object bypass inherited setter hooks.
let setterCalls = 0;
Object.defineProperty(Object.prototype, 'routeName', {{set(){{setterCalls++}},configurable:true}});
try {{ assert.equal(recovered.nested({{name:'safe'}})[0].routeName, 'safe'); assert.equal(setterCalls, 0); }}
finally {{ delete Object.prototype.routeName; }}
"#,
                source = serde_json::to_string(&source).unwrap(),
                generated = serde_json::to_string(&generated).unwrap()
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["-e", &script])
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
fn array_length_definitions_keep_coercion_and_throwing_behavior() {
    for opcode in [219, 220] {
        // Array length is exotic: its value is coerced even for a fixed key.
        let result = common::decompile(
            &[5, 0, 97, 0, 96, 4, opcode, 0, 0, 0, 0, 100],
            1,
            4,
            &["length"],
        );
        common::execute(
            &result,
            r#"
            const marker = {};
            assert.throws(() => $FN({valueOf(){throw marker}}), e => e === marker);
            function observe(f) {
                let calls = 0;
                const value = {valueOf(){calls++;return 0}};
                assert.throws(() => f(value), TypeError);
                return calls;
            }
            assert.equal(observe($FN), observe(value => Object.defineProperty([], 'length',
                {value, writable:true, enumerable:true, configurable:true})));
            "#,
        );
        let abc = Abc::parse(common::fixture(
            &[
                5, 0, 97, 0, 96, 4, opcode, 0, 0, 0, 0, 2, 121, 0, 0, 0, 0, 100,
            ],
            1,
            4,
            &["length"],
            false,
        ))
        .unwrap();
        let method = &abc.methods[0];
        let instructions = method
            .code
            .as_ref()
            .unwrap()
            .decode(&Isa::load().unwrap())
            .unwrap();
        let graph = Graph::build(&instructions).unwrap();
        assert!(abcde::properties::recover(&abc, method, &instructions, &graph).is_err());
    }
}

#[test]
fn unknown_definition_targets_and_escaped_allocations_remain_rejected() {
    let isa = Isa::load().unwrap();
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#nested"))
            .unwrap();
        let code = method.code.as_ref().unwrap();
        let original = code.decode(&isa).unwrap();
        let index = original
            .iter()
            .position(|i| i.name == "definepropertybyname")
            .unwrap();
        let target = original[index]
            .operands
            .iter()
            .rposition(|o| o.kind == abcde::isa::OperandKind::Register)
            .unwrap();
        let mut instructions = original.clone();
        instructions[index].operands[target].value = i64::from(code.num_vregs + 3);
        let graph = Graph::build(&instructions).unwrap();
        let error = abcde::properties::recover(&abc, method, &instructions, &graph)
            .err()
            .unwrap();
        assert!(format!("{error:#}").contains("unproven_own_property_receiver"));
    }
    // Publish an alias through an ordinary store before writing the array index.
    let bytes = common::fixture(
        &[
            5, 0, 97, 0, 68, 1, 96, 1, 67, 0, 0, 0, 5, 2, 121, 0, 0, 0, 0, 100,
        ],
        2,
        4,
        &["value"],
        false,
    );
    let abc = Abc::parse(bytes).unwrap();
    let method = &abc.methods[0];
    let instructions = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let graph = Graph::build(&instructions).unwrap();
    assert!(abcde::properties::recover(&abc, method, &instructions, &graph).is_err());
}
