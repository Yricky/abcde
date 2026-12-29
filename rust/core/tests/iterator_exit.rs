//! Execute only the public source, its two ABC variants and recovered views.
use abcde::{
    abc::Abc,
    analysis::Index,
    ir::Stmt,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-exit/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-exit/o2.abc");

#[test]
fn native_iteration_preserves_completion_order_and_error_priority() {
    compare_exits(
        [O0, O2],
        "&iterator_exit&1",
        include_str!("fixtures/iterator-exit/source.js"),
        5,
    );
}

const ONE_BREAK: [&[u8]; 2] = [
    include_bytes!("fixtures/iterator-one-break/o0.abc"),
    include_bytes!("fixtures/iterator-one-break/o2.abc"),
];

#[test]
fn a_verified_final_break_can_reuse_the_dead_next_method_register() {
    compare_exits(
        ONE_BREAK,
        "&iterator_one_break&1",
        include_str!("fixtures/iterator-one-break/source.js"),
        2,
    );
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(ONE_BREAK[1].to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#takeOne"))
        .unwrap();
    let code = method.code.as_ref().unwrap();
    let mut instructions = code.decode(&isa).unwrap();
    let head = instructions
        .iter()
        .position(|op| op.name == "getiterator")
        .unwrap();
    assert_eq!(
        instructions[head + 3].operand(0).unwrap(),
        instructions[head + 8].operand(0).unwrap()
    );
    let test = instructions[head + 6].offset;
    let end = instructions
        .iter()
        .position(|i| {
            i.offset
                == code
                    .tries
                    .iter()
                    .find(|t| t.start == instructions[head + 16].offset)
                    .unwrap()
                    .catches[0]
                    .handler_pc
        })
        .unwrap();
    let last = &mut instructions[end - 1];
    assert_eq!(last.name, "jmp");
    // A backedge would need the overwritten next method on iteration two.
    last.operands.last_mut().unwrap().value = i64::from(test) - i64::from(last.offset);
    let error = abcde::decompile_decoded_with_isa(&abc, method, &instructions, &isa)
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("invalid iterator scratch alias"),
        "{error:#}"
    );
}

const EARLY: [&[u8]; 2] = [
    include_bytes!("fixtures/iterator-early/o0.abc"),
    include_bytes!("fixtures/iterator-early/o2.abc"),
];

#[test]
fn split_item_and_detached_continue_keep_the_return_and_last_result() {
    compare_exits(
        EARLY,
        "&iterator_early&1",
        include_str!("fixtures/iterator-early/source.js"),
        2,
    );
}

fn compare_exits(fixtures: [&[u8]; 2], record: &str, original: &str, loops: usize) {
    let isa = Isa::load().unwrap();
    for bytes in fixtures {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, record, &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        assert_eq!(
            index
                .statements
                .iter()
                .filter(|s| matches!(s.node.kind, Stmt::ForOf { .. }))
                .count(),
            loops
        );
        assert!(
            index
                .statements
                .iter()
                .any(|s| matches!(s.node.kind, Stmt::Break))
        );
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = format!(
                r#"
const assert = require('node:assert/strict'), vm = require('node:vm');
async function load(text) {{
    const m = new vm.SourceTextModule(text);
    await m.link(() => assert.fail()); await m.evaluate(); return m.namespace;
}}
function observe(fn, event, close) {{
    let log=[], bodyError={{}}, closeError={{}}, item={{}}, result={{}}, n=0;
    const it = {{
        get next() {{
            log.push('next-get');
            return function() {{
                assert.equal(this,it); log.push('next');
                if (event === 'next') throw bodyError;
                let done = ++n > 2;
                return {{
                    get done() {{log.push('done');if(event==='done')throw bodyError;return done}},
                    get value() {{log.push('value');if(event==='value')throw bodyError;return n===2?item:null}}
                }};
            }}
        }},
        get return() {{
            assert.equal(this,it);log.push('return-get');
            if (close==='getter') throw closeError;
            if (close==='absent') return undefined;
            if (close==='null') return null;
            if (close==='noncallable') return 42;
            return function(...args) {{
                assert.equal(this,it);assert.deepEqual(args,[]);log.push('return');
                if (close==='call') throw closeError;
                if (close==='primitive') return 1;
                return {{get done() {{throw Error('unexpected inspection')}}}};
            }}
        }}
    }};
    const items={{[Symbol.iterator](){{log.push('iterator'); return it}}}};
    function test(x) {{
        log.push('test');
        if(event==='test')throw bodyError;
        return x===item && event!=='exhaust';
    }}
    function after(x) {{
        log.push(x===item?'map':'finish');
        if(event==='after') throw bodyError;
        return result;
    }}
    try {{
        const value = fn(items,test,after);
        return [log,'ok',value===item?'item':value===result?'result':value===bodyError?'caught-body':
            value===closeError?'caught-close':value instanceof TypeError?'caught-type':value];
    }} catch(e) {{
        if(e===item) return [log,'item'];
        if(e===bodyError) return [log,'body'];
        if(e===closeError) return [log,'close'];
        if(e instanceof TypeError) return [log,'type'];
        throw e;
    }}
}}
(async()=>{{
    const a=await load({}),b=await load({});
    for(const name of Object.keys(a))
      for(const event of ['normal','exhaust','test','after','next','done','value'])
        for(const close of ['absent','null','noncallable','getter','call','primitive','object'])
            assert.deepEqual(observe(b[name],event,close),observe(a[name],event,close),[name,event,close].join('/'));
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(original).unwrap(),
                serde_json::to_string(&source).unwrap()
            );
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &js])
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
fn mutated_completion_dataflow_and_external_entries_are_rejected() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#first"))
        .unwrap();
    let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let at = |pc| code.iter().position(|i| i.offset == pc).unwrap();
    assert!(abcde::decompile_decoded(&abc, method, &code).is_ok());
    let rejected = |changed: &[_], pc: u32| {
        let error = abcde::decompile_decoded(&abc, method, changed)
            .err()
            .unwrap_or_else(|| panic!("accepted corrupted close at {pc:#x}"));
        assert!(format!("{error:#}").contains("getiterator"), "{error:#}");
    };
    for (pc, operand, value) in [
        (0x34, 1, 1),                                 // wrong iterator snapshot
        (0x38, 0, 1),                                 // expose next as a callback
        (0x40, 0, 0x54 - 0x40),                       // skip setup
        (0x4a, 0, 8),                                 // do not mark generator as done
        (0x56, 1, code[at(0xf)].operand(1).unwrap()), // wrong return key
        (0x60, 0, 0x62 - 0x60),                       // call missing return
        (0x64, 1, 3),                                 // wrong receiver
        (0x6d, 1, 1),                                 // drop close exception
        (0x71, 1, 3),                                 // clobber result
        (0x89, 0, 3),                                 // check the wrong value
        (0x90, 0, 1),                                 // return a private value
        (0xb1, 0, 3),                                 // wrong throw priority
    ] {
        let mut changed = code.clone();
        changed[at(pc)].operands[operand].value = value;
        rejected(&changed, pc);
    }
    let mut changed = code.clone();
    changed[at(0x87)].name = "return".into();
    rejected(&changed, 0x87);
    let mut changed = code.clone();
    changed[at(0x38)].name = "sta".into();
    changed[at(0x38)].operands[0].value = 1;
    rejected(&changed, 0x38);

    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#leave"))
        .unwrap();
    let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let after = code.iter().position(|i| i.offset == 0xb4).unwrap();
    for r in [1, 7, 8] {
        let mut changed = code.clone();
        changed[after].operands[0].value = r;
        assert!(abcde::decompile_decoded(&abc, method, &changed).is_err());
    }
}

#[test]
fn each_early_exit_closes_once_and_preserves_the_other_body_arms() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/iterator-multi/o0.abc").as_slice(),
        include_bytes!("fixtures/iterator-multi/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_multi&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = format!(
                r#"
const assert = require('node:assert/strict'), vm = require('node:vm');
async function load(text) {{
    const m = new vm.SourceTextModule(text);
    await m.link(() => assert.fail()); await m.evaluate(); return m.namespace;
}}
function observe(fn,a,b,fail) {{
    const log=[], body={{}}, close={{}};
    function* items() {{
        try {{yield 1;yield 2;yield 3; log.push('exhausted')}}
        finally {{log.push('closed'); if(fail) throw close}}
    }}
    const check=(label,n)=>v=>{{log.push([label,v]); if (n===-1) throw body;return n===v}};
    try {{
        const saved = check('b',b);
        const value = fn(items(), check('a',a), saved, check('c',0));
        return [log,'ok',typeof value==='function'?value()===saved:value];
    }} catch(e) {{
        if(e===body) return [log,'body'];
        if(e===close) return [log,'close'];
        throw e;
    }}
}}
(async()=>{{
    const orig=await load({}),out=await load({});
    for(const name of Object.keys(orig))
        for(const a of [-1,0,1,2,3]) for(const b of [-1,0,1,2,3]) for(const fail of [false,true])
            assert.deepEqual(observe(out[name],a,b,fail),observe(orig[name],a,b,fail));
}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(include_str!("fixtures/iterator-multi/source.js")).unwrap(),
                serde_json::to_string(&source).unwrap()
            );
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &js])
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
fn one_corrupt_inline_exit_invalidates_the_whole_loop() {
    let abc = Abc::parse(include_bytes!("fixtures/iterator-multi/o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#choose"))
        .unwrap();
    let code = m.code.as_ref().unwrap().decode(&isa).unwrap();
    assert!(abcde::decompile_decoded(&abc, m, &code).is_ok());
    for pc in [0x40, 0x94, 0xa7, 0xf4] {
        let mut mutated = code.clone();
        let i = mutated.iter_mut().find(|i| i.offset == pc).unwrap();
        match pc {
            0x40 => i.operands[0].value = 0x54 - 0x40, // jump into first close
            0xa7 => i.operands[0].value = 0xbf - 0xa7, // jump into second
            0x94 => i.name = "callarg0".into(),        // do not erase a dead side effect
            _ => i.operands[0].value = 1,              // check saved value instead of result
        }
        let error = abcde::decompile_decoded(&abc, m, &mutated).err().unwrap();
        assert!(format!("{error:#}").contains("getiterator"), "{error:#}");
    }
}

#[test]
fn context_discovery_keeps_real_captures_and_private_completion_state_separate() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/iterator-multi/o0.abc").as_slice(),
        include_bytes!("fixtures/iterator-multi/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let index = abcde::context::ContextIndex::build(&abc, &isa).unwrap();
        let owner = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#later"))
            .unwrap();
        let parent = index
            .contexts
            .iter()
            .find(|c| c.method == owner.offset)
            .unwrap();
        let mut children = 0;
        for child in index
            .contexts
            .iter()
            .filter(|c| c.parent_context.as_ref() == Some(&parent.id))
        {
            let template = index.lower_template(&abc, &isa, &child.id).unwrap();
            assert_eq!(template.required_lexical.len(), 1);
            let binding = &template.required_lexical[0];
            assert_eq!((binding.owner_method, binding.slot), (owner.offset, 0));
            assert!(binding.initialized_binding.is_none());
            Index::template(&template).unwrap().dataflow().unwrap();
            children += 1;
        }
        assert_eq!(children, 2, "{:?}", index.diagnostics);
    }
}

#[test]
fn split_step_and_continue_targets_must_remain_private() {
    let abc = Abc::parse(EARLY[1].to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    for (name, pc, operand, value) in [
        ("run", 0x35, 0, 1),            // item clobbers the iterator
        ("run", 0x37, 1, 2),            // snapshot copies next instead of iterator
        ("run", 0x3d, 1, 4),            // callback reads private step
        ("run", 0xb9, 0, 4),            // final step is live after exhaustion
        ("scan", 0xcd, 0, 0x1a - 0xcd), // detached jump into the middle of the test
        ("scan", 0x40, 0, 0xa6 - 0x40), // continue bypasses the inline close
    ] {
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(&format!("#{name}")))
            .unwrap();
        let mut code = method.code.as_ref().unwrap().decode(&isa).unwrap();
        code.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, method, &code).is_err(),
            "accepted {name} at {pc:#x}"
        );
    }
}

