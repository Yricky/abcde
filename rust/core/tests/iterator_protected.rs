use abcde::{abc::Abc, analysis::Index, isa::Isa};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-protected/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-protected/o2.abc");

fn compare(name: &str, assertions: &str) {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(&format!("#{name}")))
            .unwrap();
        let recovered = abcde::decompile(&abc, m, &isa).unwrap();
        let index = Index::method(&recovered.lowered).unwrap();
        index.dataflow().unwrap();
        if name == "within" || name == "around" {
            assert!(!recovered.lowered.exception_origins.is_empty());
        }
        let original = include_str!("fixtures/iterator-protected/source.js").replace("export ", "");
        for source in [
            &recovered.source,
            &recovered.lowered.simplified_source().unwrap(),
        ] {
            let script = format!(
                "const assert=require('node:assert/strict');\n{original}\n{source}\nfor(const fn of [{name},{}]){{{assertions}}}",
                recovered.lowered.function.name
            );
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["-e", &script])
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
fn inner_catch_continues_but_failure_in_handler_closes_the_iterator() {
    compare(
        "within",
        r#"
    const log=[],body={},handler={},cleanup={};
    function* items() {try{yield 1;yield 2;yield 3;log.push('exhausted')}finally{log.push('close')}}
    const visit=x=>{log.push(x);if(x===2)throw body};
    assert.equal(fn(items(),visit,e=>{assert.equal(e,body);log.push('catch')}),2);
    assert.deepEqual(log,[1,2,'catch',3,'exhausted','close']);
    log.length=0;
    function* failing() {try{yield* items()}finally{throw cleanup}}
    assert.throws(()=>fn(failing(),visit,e=>{assert.equal(e,body);throw handler}),e=>e===handler);
    assert.deepEqual(log,[1,2,'close']);
    "#,
    );
}
