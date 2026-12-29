//! Serialized ABC exception tables reach the production decoder, CFG, IR and Oxc.
#[allow(dead_code)]
mod common;
use abcde::{
    Decompiled,
    abc::{Abc, Catch},
    exception::{Dispatch, ExceptionLayout},
    isa::Isa,
};
use common::{execute, fixture_with_tries};

type Try = (u32, u32, u32, u32, u32);
fn recover(
    code: &[u8],
    registers: u32,
    args: u32,
    strings: &[&str],
    tries: &[Try],
) -> anyhow::Result<Decompiled> {
    let abc = Abc::parse(fixture_with_tries(
        code,
        registers,
        args + 3,
        strings,
        tries,
    ))?;
    abcde::decompile(&abc, &abc.methods[0], &Isa::load()?)
}
fn rejects(code: &[u8], registers: u32, args: u32, tries: &[Try], expected: &str) {
    let error = recover(code, registers, args, &["value"], tries)
        .err()
        .expect("must reject");
    assert!(
        format!("{error:#}").contains(expected),
        "expected {expected}: {error:#}"
    );
}

#[test]
fn explicit_throw_catch_return_preserves_undefined_null_and_offsets() {
    for (opcode, expected) in [(0, "undefined"), (1, "null")] {
        let result = recover(
            &[opcode, 254, 0, 97, 0, 96, 0, 100],
            1,
            0,
            &[],
            &[(0, 3, 0, 3, 0)],
        )
        .unwrap();
        execute(&result, &format!("assert.equal($FN(),{expected});"));
        assert!(!result.lowered.state_machine);
        assert_eq!(result.lowered.exception_origins.len(), 1);
        assert_eq!(result.lowered.exception_origins[0].throw_offsets, vec![1]);
        assert!(result.source.contains("catch"));
        let json = serde_json::to_string(&result.lowered.function).unwrap();
        assert!(json.contains("\"Try\""));
        assert!(json.contains("\"finally\":[]"));
    }
}

#[test]
fn getter_failure_retains_register_and_original_exception_identity() {
    // v0=7; try { v0=arg0.value; return v0 } catch(e) { return arg1(e,v0) }
    let code = [
        98, 7, 0, 0, 0, 97, 0, 96, 5, 66, 0, 0, 0, 97, 0, 100, 97, 1, 96, 6, 43, 0, 1, 0, 100,
    ];
    let result = recover(&code, 2, 2, &["value"], &[(7, 9, 0, 16, 0)]).unwrap();
    execute(
        &result,
        r#"
const token={original:true}; let gets=0, catches=0;
const object={get value(){gets++;throw token}};
assert.equal($FN(object,(e,v)=>{catches++;assert.equal(e,token);assert.equal(v,7);return 42}),42);
assert.equal(gets,1); assert.equal(catches,1);
assert.equal($FN({value:11},()=>{throw Error('catch ran on normal path')}),11);
"#,
    );
    assert!(
        result
            .lowered
            .graph
            .throw_sites
            .iter()
            .any(|s| s.origin_pc == 9 && s.target == Dispatch::Handler(16))
    );
}

#[test]
fn call_mutation_survives_throw_null_without_snapshotting_heap() {
    let code = [96, 5, 41, 0, 100, 97, 0, 96, 6, 43, 0, 0, 4, 100];
    let result = recover(&code, 1, 3, &[], &[(0, 5, 0, 5, 0)]).unwrap();
    execute(
        &result,
        r#"
const shared={value:1};
assert.equal($FN(shared,()=>{shared.value=9;throw null},(e,obj)=>{assert.equal(e,null);assert.equal(obj,shared);return obj.value}),9);
assert.equal($FN(shared,()=>17,()=>{throw Error('normal path')}),17);
"#,
    );
}