#[test]
fn folded_done_test_frees_its_register_only_after_the_last_continue() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#mapped"))
        .unwrap();
    let isa = Isa::load().unwrap();
    let mut code = m.code.as_ref().unwrap().decode(&isa).unwrap();
    // Equivalent O2 allocation: the mapped value temporarily uses the old
    // done slot, then moves into the return slot before a folded false test.
    let replace = |code: &mut [abcde::isa::Instruction], pc: u32, bytes: &[u8]| {
        let slot = code.iter_mut().find(|i| i.offset == pc).unwrap();
        let mut op = isa.decode(bytes).unwrap().remove(0);
        op.offset = pc;
        op.size = slot.size;
        *slot = op;
    };
    replace(&mut code, 0x47, &[97, 2]);
    let copy = code.iter().find(|i| i.offset == 0x34).unwrap().clone();
    let slot = code.iter_mut().find(|i| i.offset == 0x49).unwrap();
    slot.name = copy.name;
    slot.operands = copy.operands;
    slot.acc = copy.acc;
    slot.operands[0].value = 1;
    slot.operands[1].value = 2;
    replace(&mut code, 0x4b, &[3]);
    let result = abcde::decompile_decoded(&abc, m, &code).unwrap();
    for src in [result.source, result.lowered.simplified_source().unwrap()] {
        let js = format!(
            r#"
const assert=require("node:assert/strict");
{src}
const log=[], marker={{}}, cleanup={{}};
function* items(){{try{{yield 1;yield 2;yield 3}}finally{{log.push('close')}}}}
assert.equal({name}(items(),x=>x===2,x=>x*10),20);
assert.equal({name}(items(),()=>false,()=>assert.fail()),"end");
assert.throws(()=>{name}(items(),()=>true,()=>{{throw marker}}),e=>e===marker);
assert.deepEqual(log,['close','close','close']);
"#,
            name = result.lowered.function.name
        );
        let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
            .args(["-e", &js])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}\n{src}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    for (pc, op) in [
        (0x38, &[97, 2][..]), // stale receiver state could reach a backedge
        (0x42, &[96, 2][..]), // reads a private flag
        (0x4b, &[96, 2][..]), // no folded test
    ] {
        let mut bad = code.clone();
        replace(&mut bad, pc, op);
        assert!(
            abcde::decompile_decoded(&abc, m, &bad).is_err(),
            "accepted {pc:x}"
        );
    }
}

