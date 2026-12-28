mod common;
use abcde::{abc::Abc, isa::Isa};
use common::{decompile, execute, fixture};

#[test]
fn unused_hidden_argument_copies_are_elided_but_live_ones_are_rejected() {
    // Two hidden arguments copied to never-read locals, followed by a real user parameter.
    let code = [68, 0x20, 68, 0x31, 96, 5, 100];
    let result = decompile(&code, 2, 4, &[]);
    assert_eq!(result.lowered.elided_offsets, vec![0, 2]);
    execute(&result, "assert.equal($FN(42), 42);");
    // A direct read, and implicit reads after the start of call/new register ranges,
    // must prevent elimination. These must still fail function-kind recovery.
    for tail in [
        vec![96, 1, 100],
        vec![96, 5, 115, 0, 2, 0, 100],
        vec![96, 5, 49, 0, 1, 0, 100],
        vec![8, 0, 2, 0, 100],
    ] {
        let mut code = vec![68, 0x31];
        code.extend(tail);
        let abc = Abc::parse(fixture(&code, 2, 4, &[], false)).unwrap();
        let error = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
            .err()
            .unwrap();
        assert!(
            format!("{error:#}").contains("FunctionObject/NewTarget"),
            "{error:#}"
        );
    }
}

#[test]
fn valid_abc_reaches_oxc_and_node() {
    let mut code = vec![98]; // ldai 42; return
    code.extend_from_slice(&42i32.to_le_bytes());
    code.push(100);
    let result = decompile(&code, 0, 3, &[]);
    assert!(!result.lowered.state_machine);
    assert!(result.source.contains("function fn_fixture_"));
    execute(&result, "assert.equal($FN(), 42);");
}

#[test]
fn noncommutative_arithmetic_preserves_register_accumulator_order() {
    for (opcode, assertion) in [
        (11, "assert.equal($FN(20, 3), 17);"),
        (13, "assert.equal($FN(20, 4), 5);"),
        (14, "assert.equal($FN(20, 6), 2);"),
        (
            17,
            "assert.equal($FN(2, 9), true); assert.equal($FN(9, 2), false);",
        ),
        (21, "assert.equal($FN(3, 2), 12);"),
        (27, "assert.equal($FN(2, 3), 8);"),
        (10, "assert.equal($FN('left', 'right'), 'leftright');"),
    ] {
        let result = decompile(&[96, 4, opcode, 0, 3, 100], 0, 5, &[]);
        execute(&result, assertion);
    }
}

#[test]
fn jeqz_and_jnez_follow_ark_boolean_and_number_semantics() {
    // Load arg0, branch to true, otherwise return false.
    for (opcode, assertions) in [
        (
            79,
            "for (const x of [false, 0, -0]) assert.equal($FN(x), true);\nfor (const x of [null, undefined, true, 1, -1, NaN, Infinity, 0n, 1n, '', '0', [], {}]) assert.equal($FN(x), false);",
        ),
        (
            81,
            "for (const x of [true, 1, -1, NaN, Infinity]) assert.equal($FN(x), true);\nfor (const x of [null, undefined, false, 0, -0, 0n, 1n, '', '1', [], {}]) assert.equal($FN(x), false);",
        ),
    ] {
        let result = decompile(&[96, 3, opcode, 4, 3, 100, 2, 100], 0, 4, &[]);
        assert!(!result.lowered.state_machine);
        execute(&result, assertions);
    }
}

#[test]
fn increment_and_decrement_use_to_numeric_once_and_preserve_bigint() {
    let increment = decompile(&[96, 3, 33, 0, 100], 0, 4, &[]);
    execute(
        &increment,
        "assert.equal($FN(2n), 3n); assert.equal($FN('7'), 8);\nlet conversions = 0; assert.equal($FN({valueOf(){conversions++; return '9';}}), 10); assert.equal(conversions, 1);",
    );
    let decrement = decompile(&[96, 3, 34, 0, 100], 0, 4, &[]);
    execute(
        &decrement,
        "assert.equal($FN(2n), 1n); assert.equal($FN('7'), 6);",
    );
}