#[test]
fn nested_first_match_dispatch_and_catch_rethrow_outer() {
    // Inner throws arg0; its catch throws arg1; outer returns its exception.
    let code = [96, 4, 254, 0, 97, 0, 96, 5, 254, 0, 100];
    let inner_first = [(0, 4, 0, 4, 0), (0, 10, 0, 10, 0)];
    let result = recover(&code, 1, 2, &[], &inner_first).unwrap();
    execute(&result, "const a={},b={};assert.equal($FN(a,b),b);");
    assert_eq!(result.lowered.exception_origins.len(), 2);
    let outer_first = [inner_first[1], inner_first[0]];
    let result = recover(&code, 1, 2, &[], &outer_first).unwrap();
    execute(&result, "const a={},b={};assert.equal($FN(a,b),a);");
    assert_eq!(result.lowered.exception_origins.len(), 1);
}

#[test]
fn protected_conditional_paths_and_pure_success_epilogue() {
    // false -> catch return null, true -> success value 7.
    let code = [96, 3, 79, 8, 98, 7, 0, 0, 0, 100, 1, 254, 0, 100];
    let result = recover(&code, 0, 1, &[], &[(0, 13, 0, 13, 0)]).unwrap();
    execute(
        &result,
        "assert.equal($FN(true),7);assert.equal($FN(false),null);",
    );
    // Real compiler pattern: success assignment after protected end, catch skips it.
    let code = [
        3, 97, 0, 96, 5, 41, 0, 2, 97, 1, 77, 4, 77, 6, 96, 1, 97, 0, 96, 0, 100,
    ];
    let result = recover(&code, 2, 1, &[], &[(3, 7, 0, 12, 0)]).unwrap();
    execute(
        &result,
        "assert.equal($FN(()=>{}),true);assert.equal($FN(()=>{throw 8}),false);",
    );
}

#[test]
fn handler_metadata_size_is_not_control_flow_extent() {
    let code = [1, 254, 0, 97, 0, 98, 17, 0, 0, 0, 100];
    for size in [0, 2, 8] {
        let result = recover(&code, 1, 0, &[], &[(0, 3, 0, 3, size)]).unwrap();
        execute(&result, "assert.equal($FN(),17);");
    }
}

#[test]
fn multiple_normal_exits_can_join_when_catch_returns_early() {
    // Two normal exits (8 and 10) join at 12; the catch returns at 18.
    let result = recover(
        &[
            96, 3, 41, 0, 96, 4, 79, 4, 77, 4, 77, 2, 98, 17, 0, 0, 0, 100, 100,
        ],
        0,
        2,
        &[],
        &[(0, 8, 0, 18, 0)],
    )
    .unwrap();
    execute(
        &result,
        "let calls=0;const marker={};for(const cond of [true,false]){assert.equal($FN(()=>{calls++},cond),17);assert.equal($FN(()=>{calls++;throw marker},cond),marker);}assert.equal(calls,4);",
    );
    assert_eq!(result.lowered.exception_origins[0].throw_offsets, vec![2]);
    // A call on one normal exit is outside the protected range. Pulling it
    // into this try would change its dispatch, so the new join rule rejects it.
    let error = recover(
        &[
            96, 3, 41, 0, 96, 4, 79, 4, 41, 0, 77, 2, 98, 17, 0, 0, 0, 100, 100,
        ],
        0,
        2,
        &[],
        &[(0, 8, 0, 18, 0)],
    )
    .err()
    .unwrap();
    assert!(format!("{error:#}").contains("source nesting changes dispatch"));
}

#[test]
fn rejects_handler_ordinary_entry_and_single_block_backedge() {
    rejects(
        &[1, 77, 2, 100],
        0,
        0,
        &[(0, 1, 0, 3, 0)],
        "handler has ordinary entry",
    );
    rejects(
        &[96, 3, 41, 0, 77, 252, 100],
        0,
        1,
        &[(0, 6, 0, 6, 0)],
        "cyclic/backward",
    );
}

#[test]
fn empty_catch_can_share_a_void_return_with_normal_completion() {
    // call arg0; jump to the same returnundefined used as catch entry.
    let result = recover(&[96, 3, 41, 0, 77, 2, 101], 0, 1, &[], &[(0, 4, 0, 6, 0)]).unwrap();
    execute(
        &result,
        "let calls=0;assert.equal($FN(()=>{calls++;return 9}),undefined);assert.equal($FN(()=>{calls++;throw 7}),undefined);assert.equal(calls,2);",
    );
    assert_eq!(result.lowered.exception_origins[0].throw_offsets, vec![2]);
}