#[test]
fn terminal_items_and_returns_inside_ordinary_loops_close_exactly_once() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/iterator-terminal/o0.abc").as_slice(),
        include_bytes!("fixtures/iterator-terminal/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_terminal&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = r#"
const vm=require('node:vm'), assert=require('node:assert/strict');
(async()=>{
    const m=new vm.SourceTextModule($SOURCE);
    await m.link(()=>assert.fail());await m.evaluate();
    const {first, required, find, visit}=m.namespace;
    const marker={},cleanup={},log=[];
    function* rows(id,items,fail=false) {
        try {for(const item of items) {log.push(id);yield item}}
        finally {log.push('close '+id);if(fail)throw cleanup}
    }
    assert.equal(first([]), undefined);
    assert.equal(first(rows('a',[marker,1])), marker);
    assert.throws(()=>first(rows('b',[marker],true)),e=>e===cleanup);
    assert.throws(()=>required(rows('c',[marker],true),x=>x),e=>e===marker);
    const hit=[null,marker,0];
    assert.equal(find(rows('d',[[],[0,0],hit,[marker]]),x=>x===marker),hit);
    assert.equal(visit(rows('e',[{items:rows('f',[0,1])},{items:rows('g',[2],true)}]),
        x=>{log.push('use '+x);if(x===2)throw marker}),marker);
    assert.deepEqual(log,['a','close a','b','close b','c','close c','d','d','d','close d',
        'e','f','f','use 1','close f','e','g','use 2','close g','close e']);
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SOURCE", &serde_json::to_string(&source).unwrap());
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &js])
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
fn a_reused_next_slot_cannot_continue_or_skip_the_close() {
    let abc = Abc::parse(include_bytes!("fixtures/iterator-terminal/o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    for (suffix, pc, target) in [("#first", 0x3d, 0x18), ("#find", 0xcd, 0x70)] {
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(suffix))
            .unwrap();
        let mut code = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let branch = code.iter_mut().find(|i| i.offset == pc).unwrap();
        assert!(matches!(branch.name.as_str(), "jmp" | "jnez"));
        branch.operands[0].value = target - i64::from(pc);
        assert!(abcde::decompile_decoded(&abc, method, &code).is_err());
    }
}