#[test]
fn backward_branch_state_machine_terminates_with_correct_result() {
    // v0 = arg0; while (v0 !== 0) --v0; return v0.
    let code = [
        96, 4, 97, 0, 96, 0, 79, 8, 34, 0, 97, 0, 77, 248, 96, 0, 100,
    ];
    let result = decompile(&code, 1, 4, &[]);
    assert!(result.lowered.state_machine);
    execute(
        &result,
        "assert.equal($FN(0), 0); assert.equal($FN(1), 0); assert.equal($FN(10), 0);",
    );
}

#[test]
fn explicit_receiver_call_evaluates_getter_once_and_ignores_own_call_property() {
    // arg0.method getter -> accumulator; call accumulator with arg0 as receiver.
    let result = decompile(&[96, 3, 66, 0, 0, 0, 45, 0, 3, 100], 0, 4, &["method"]);
    execute(
        &result,
        "let gets = 0; let calls = 0;\nconst receiver = { value: 41, get method() { gets++; const fn = function() {calls++; assert.equal(this, receiver); return this.value + 1;}; Object.defineProperty(fn, 'call', {get(){throw new Error('must not read fn.call');}}); return fn; }};\nassert.equal($FN(receiver), 42); assert.equal(gets, 1); assert.equal(calls, 1);",
    );
}

#[test]
fn detached_call_does_not_inherit_property_receiver() {
    let result = decompile(&[96, 3, 66, 0, 0, 0, 41, 0, 100], 0, 4, &["method"]);
    execute(
        &result,
        "let gets = 0; const receiver = { get method() { gets++; return function() {'use strict'; return this;}; }}; assert.equal($FN(receiver), undefined); assert.equal(gets, 1);",
    );
}

#[test]
fn string_pool_mutf8_surrogates_and_nul_survive_oxc_codegen() {
    let result = decompile(&[62, 0, 0, 100], 0, 3, &["a\0😀\n\"b"]);
    execute(&result, "assert.equal($FN(), 'a\\0😀\\n\"b');");
}

#[test]
fn unsupported_opcode_and_exception_regions_fail_explicitly() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(fixture(&[0, 103, 0, 100], 0, 3, &[], false)).unwrap();
    let error = abcde::decompile(&abc, &abc.methods[0], &isa)
        .err()
        .expect("getiterator must be unsupported");
    assert!(format!("{error:#}").contains("unsupported_instruction: getiterator"));
    let abc = Abc::parse(fixture(&[101], 0, 3, &[], true)).unwrap();
    let error = abcde::decompile(&abc, &abc.methods[0], &isa)
        .err()
        .expect("exception region must be unsupported");
    assert!(format!("{error:#}").contains("unsupported_exception_region"));
}

#[test]
fn truncated_abc_and_jump_into_instruction_operand_are_rejected() {
    let bytes = fixture(&[101], 0, 3, &[], false);
    for length in [0, 8, 59, bytes.len() - 1] {
        assert!(Abc::parse(bytes[..length].to_vec()).is_err());
    }
    let abc = Abc::parse(fixture(&[77, 1, 101], 0, 3, &[], false)).unwrap();
    let error = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
        .err()
        .expect("jump into operand must fail");
    assert!(format!("{error:#}").contains("invalid_control_flow"));
}

#[test]
fn generated_function_name_cannot_shadow_an_external_global_binding() {
    let code = [63, 0, 0, 0, 100]; // tryldglobalbyname string0; return
    let preliminary = Abc::parse(fixture(&code, 0, 3, &["placeholder"], false)).unwrap();
    let collision = abcde::lower::function_name(&preliminary.methods[0]);
    let abc = Abc::parse(fixture(&code, 0, 3, &[&collision], false)).unwrap();
    assert_eq!(abcde::lower::function_name(&abc.methods[0]), collision);
    let error = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
        .err()
        .expect("a generated function name must not capture the external global");
    assert!(format!("{error:#}").contains("cannot be represented without collision"));
}

#[test]
fn ldglobal_reads_the_realm_object_not_a_parameter_or_named_global() {
    let result = decompile(&[109, 100], 0, 4, &[]);
    assert!(result.source.contains("globalThis"));
    assert!(result.simplified_source().unwrap().contains("globalThis"));
    assert!(
        result
            .lowered
            .diagnostics
            .iter()
            .any(|s| s.contains("globalThis"))
    );
    execute(&result, "assert.equal($FN({}),globalThis);");
}
