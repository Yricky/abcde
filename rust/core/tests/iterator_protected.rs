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

#[test]
fn outer_catch_handles_acquisition_step_and_body_failures_after_close() {
    compare(
        "capture",
        r#"
    const error={},closeError={};
    for (const where of ['iterator','next','done','value','visit','ok']) {
        const log=[];
        let step=0;
        const at=label=>{log.push(label); if(where===label) throw error};
        const items={
            [Symbol.iterator](){
                at('iterator');
                return {
                    next(){at('next'); return {get done(){at('done');return step++>0},get value(){at('value');return 1}}},
                    return(){at('close');throw closeError}
                };
            }
        };
        assert.equal(fn(items,()=>at('visit')),where==='ok'?1:error);
        assert.equal(log.filter(x=>x==='close').length,Number(where==='visit'));
    }
    "#,
    );
}

#[test]
fn outer_handlers_cannot_read_hidden_iterator_state_or_bypass_close() {
    let isa = Isa::load().unwrap();
    let mut abc = Abc::parse(O2.to_vec()).unwrap();
    let index = abc
        .methods
        .iter()
        .position(|m| m.name.ends_with("#capture"))
        .unwrap();
    let m = &abc.methods[index];
    let mut code = m.code.as_ref().unwrap().decode(&isa).unwrap();
    // The outer handler must read the original error, never the iterator.
    let load = code.iter_mut().find(|i| i.offset == 0x64).unwrap();
    load.operands[0].value = 1;
    assert!(abcde::decompile_decoded(&abc, m, &code).is_err());
    // Earlier table entries take precedence. Moving the enclosing handler
    // to the front now skips the close handler on a body error.
    abc.methods[index]
        .code
        .as_mut()
        .unwrap()
        .tries
        .rotate_right(1);
    assert!(abcde::decompile(&abc, &abc.methods[index], &isa).is_err());
}

#[test]
fn optimized_handler_uses_the_saved_callback_on_every_exception_path() {
    compare(
        "around",
        r#"
    const body={}, cleanup={}, failed={}, seen=[];
    function* items() {try{yield 1}finally{seen.push('close');throw cleanup}}
    assert.equal(fn([],()=>assert.fail(),()=>assert.fail()),1);
    assert.equal(fn(items(),()=>{throw body},e=>{seen.push(e);return 42}),42);
    assert.deepEqual(seen,['close',body]);
    assert.throws(()=>fn({[Symbol.iterator](){throw body}},()=>assert.fail(),
        e=>{assert.equal(e,body);throw failed}),e=>e===failed);
    "#,
    );
}

#[test]
fn a_stale_handler_copy_or_intercepted_close_must_not_be_erased() {
    let isa = Isa::load().unwrap();
    let mut abc = Abc::parse(O2.to_vec()).unwrap();
    let index = abc
        .methods
        .iter()
        .position(|m| m.name.ends_with("#around"))
        .unwrap();
    let m = &abc.methods[index];
    let code = m.code.as_ref().unwrap().decode(&isa).unwrap();
    for (pc, value) in [(0x14, 15), (0x64, 15), (0xa4, 8), (0xac, 15)] {
        let mut bad = code.clone();
        bad.iter_mut().find(|i| i.offset == pc).unwrap().operands[1].value = value;
        assert!(
            abcde::decompile_decoded(&abc, m, &bad).is_err(),
            "accepted pc {pc:x}"
        );
    }
    // A close getter that throws would jump directly to the user catch
    // and mask the body error if this enclosing entry had priority.
    let tries = &mut abc.methods[index].code.as_mut().unwrap().tries;
    let last = tries.len() - 1;
    tries.swap(0, last);
    tries.swap(0, 2);
    assert!(abcde::decompile(&abc, &abc.methods[index], &isa).is_err());
}
