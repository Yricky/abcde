//! Short-circuit conditions sharing a branching tail in protected regions.
use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

#[test]
fn shared_tails_run_once_in_order_and_reset_between_iterations() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/shared-tail/o0.abc").as_slice(),
        include_bytes!("fixtures/shared-tail/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::recover_module(&abc, "&shared_tail&1", &isa).unwrap();
        Index::module(&module).unwrap().dataflow().unwrap();
        let full = module.emit(ModuleFormat::EcmaScript).unwrap();
        let simple = module.simplified_source(ModuleFormat::EcmaScript).unwrap();
        assert!(full.contains("__abc_join_"));
        assert!(!simple.contains("__abc_join_"), "{simple}");
        for source in [full, simple] {
            let script = format!(
                r#"
const assert = require("node:assert/strict"), vm = require("node:vm");
async function load(text) {{
    const mod = new vm.SourceTextModule(text);
    await mod.link(() => assert.fail()); await mod.evaluate();
    return mod.namespace;
}}
function run(ns, each, mask, accept, fail) {{
    const log=[], error={{}};
    function tick(name) {{
        log.push(name);
        if (name === fail) throw error;
    }}
    const input = n => ({{
        get a() {{tick("a"); return n & 1}},
        get b() {{tick("b"); return n & 2}},
        get c() {{tick("c"); return n & 4}},
        accept() {{tick("accept"); return accept}},
        run() {{tick("run"); return 1}},
        skip() {{tick("skip")}},
        finish() {{tick("finish");return 2}},
        recover(e) {{assert.equal(e, error);tick("recover");return 3}}
    }});
    try {{
        const s = input(mask);
        const value = each ? ns.each([s,input(0),input(4),input(0)],s) : ns.guarded(s);
        return [log, value];
    }} catch (e) {{
        assert.equal(e, error);
        return [log, "threw"];
    }}
}}
(async () => {{
    const orig = await load({}), actual = await load({});
    for (const each of [false,true]) for(let mask=0;mask<8;mask++)
        for (const accept of [true,false])
            for (const fail of ["a","b","c","accept","run","skip","finish",null])
                assert.deepEqual(run(actual,each,mask,accept,fail), run(orig,each,mask,accept,fail));
}})().catch(e=>{{console.error(e); process.exitCode = 1}});
"#,
                serde_json::to_string(include_str!("fixtures/shared-tail/source.js")).unwrap(),
                serde_json::to_string(&source).unwrap()
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--experimental-vm-modules", "-e", &script])
                    .output()
                    .unwrap();
            assert!(
                output.status.success(),
                "{}\n{source}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
