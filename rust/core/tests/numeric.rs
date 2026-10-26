use abcde::{abc::Abc, isa::Isa};
use std::process::Command;

#[test]
fn numeric_conversion_preserves_postfix_bigint_negative_zero_and_throwing_hooks() {
    for bytes in [
        include_bytes!("fixtures/numeric/o0.abc").as_slice(),
        include_bytes!("fixtures/numeric/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let isa = Isa::load().unwrap();
        for readable in [false, true] {
            let mut generated = String::new();
            let mut names = vec![];
            for name in ["postfix", "caught", "update"] {
                let method = abc
                    .methods
                    .iter()
                    .find(|m| m.name.ends_with(&format!("#{name}")))
                    .unwrap();
                let result = abcde::decompile(&abc, method, &isa).unwrap();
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
            generated.push_str(&format!("return {{{}}}", names.join(",")));
            let source = include_str!("fixtures/numeric/source.js").replace("export ", "")
                + "\nreturn {postfix,caught,update};";
            let script = format!(
                r#"
const assert=require('node:assert/strict');
const original=new Function({source})(), recovered=new Function({generated})();
function observe(api) {{
 const values=[undefined,null,true,false,'23','',-0,0,NaN,Infinity,-Infinity,1n,-9n];
 const numbers=values.map(v=>api.postfix(v));
 const trace=[];
 const value={{[Symbol.toPrimitive](hint){{trace.push(hint);return 17n}}}};
 let stored=value;
 const target={{get value(){{trace.push('get');return stored}},set value(v){{trace.push('set');stored=v}}}};
 assert.equal(api.update(target),17n);assert.equal(stored,18n);
 assert.deepEqual(trace,['get','number','set']);
 const marker={{}};
 assert.equal(api.caught({{valueOf(){{throw marker}}}}),marker);
 assert.throws(()=>api.postfix(Symbol('x')),TypeError);
 let setters=0;
 assert.throws(()=>api.update({{get value(){{return {{[Symbol.toPrimitive](){{throw marker}}}}}},set value(v){{setters++}}}}),e=>e===marker);
 assert.equal(setters,0);
 return numbers;
}}
assert.deepEqual(observe(recovered),observe(original));
const saved=globalThis.Number;globalThis.Number=()=>{{throw Error('must not call Number')}};
try {{assert.equal(recovered.postfix('41'),41);assert.equal(recovered.postfix(41n),41n);assert.ok(Object.is(recovered.postfix(-0),-0));}}
finally {{globalThis.Number=saved;}}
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