#[test]
fn handler_environment_joins_use_each_throw_point_and_cleanup() {
    // Calls before and after allocation reach one catch with different stacks.
    rejects(
        &[96, 3, 41, 0, 9, 1, 96, 3, 41, 0, 100, 100],
        0,
        1,
        &[(0, 11, 0, 11, 0)],
        "incompatible_lexical_stack",
    );
    // Both throw sites have the same frame; handler pops it and returns exception.
    let code = [9, 1, 96, 3, 41, 0, 100, 105, 100];
    let result = recover(&code, 0, 1, &[], &[(2, 5, 0, 7, 0)]).unwrap();
    execute(
        &result,
        "const e={};assert.equal($FN(()=>{throw e}),e);assert.equal($FN(()=>7),7);",
    );
    // A failing call must not promote an uninitialized local slot to a value.
    let code = [9, 1, 96, 3, 41, 0, 61, 0, 100, 60, 0, 254, 9, 0, 0, 100];
    rejects(&code, 0, 1, &[(2, 7, 0, 9, 0)], "unresolved_tdz_check");
}

#[test]
fn serialized_layout_order_half_open_bounds_and_validation() {
    let bytes = fixture_with_tries(
        &[1, 254, 0, 97, 0, 96, 0, 100],
        1,
        3,
        &[],
        &[(0, 3, 0, 3, 0), (0, 1, 0, 7, 0)],
    );
    let mut abc = Abc::parse(bytes).unwrap();
    let instructions = Isa::load()
        .unwrap()
        .decode(&abc.methods[0].code.as_ref().unwrap().bytes.read().unwrap())
        .unwrap();
    let code = abc.methods[0].code.as_mut().unwrap();
    let layout = ExceptionLayout::new(code, &instructions).unwrap();
    assert_eq!(
        layout.regions.iter().map(|r| r.handler).collect::<Vec<_>>(),
        vec![3, 7]
    );
    assert_eq!(layout.dispatch(0), Dispatch::Handler(3));
    assert_eq!(layout.dispatch(2), Dispatch::Handler(3));
    assert_eq!(layout.dispatch(3), Dispatch::Propagate);
    code.tries.swap(0, 1);
    assert_eq!(
        ExceptionLayout::new(code, &instructions)
            .unwrap()
            .dispatch(0),
        Dispatch::Handler(7)
    );
    code.tries.truncate(1);
    code.tries[0].catches.push(Catch {
        type_index: 0,
        handler_pc: 3,
        code_size: 0,
    });
    assert!(ExceptionLayout::new(code, &instructions).is_err());
    for entry in [
        (0, 0, 0, 3, 0),
        (2, 1, 0, 3, 0),
        (0, 2, 0, 3, 0),
        (0, 3, 1, 3, 0),
        (0, 3, 0, 2, 0),
        (0, 3, 0, 3, 1),
        (0, 3, 0, 8, 0),
    ] {
        assert!(
            recover(&code.bytes.read().unwrap(), 1, 0, &[], &[entry]).is_err(),
            "accepted malformed {entry:?}"
        );
    }
    rejects(
        &[1, 1, 1, 1, 1, 100, 100],
        0,
        0,
        &[(0, 3, 0, 5, 0), (2, 3, 0, 6, 0)],
        "crossing",
    );
}

#[test]
fn only_throwing_instructions_inside_exact_protected_bounds_are_caught() {
    let code = [
        96, 4, 66, 0, 0, 0, 97, 0, 96, 4, 66, 0, 1, 0, 97, 0, 77, 3, 100, 96, 4, 66, 0, 2, 0, 100,
    ];
    let result = recover(
        &code,
        1,
        1,
        &["before", "inside", "after"],
        &[(8, 8, 0, 18, 1)],
    )
    .unwrap();
    assert_eq!(result.lowered.exception_origins[0].throw_offsets, vec![10]);
    execute(
        &result,
        r#"
const before={},inside={},after={};
assert.throws(()=>$FN({get before(){throw before}}),e=>e===before);
assert.equal($FN({before:1,get inside(){throw inside},get after(){throw Error('after ran')}}),inside);
assert.throws(()=>$FN({before:1,inside:2,get after(){throw after}}),e=>e===after);
assert.equal($FN({before:1,inside:2,after:3}),3);
"#,
    );
}

