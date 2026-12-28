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

#[test]
fn nested_cleanup_closes_in_reverse_order_and_preserves_the_original_error() {
    compare(
        "nested",
        r#"
    for(const where of ['ok','outer-iterator','outer-next','inner-iterator','inner-next','inner-value','visit']) {
        const log=[], marker={};
        const fail=label=>{if(where===label)throw marker};
        function items(name,value) {
            let count=0;
            return {
                [Symbol.iterator](){fail(name+'-iterator');return this},
                next(){
                    fail(name+'-next');
                    return {done: count++>0,get value(){fail(name+'-value');return value}}
                },
                return(){log.push(name);throw new Error('cleanup')}
            }
        }
        const inner=items('inner',42);
        const run=()=>fn(items('outer',inner),(group,item)=>{
            assert.equal(group,inner);assert.equal(item,42);log.push('visit');fail('visit')
        });
        if(where==='ok')assert.equal(run(),undefined);
        else assert.throws(run,e=>e===marker);
        const expected=where==='visit'?['visit','inner','outer']:where==='ok'?['visit']:
            where.startsWith('inner')?['outer']:[];
        assert.deepEqual(log,expected,where);
    }
    const actual=[];
    fn([[1,2],[],[3]],(group,item)=>actual.push([group.length,item]));
    assert.deepEqual(actual,[[2,1],[2,2],[1,3]]);
    "#,
    );
}

#[test]
fn projected_module_keeps_distinct_loop_origins_and_dataflow() {
    use abcde::{
        ir::Stmt,
        module::{self, ModuleFormat},
    };
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::recover_module(&abc, "&iterator_protected&1", &isa).unwrap();
        let index = Index::module(&module).unwrap();
        let flow = index.dataflow().unwrap();
        let mut origins = std::collections::BTreeSet::new();
        let mut count = 0;
        for (n, stmt) in index.statements.iter().enumerate() {
            if matches!(stmt.node.kind, Stmt::ForOf { .. }) {
                assert_eq!(flow.control.edges[n].normal.len(), 2);
                assert!(stmt.offsets.len() >= 34);
                for &pc in stmt.offsets {
                    assert!(
                        origins.insert((stmt.owner_method.unwrap(), pc)),
                        "shared protocol offset {pc:x}"
                    );
                }
                count += 1;
            }
        }
        assert_eq!(count, 5);
        for source in [
            module.emit(ModuleFormat::EcmaScript).unwrap(),
            module.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert_eq!(source.matches("for (const ").count(), 5);
            assert_eq!(source.matches("catch (").count(), 3);
            assert!(!source.contains("__abc_pc"));
        }
    }
}

#[test]
fn nested_exit_cannot_jump_past_the_parent_or_overwrite_its_state() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#nested"))
        .unwrap();
    let code = m.code.as_ref().unwrap().decode(&isa).unwrap();
    for (pc, operand, value) in [
        (0x80, 0, 0x14c - 0x80),  // skip the parent
        (0x117, 0, 0x18 - 0x117), // bypass the inner step
        (0x9c, 1, 1),             // leak parent next as a callback argument
        (0x4c, 1, 1),             // overwrite an outer snapshot
        (0x104, 1, 11),           // replace the saved user error on close
    ] {
        let mut bad = code.clone();
        bad.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, m, &bad).is_err(),
            "accepted pc {pc:x}"
        );
    }
}
