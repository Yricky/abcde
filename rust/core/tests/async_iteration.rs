use abcde::{abc::Abc, async_recovery, cfg::Graph, isa::Isa};

const O2: &[u8] = include_bytes!("fixtures/async-iteration/o2.abc");

#[test]
fn reject_spills_and_await_refreshes_require_proven_sources() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#collect"))
        .unwrap();
    let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let pos = |pc| code.iter().position(|i| i.offset == pc).unwrap();
    let recovered = async_recovery::recover(method, &code).unwrap();
    Graph::build_with_layout(&recovered.instructions, &recovered.layout).unwrap();
    assert_eq!(recovered.origin.await_offsets, vec![0x7d]);
    for pc in [0x4, 0x58, 0x7f, 0xd9, 0xe4, 0x117, 0x12d] {
        assert!(
            recovered.origin.reject_carrier_copies.contains(&pc),
            "missing {pc:x}"
        );
        assert!(recovered.origin.removed_offsets.contains(&pc));
    }
    for (pc, n, r) in [
        (0x58, 1, 3),  // stale snapshot on a throwing property read
        (0x60, 0, 9),  // expose a live private alias
        (0x77, 1, 5),  // different snapshot just before await
        (0x81, 1, 8),  // copy depends on resume result
        (0x83, 0, 3),  // clobber an ordinary local
        (0x96, 0, 18), // spill to a parameter
        (0x9c, 1, 3),  // clobber the reject alias
        (0xd9, 1, 8),  // use an unproven alias in the close handler
        (0x12b, 0, 3), // resolve an ordinary value
    ] {
        let mut changed = code.clone();
        changed[pos(pc)].operands[n].value = r;
        assert!(
            async_recovery::recover(method, &changed).is_err(),
            "accepted mutation at {pc:x}"
        );
    }
}

#[test]
fn async_body_rejection_keeps_original_error_when_iteration_close_also_fails() {
    use abcde::{
        analysis::Index,
        context::ContextIndex,
        module::{self, ModuleFormat},
    };
    use std::process::Command;
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/async-iteration/o0.abc").as_slice(),
        O2,
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&async_iteration&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        let index = ContextIndex::build(&abc, &isa).unwrap();
        assert_eq!(index.contexts.len(), 4, "{:?}", index.diagnostics);
        for c in index.contexts.iter().filter(|c| c.role == "function") {
            let t = index.lower_template(&abc, &isa, &c.id).unwrap();
            Index::template(&t).unwrap().dataflow().unwrap();
        }
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = format!(
                r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function load(src) {{
    const m=new vm.SourceTextModule(src);
    await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}}
async function observe(fn,asyncRead,what,close) {{
    const log=[],body={{}},cleanup={{}};
    let n=0;
    const iter={{
        next(){{
            log.push('next');
            if (what==='next')throw body;
            return {{done:n>=3,value:++n}};
        }},
        get return(){{
            log.push('getter');
            if(close==='get')throw cleanup;
            if(close==='missing')return undefined;
            return function(){{
                log.push('close');assert.equal(this,iter);
                if(close==='throw')throw cleanup;
                return close==='primitive'?null:{{}};
            }}
        }}
    }};
    function read(i) {{
        log.push('read'+i);if(i===2 && what==='sync')throw body;
        if(asyncRead)return Promise.resolve().then(()=>{{
            log.push('then'+i);if(i===2 && what==='reject')throw body;
            return 10*i;
        }});
    }}
    const promise=fn({{[Symbol.iterator](){{return iter}}}},read);
    log.push('returned');
    try {{
        const value=await promise;
        return [log,'ok',Array.isArray(value)?Array.from(value):value];
    }}catch(e){{assert.equal(e,body);return [log,'body']}}
}}
(async()=>{{
    const a=await load({}),b=await load({});
    for(const name of ['consume','collect'])
        for(const what of ['ok','sync','reject','next'])
            for(const close of ['ok','throw','get','primitive','missing'])
                assert.deepEqual(await observe(b[name],name==='collect',what,close),
                    await observe(a[name],name==='collect',what,close),[name,what,close].join('/'));
    for (const ns of [a,b]) {{
        const marker={{}};
        assert.equal(await ns.catchOne(()=>Promise.reject(marker),e=>e),marker);
    }}
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/async-iteration/source.js")).unwrap(),
                serde_json::to_string(&source).unwrap()
            );
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &script])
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
fn close_must_restore_the_original_exception_from_its_own_snapshot() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#collect"))
        .unwrap();
    let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let pos = |pc| code.iter().position(|i| i.offset == pc).unwrap();
    assert!(abcde::decompile_decoded(&abc, method, &code).is_ok());
    for (pc, operand, value) in [
        (0x5a, 1, 8),
        (0x6a, 1, 8),
        (0xe6, 1, 10),
        (0xf4, 0, 4),
        (0x119, 1, 5),
        (0x11d, 0, 4),
    ] {
        let mut changed = code.clone();
        changed[pos(pc)].operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, method, &changed).is_err(),
            "accepted {pc:x}"
        );
    }
}

#[test]
fn dead_carrier_moves_are_not_evidence_for_a_live_iterator_close() {
    use abcde::{
        analysis::Index,
        module::{self, ModuleFormat},
    };
    const O2: &[u8] = include_bytes!("fixtures/async-skipped-close/o2.abc");
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/async-skipped-close/o0.abc").as_slice(),
        O2,
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&async_skipped_close&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
(async()=>{
    const m=new vm.SourceTextModule($SRC);await m.link(()=>assert.fail());await m.evaluate();
    const marker={},log=[];
    let n=0;
    const items={
        [Symbol.iterator](){return this},
        next(){if(n===5)throw marker;return {value:++n,done:n>3}},
        get return(){assert.fail('unexpected early close')}
    };
    const result=await m.namespace.each(items,x=>{
        log.push(x);
        if(x===1)throw null;
        if(x===2)return Promise.reject(marker);
        return Promise.resolve(x);
    });
    assert.equal(result,1);assert.deepEqual(log,[1,2,3]);
    n=5;
    await assert.rejects(m.namespace.each(items,()=>assert.fail()),e=>e===marker);
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SRC", &serde_json::to_string(&src).unwrap());
            let out = std::process::Command::new(
                std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()),
            )
            .args(["--experimental-vm-modules", "-e", &script])
            .output()
            .unwrap();
            assert!(
                out.status.success(),
                "{}\n{src}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#each"))
        .unwrap();
    let raw = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let normalized = async_recovery::recover(method, &raw).unwrap();
    assert!(normalized.origin.removed_offsets.contains(&0x126));
    assert!(!normalized.origin.reject_carrier_copies.contains(&0x126));
    for (pc, operand, value) in [
        (0x126, 1, 22),           // argument instead of local
        (0x126, 1, 1),            // read the reject alias
        (0x12f, 0, 0x25 - 0x12f), // no forward rethrow
    ] {
        let mut bad = raw.clone();
        bad.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(
            async_recovery::recover(method, &bad).is_err(),
            "accepted {pc:x}"
        );
    }
    let mut live = raw;
    // A live handler cannot use the dead-edge rule to hide a stale
    // promise carrier. Redirect a reachable ordinary branch to it.
    live.iter_mut().find(|i| i.offset == 0x45).unwrap().operands[0].value = 0x124 - 0x45;
    live.iter_mut()
        .find(|i| i.offset == 0x126)
        .unwrap()
        .operands[1]
        .value = 7;
    assert!(async_recovery::recover(method, &live).is_err());
}