#[test]
fn implicit_conversion_setter_and_constructor_exceptions_keep_identity() {
    let addition = recover(
        &[98, 7, 0, 0, 0, 97, 0, 96, 4, 10, 0, 0, 100, 100],
        1,
        1,
        &[],
        &[(7, 6, 0, 13, 0)],
    )
    .unwrap();
    execute(
        &addition,
        "const token={};let calls=0;assert.equal($FN({valueOf(){calls++;throw token}}),token);assert.equal(calls,1);",
    );
    let setter = recover(
        &[98, 7, 0, 0, 0, 67, 0, 0, 0, 3, 100, 100],
        0,
        1,
        &["value"],
        &[(0, 11, 0, 11, 0)],
    )
    .unwrap();
    execute(
        &setter,
        "const token={};let seen;assert.equal($FN({set value(v){seen=v;throw token}}),token);assert.equal(seen,7);",
    );
    let constructor = recover(&[8, 0, 1, 3, 100, 100], 0, 1, &[], &[(0, 5, 0, 5, 0)]).unwrap();
    execute(
        &constructor,
        "const token={};assert.equal($FN(function(){throw token}),token);assert.equal($FN(function(){this.value=7}).value,7);",
    );
}

#[test]
fn rejects_unproven_protected_protocols_dead_regions_and_budget_exhaustion() {
    rejects(
        &[174, 100, 100],
        0,
        0,
        &[(0, 2, 0, 2, 0)],
        "unproven protected opcode",
    );
    rejects(
        &[101, 1, 254, 0, 100],
        0,
        0,
        &[(1, 3, 0, 4, 0)],
        "unreachable protected region",
    );
    let mut code = vec![0; 2002];
    code.extend([100, 100]);
    rejects(
        &code,
        0,
        0,
        &vec![(0, 2003, 0, 2003, 0); 500],
        "analysis budget",
    );
}

#[test]
fn empty_catch_cleanup_can_only_elide_an_isolated_identity_rethrow() {
    // The optimizer saved the exception, copied two locals and popped a
    // lexical environment on an unreachable cleanup path.
    let code = [
        9, 1, 77, 12, 97, 0, 69, 1, 2, 105, 96, 0, 254, 0, 105, 96, 6, 100,
    ];
    let empty = (2, 0, 0, 4, 10);
    let recovered = recover(&code, 3, 1, &[], &[empty]).unwrap();
    assert!(recovered.lowered.exception_origins.is_empty());
    for pc in [2, 4, 6, 9, 10, 12] {
        assert!(recovered.lowered.elided_offsets.contains(&pc));
    }
    execute(&recovered, "const obj={};assert.equal($FN(obj),obj);");
    for (at, byte) in [
        (3, 10), // jump into the stub
        (7, 0),  // clobber the saved exception
        (7, 3),  // write an implicit argument
        (8, 8),  // bad register
        (9, 0),  // a non-cleanup operation
        (11, 1), // rethrow another register
    ] {
        let mut wrong = code;
        wrong[at] = byte;
        rejects(&wrong, 3, 1, &[empty], "invalid protected boundary");
    }
    rejects(
        &code,
        3,
        1,
        &[empty, (0, 2, 0, 6, 0)],
        "invalid protected boundary",
    );
    rejects(
        &code,
        3,
        1,
        &[(2, 0, 0, 4, 8)],
        "invalid protected boundary",
    );
}

