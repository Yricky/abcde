use abcde::{abc::Abc, isa::Isa};
use std::process::Command;

#[test]
fn deferred_captures_preserve_tdz_updates_exception_dispatch_and_invocation_identity() {
    for bytes in [
        include_bytes!("fixtures/deferred-capture/O0.abc").as_slice(),
        include_bytes!("fixtures/deferred-capture/O2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let isa = Isa::load().unwrap();
        for readable in [false, true] {
            let mut generated = String::new();
            let mut names = vec![];
            for name in ["deferred", "escaped", "guarded", "earlyWrite"] {
                let method = abc
                    .methods
                    .iter()
                    .find(|m| m.name.ends_with(&format!("#{name}")))
                    .unwrap();
                let result = abcde::decompile(&abc, method, &isa)
                    .unwrap_or_else(|e| panic!("{name}: {e:#}"));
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
            generated.push_str(&format!("return {{{}}};", names.join(",")));
            let original = include_str!("fixtures/deferred-capture/source.ts")
                .replace("export ", "")
                + "return {deferred, escaped, guarded, earlyWrite, asyncFactory};";
            let script = format!(
                r#"
const assert = require('node:assert/strict');
globalThis.__abc_uninitialized = 'must not bypass the local TDZ';
(async () => {{
for (const source of [{original},{generated}]) {{
 const f = new Function(source)();
 const a = f.deferred(true, undefined), b = f.deferred(false, 17);
 assert.equal(a.before, 'ReferenceError'); assert.equal(a.read(), undefined);
 assert.equal(b.before, undefined); assert.equal(b.read(), 17);
 a.write(23); assert.equal(a.read(), 23); assert.equal(b.read(), 17);
 let read; const failure = {{failure:1}};
 assert.throws(() => f.escaped(r=>{{read=r;assert.throws(r,{{name:'ReferenceError'}})}},()=>{{throw failure}}),e=>e===failure);
 assert.throws(read, {{name:'ReferenceError'}});
 const late = f.escaped(r=>{{read=r;assert.throws(r,{{name:'ReferenceError'}})}},()=>31);
 assert.equal(late,read); assert.equal(read(),31);
 const guarded = f.guarded(r=>assert.equal(r(),'ReferenceError'), 37);
 assert.equal(guarded(),37);
 const pair = f.earlyWrite(write=>assert.throws(()=>write(41),{{name:'ReferenceError'}}),43);
 assert.equal(pair.read(),43); pair.write(47); assert.equal(pair.read(),47);

}}
}})().catch(error=>{{console.error(error);process.exitCode=1;}});
"#,
                original = serde_json::to_string(&original).unwrap(),
                generated = serde_json::to_string(&generated).unwrap()
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["-e", &script])
                    .output()
                    .unwrap();
            assert!(
                output.status.success(),
                "{}\n{generated}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn normalized_async_capture_uses_effective_exception_layout() {
    let abc = Abc::parse(include_bytes!("fixtures/deferred-capture/O2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#asyncFactory"))
        .unwrap();
    let result = abcde::decompile(&abc, method, &isa).unwrap();
    for readable in [false, true] {
        let source = if readable {
            abcde::emit::emit_with_imports(
                &abcde::simplify::function(&result.lowered.function),
                &result.lowered.imports,
            )
            .unwrap()
        } else {
            result.source.clone()
        };
        let script = format!(
            "const assert=require('node:assert/strict');{source}\n(async()=>{{assert.equal(await {}(59)(),59)}})().catch(e=>{{console.error(e);process.exitCode=1}})",
            result.lowered.function.name
        );
        let output = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
            .args(["-e", &script])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{source}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn split_try_intervals_cannot_move_the_tdz_check_outside_the_emitted_catch() {
    use abcde::abc::{Catch, TryRegion};
    let mut abc = Abc::parse(include_bytes!("fixtures/deferred-capture/O0.abc").to_vec()).unwrap();
    let code = abc
        .methods
        .iter_mut()
        .find(|m| m.name == "#*@2*#read")
        .unwrap()
        .code
        .as_mut()
        .unwrap();
    // The original [6,17) catches both load and guard. Equal handler dispatch
    // alone is insufficient after splitting: [6,8) has no original throw site.
    code.tries = [(6, 2), (8, 9)]
        .into_iter()
        .map(|(start, length)| TryRegion {
            start,
            length,
            catches: vec![Catch {
                type_index: 0,
                handler_pc: 19,
                code_size: 17,
            }],
        })
        .collect();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#guarded"))
        .unwrap();
    let error = abcde::decompile(&abc, method, &Isa::load().unwrap())
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("unsupported_capture_initialization"));
}
