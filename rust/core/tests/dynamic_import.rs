use abcde::{abc::Abc, isa::Isa};
use std::process::Command;

const FIXTURES: [&[u8]; 2] = [
    include_bytes!("fixtures/dynamic-import/o0.abc"),
    include_bytes!("fixtures/dynamic-import/o2.abc"),
];

#[test]
fn imports_preserve_promises_chaining_and_rejection_outside_synchronous_catch() {
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        for readable in [false, true] {
            let mut generated = String::new();
            let mut names = vec![];
            for name in ["load", "caught", "chained", "awaited", "rejected"] {
                let method = abc
                    .methods
                    .iter()
                    .find(|m| m.name.ends_with(&format!("#{name}")))
                    .unwrap();
                let result = abcde::decompile(&abc, method, &Isa::load().unwrap()).unwrap();
                assert!(result.source.contains("import("));
                if name == "caught" || name == "chained" {
                    let instructions = method
                        .code
                        .as_ref()
                        .unwrap()
                        .decode(&Isa::load().unwrap())
                        .unwrap();
                    let pc = instructions
                        .iter()
                        .find(|i| i.name == "dynamicimport")
                        .unwrap()
                        .offset;
                    assert!(
                        result
                            .lowered
                            .exception_origins
                            .iter()
                            .any(|r| r.throw_offsets.contains(&pc))
                    );
                }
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
            let source = include_str!("fixtures/dynamic-import/source.js").replace("export ", "")
                + "\nreturn {load,caught,chained,awaited,rejected};";
            let script = format!(
                r#"
const assert = require('node:assert/strict');
globalThis.__abcde_import_error = {{ marker: 'import rejection' }};
async function observe(api) {{
 const promise = api.load();
 assert.ok(promise instanceof Promise);
 let settled = false;
 promise.then(() => {{settled = true}});
 assert.equal(settled, false);
 const namespace = await promise;
 assert.equal(namespace, await import('node:path'));
 const rejected = api.caught();
 assert.ok(rejected instanceof Promise);
 await assert.rejects(rejected, e => e.code === 'ERR_UNKNOWN_BUILTIN_MODULE');
 assert.equal(await api.rejected(), globalThis.__abcde_import_error);
 return [namespace.sep, await api.chained(), await api.awaited()];
}}
(async () => {{
 const source = new Function({source})(), recovered = new Function({generated})();
 assert.deepEqual(await observe(recovered), await observe(source));
}})().catch(e => {{console.error(e); process.exitCode = 1}});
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
fn unknown_specifier_coercion_timing_is_not_silently_changed() {
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#unknown"))
            .unwrap();
        let error = abcde::decompile(&abc, method, &Isa::load().unwrap())
            .err()
            .unwrap();
        assert!(format!("{error:#}").contains("unsupported_dynamic_import_specifier"));
    }
}