#[test]
fn empty_catch_shares_a_live_continuation_without_catching_its_exceptions() {
    // A local snapshot survives both exits. The handler starts with a copy
    // and a fresh load before invoking a callback outside the protected range.
    let code = [
        96, 6, 97, 0, 96, 5, 41, 0, 97, 0, 77, 2, 69, 1, 0, 96, 7, 42, 0, 1, 100,
    ];
    let result = recover(&code, 2, 3, &[], &[(4, 6, 0, 12, 0)]).unwrap();
    assert_eq!(result.lowered.exception_origins[0].throw_offsets, vec![6]);
    execute(
        &result,
        r#"
        const fallback={}, value={}, error={}, after={};
        let n=0;
        assert.equal($FN(()=>value, fallback, x=>{n++;return x}),value);
        assert.equal($FN(()=>{throw error}, fallback, x=>{n++;return x}),fallback);
        assert.throws(()=>$FN(()=>{throw error},fallback,()=>{n++;throw after}),e=>e===after);
        assert.equal(n,3);
    "#,
    );
    // A store of ACC before the overwrite would consume the two different
    // incoming values. It must not be treated as an empty catch.
    rejects(
        &[96, 4, 41, 0, 77, 2, 97, 0, 0, 100],
        1,
        1,
        &[(0, 4, 0, 6, 0)],
        "handler has ordinary entry",
    );
}

#[test]
fn large_protected_runs_retain_individual_throw_sites_and_disjoint_handlers() {
    // The raw graph splits after each call. A single straight-line try
    // does not need a quadratic postdominator matrix for these boundaries.
    let mut code = Vec::new();
    for _ in 0..540 {
        code.extend([96, 3, 41, 0]);
    }
    let end = code.len() as u32;
    code.extend([100, 100, 100]);
    let tries = [(0, 1080, 0, end + 1, 0), (1080, 1080, 0, end + 2, 0)];
    let result = recover(&code, 0, 1, &[], &tries).unwrap();
    assert!(result.lowered.graph.blocks.len() > 512);
    let origins = &result.lowered.exception_origins;
    assert_eq!(origins.len(), 2);
    for &(start, _, _, handler, _) in &tries {
        let origin = origins.iter().find(|r| r.start == start).unwrap();
        assert_eq!(origin.handler, handler);
        assert_eq!(
            origin.throw_offsets,
            (0..270).map(|i| start + 4 * i + 2).collect::<Vec<_>>()
        );
    }
    execute(
        &result,
        r#"
for(const stop of [1,270,271,540,541]){
    let n=0; const marker={};
    const value=$FN(()=>{if(++n===stop)throw marker;return n});
    assert.equal(n,Math.min(stop,540));assert.equal(value,stop<=540?marker:540);
}"#,
    );
}

#[test]
fn a_protected_cycle_with_an_exception_only_exit_has_no_normal_fallthrough() {
    // Initial prefix, then two calls per iteration. The exception is the
    // only exit and must retain its identity at either call.
    let result = recover(
        &[0, 96, 3, 41, 0, 96, 3, 41, 0, 77, 248, 100],
        0,
        1,
        &[],
        &[(0, 9, 0, 11, 0)],
    )
    .unwrap();
    execute(
        &result,
        r#"
for (const limit of [1,2,5,6]) {
    const marker={};let n=0;
    assert.equal($FN(()=>{if (++n===limit)throw marker}),marker);
    assert.equal(n,limit);
}"#,
    );
    assert_eq!(
        result.lowered.exception_origins[0].throw_offsets,
        vec![3, 7]
    );
}

#[test]
fn individual_loop_exits_apply_only_their_own_copies() {
    use abcde::{
        analysis::Index,
        module::{self, ModuleFormat},
    };
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/protected-loop-exits/o0.abc").as_slice(),
        include_bytes!("fixtures/protected-loop-exits/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&protected_loop_exits&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
(async()=>{
    const m=new vm.SourceTextModule($SRC);
    await m.link(()=>assert.fail());await m.evaluate();
    const {select,consume}=m.namespace;
    const marker={},fallback={};let n=0;
    const [count,error]=consume({next(){if(++n===7)throw marker;return {ok:n%2}}});
    assert.equal(count,3);assert.equal(error,marker);
    function items(){let i=0;return {more(){return i<4},read(){return ++i}}}
    assert.deepEqual(select(items(),i=>i===3,fallback),[3,fallback]);
    assert.deepEqual(select(items(),()=>false,fallback),[fallback,fallback]);
    assert.equal(select(items(),()=>{throw marker},fallback),marker);
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SRC", &serde_json::to_string(&src).unwrap());
            let out = std::process::Command::new(
                std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()),
            )
            .args(["--experimental-vm-modules", "-e", &js])
            .output()
            .unwrap();
            assert!(
                out.status.success(),
                "{}\n{src}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn nested_backedges_and_private_latches_preserve_iteration_order() {
    use abcde::{
        analysis::Index,
        module::{self, ModuleFormat},
    };
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/loop-latches/o0.abc").as_slice(),
        include_bytes!("fixtures/loop-latches/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&loop_latches&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script=r#"
const vm=require("node:vm"),assert=require("node:assert/strict");
async function run(src) {
    const m=new vm.SourceTextModule(src);await m.link(()=>assert.fail());await m.evaluate();
    const {nested,until,carry}=m.namespace, log=[];
    const rows=[()=>[2,1],()=>assert.fail(),()=>{throw 7},()=>[],()=>[3,4]];
    log.push(nested(rows,i=>i===1,(i,x)=>{log.push([i,x]);return x}));
    for(const stop of [0,1,3,4]){
        let n=0;
        log.push(until(()=>++n<=3,()=>{log.push(n);return n===stop},()=>{throw 'done'}));
        log.push(n);
    }
    for (let stop=0;stop<=5;stop++) {
        let n=0;
        log.push(carry(()=>++n<=5,x=>x<2,x=>{log.push([n,x]);if(n===stop)throw 'stop';return x+1}));
    }
    return log;
}
(async()=>assert.deepEqual(await run($SOURCE),await run($ORIGINAL)))().catch(e=>{console.error(e);process.exitCode=1});
"#
                .replace("$ORIGINAL",&serde_json::to_string(include_str!("fixtures/loop-latches/source.js")).unwrap())
                .replace("$SOURCE",&serde_json::to_string(&source).unwrap());
            let output = std::process::Command::new(
                std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()),
            )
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

#[test]
fn empty_user_catch_has_no_ordinary_or_exceptional_entry() {
    use abcde::{
        analysis::Index,
        module::{self, ModuleFormat},
    };
    const O0: &[u8] = include_bytes!("fixtures/empty-user-catch/o0.abc");
    let isa = Isa::load().unwrap();
    for bytes in [
        O0,
        include_bytes!("fixtures/empty-user-catch/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&empty_user_catch&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        assert_eq!(m.lowered.exception_origins.len(), 1);
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script=r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
(async()=>{
    const m=new vm.SourceTextModule($SRC);await m.link(()=>assert.fail());await m.evaluate();
    const {silent,choose}=m.namespace,cause={},result={};
    const bad=()=>assert.fail();
    assert.equal(silent(bad,()=>result),result);
    assert.equal(choose(true,bad,bad,()=>result),result);
    let calls=0;
    assert.equal(choose(false,e=>{calls++;assert.equal(e,cause)},()=>{throw cause},()=>result),result);
    assert.equal(calls,1);
    assert.throws(()=>silent(bad,()=>{throw cause}),e=>e===cause);
})().catch(e=>{console.error(e);process.exitCode=1});
"#.replace("$SRC",&serde_json::to_string(&src).unwrap());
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
    let mut abc = Abc::parse(O0.to_vec()).unwrap();
    let code = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#choose"))
        .unwrap()
        .code
        .as_mut()
        .unwrap();
    let ins = code.decode(&isa).unwrap();
    for (at, value) in [
        (0x15, 0x19 - 0x15),
        (0x17, 0x19 - 0x17),
        (0x32, 0x21 - 0x32),
        (0x19, 255),
    ] {
        let mut bad = ins.clone();
        bad.iter_mut()
            .find(|i| i.offset == at)
            .unwrap()
            .operands
            .last_mut()
            .unwrap()
            .value = value;
        assert!(ExceptionLayout::new(code, &bad).is_err(), "accepted {at:x}");
    }
    code.tries[1].catches[0].handler_pc = 0x19;
    assert!(ExceptionLayout::new(code, &ins).is_err());
}
