mod common;
use abcde::{abc::Abc, isa::Isa};
use common::{decompile, execute, fixture};

fn named_definition(opcode: u8, key: &str) -> abcde::Decompiled {
    decompile(&[96, 4, opcode, 0, 0, 0, 3, 100], 0, 5, &[key])
}

#[test]
fn named_definitions_create_own_data_properties_and_preserve_accumulator() {
    for opcode in [219, 220] {
        let result = named_definition(opcode, "field");
        execute(
            &result,
            r#"
            let calls = 0;
            const prototype = { set field(v) { calls++; } };
            const target = Object.create(prototype);
            const value = {};
            assert.equal($FN(target, value), value);
            assert.equal(calls, 0);
            assert.deepEqual(Object.getOwnPropertyDescriptor(target, 'field'), {
                value, writable: true, enumerable: true, configurable: true
            });
            Object.defineProperty(target, 'field', { get() { throw Error('getter'); }, configurable: true });
            assert.equal($FN(target, 9), 9);
            assert.equal(target.field, 9);
        "#,
        );
    }
}

#[test]
fn proto_is_an_own_key_and_functions_keep_their_existing_names() {
    let result = named_definition(220, "__proto__");
    execute(
        &result,
        r#"
        const target = {};
        const prototype = Object.getPrototypeOf(target);
        const value = function original() {};
        assert.equal($FN(target, value), value);
        assert.equal(Object.getPrototypeOf(target), prototype);
        assert.equal(Object.getOwnPropertyDescriptor(target, '__proto__').value, value);
        assert.equal(value.name, 'original');
    "#,
    );
}

#[test]
fn definitions_throw_for_primitives_frozen_and_incompatible_descriptors() {
    let result = named_definition(220, "field");
    execute(
        &result,
        r#"
        for (const target of [undefined, null, true, 1, 1n, 'abc', Symbol('x'), Object.freeze({})]) {
            assert.throws(() => $FN(target, 7), TypeError);
        }
        const sealed = Object.preventExtensions({});
        assert.throws(() => $FN(sealed, 7), TypeError);
        const target = {};
        Object.defineProperty(target, 'field', { value: 7 });
        assert.throws(() => $FN(target, 7), TypeError);
        assert.equal(target.field, 7);
    "#,
    );
}

#[test]
fn definitions_use_proxy_define_property_trap_and_throw_on_false() {
    let result = named_definition(220, "field");
    execute(
        &result,
        r#"
        const calls = [];
        const target = new Proxy({}, {
            set() { throw Error('assignment trap'); },
            defineProperty(object, key, desc) {
                calls.push([key, desc]);
                return Reflect.defineProperty(object, key, desc);
            }
        });
        assert.equal($FN(target, 23), 23);
        assert.deepEqual(calls, [['field', { value: 23, writable: true, enumerable: true, configurable: true }]]);
        assert.throws(() => $FN(new Proxy({}, { defineProperty() { return false; } }), 23), TypeError);
        const sentinel = {};
        assert.throws(() => $FN(new Proxy({}, { defineProperty() { throw sentinel; } }), 23), e => e === sentinel);
    "#,
    );
}

#[test]
fn field_definitions_remain_enumerable_on_classes_and_prototypes() {
    let result = named_definition(220, "field");
    execute(
        &result,
        r#"
        class Example {}
        for (const target of [Example, Example.prototype, function ordinary() {}]) {
            $FN(target, 31);
            assert.equal(Object.getOwnPropertyDescriptor(target, 'field').enumerable, true);
        }
    "#,
    );
    let prototype = named_definition(220, "prototype");
    execute(
        &prototype,
        "assert.throws(() => $FN(class Example {}, {}), TypeError);",
    );
}

#[test]
fn computed_field_converts_key_once_and_preserves_symbols_and_receiver_order() {
    // v1 is key and v2 is receiver; this is opposite to STOWNBYVALUE.
    let result = decompile(&[96, 5, 251, 1, 0, 4, 3, 100], 0, 6, &[]);
    execute(
        &result,
        r#"
        const target = {};
        const key = Symbol('field');
        let count = 0;
        const computed = { [Symbol.toPrimitive](hint) { count++; assert.equal(hint, 'string'); return key; } };
        assert.equal($FN(target, computed, 41), 41);
        assert.equal(count, 1);
        assert.deepEqual(Object.getOwnPropertyDescriptor(target, key), {value: 41, writable: true, enumerable: true, configurable: true});
        count = 0;
        assert.throws(() => $FN(null, computed, 9), TypeError);
        assert.equal(count, 0);
    "#,
    );
}

#[test]
fn indexed_field_supports_full_unsigned_index() {
    let result = decompile(&[96, 4, 251, 2, 0, 255, 255, 255, 255, 3, 100], 0, 5, &[]);
    execute(
        &result,
        r#"
        const target = [];
        assert.equal($FN(target, 19), 19);
        assert.equal(target['4294967295'], 19);
        assert.equal(target.length, 0);
    "#,
    );
}

#[test]
fn own_named_stores_bypass_inherited_setters_and_proto_mutation() {
    for store in [vec![122, 0, 0, 0, 0], vec![204, 0, 0, 0, 0, 0]] {
        let mut code = vec![4, 97, 0, 96, 4]; // fresh object -> v0, arg0 -> ACC
        code.extend(store);
        code.extend([96, 0, 100]);
        let result = decompile(&code, 1, 4, &["__proto__"]);
        execute(
            &result,
            r#"
            const value = {};
            const object = $FN(value);
            assert.equal(Object.getPrototypeOf(object), Object.prototype);
            assert.deepEqual(Object.getOwnPropertyDescriptor(object, '__proto__'), {
                value, writable: true, enumerable: true, configurable: true
            });
        "#,
        );
    }
    let result = decompile(
        &[4, 97, 0, 96, 4, 122, 0, 0, 0, 0, 96, 0, 100],
        1,
        4,
        &["field"],
    );
    execute(
        &result,
        r#"
        let calls = 0;
        Object.defineProperty(Object.prototype, 'field', {set() {calls++;}, configurable: true});
        const object = $FN(17);
        delete Object.prototype.field;
        assert.equal(calls, 0);
        assert.equal(object.field, 17);
    "#,
    );
}

#[test]
fn own_index_stores_cover_widths_arrays_and_accumulator() {
    for store in [
        vec![121, 0, 0, 2, 0],
        vec![203, 0, 0, 0, 2, 0],
        vec![253, 10, 0, 2, 0, 0, 0],
    ] {
        for allocation in [vec![4], vec![5, 0]] {
            let mut code = allocation;
            code.extend([97, 0, 96, 4]);
            code.extend(&store);
            code.push(100);
            let result = decompile(&code, 1, 4, &[]);
            execute(
                &result,
                "const value = {}; assert.equal($FN(value), value);",
            );
            code.pop();
            code.extend([96, 0, 100]);
            let result = decompile(&code, 1, 4, &[]);
            execute(
                &result,
                r#"
                const object = $FN(51);
                assert.deepEqual(Object.getOwnPropertyDescriptor(object, '2'), {
                    value: 51, writable: true, enumerable: true, configurable: true
                });
                if (Array.isArray(object)) assert.equal(object.length, 3);
            "#,
            );
        }
    }
}

#[test]
fn own_computed_stores_accept_symbols_and_keep_value_function_name() {
    for store in [vec![120, 0, 0, 4], vec![200, 0, 0, 0, 4]] {
        let mut code = vec![4, 97, 0, 96, 5];
        code.extend(store);
        code.extend([96, 0, 100]);
        let result = decompile(&code, 1, 5, &[]);
        execute(
            &result,
            r#"
            const key = Symbol('k');
            const value = function keepName() {};
            let count = 0;
            const object = $FN({[Symbol.toPrimitive]() {count++; return key;}}, value);
            assert.equal(count, 1);
            assert.equal(object[key], value);
            assert.equal(value.name, 'keepName');
        "#,
        );
    }
}

fn reject(code: &[u8], locals: u32, args: u32, expected: &str) {
    let abc = Abc::parse(fixture(code, locals, args, &["field"], false)).unwrap();
    let error = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains(expected), "{error:#}");
}

#[test]
fn own_stores_reject_unknown_escaped_or_non_default_targets() {
    for store in [
        vec![122, 0, 0, 0, 3],
        vec![120, 0, 3, 4],
        vec![121, 0, 3, 0, 0],
    ] {
        let mut code = vec![96, 4];
        code.extend(store);
        code.push(100);
        reject(&code, 0, 5, "unproven_own_property_receiver");
    }
    // Array named stores can target its non-configurable length property.
    reject(
        &[5, 0, 97, 0, 96, 4, 122, 0, 0, 0, 0, 100],
        1,
        4,
        "unproven_own_property_receiver",
    );
    // A loop backedge can carry another instance of the allocation.
    reject(
        &[4, 97, 0, 96, 4, 81, 254, 96, 4, 122, 0, 0, 0, 0, 100],
        1,
        4,
        "unproven_own_property_receiver",
    );
}

#[test]
fn function_name_set_variants_remain_explicitly_unsupported() {
    reject(
        &[4, 97, 0, 96, 4, 142, 0, 0, 0, 0, 100],
        1,
        4,
        "unsupported_instruction",
    );
    reject(
        &[4, 97, 0, 96, 5, 153, 0, 0, 4, 100],
        1,
        5,
        "unsupported_instruction",
    );
}

#[test]
fn own_provenance_tracks_register_aliases_and_overwrites() {
    // v0 holds the allocation, mov copies it to v1, then v0 is overwritten.
    let result = decompile(
        &[4, 97, 0, 68, 1, 96, 5, 97, 0, 122, 0, 0, 0, 1, 96, 1, 100],
        2,
        4,
        &["field"],
    );
    execute(&result, "assert.equal($FN(71).field, 71);");
    reject(
        &[4, 97, 0, 96, 4, 97, 0, 122, 0, 0, 0, 0, 100],
        1,
        4,
        "unproven_own_property_receiver",
    );
}

#[test]
fn descriptor_has_no_inherited_accessor_fields() {
    let result = named_definition(220, "field");
    execute(
        &result,
        r#"
        const target = {};
        let calls = 0;
        Object.defineProperty(Object.prototype, 'get', {
            get() { calls++; throw Error('inherited descriptor getter'); }, configurable: true
        });
        try {
            $FN(target, 81);
        } finally {
            delete Object.prototype.get;
        }
        assert.equal(calls, 0);
        assert.equal(target.field, 81);
    "#,
    );
}

#[test]
fn a_lexical_load_cannot_restore_an_escaped_array() {
    // Publish the allocation to slot 0, then reload it. A register alias
    // cannot use a private-array proof after the lexical store.
    reject(
        &[9, 1, 5, 0, 97, 0, 61, 0, 60, 0, 121, 0, 0, 0, 0, 100],
        1,
        3,
        "unproven_own_property_receiver",
    );
}

#[test]
fn unrelated_calls_and_forward_jumps_preserve_private_objects() {
    let call = decompile(
        &[4, 97, 0, 96, 4, 41, 0, 122, 0, 0, 0, 0, 100],
        1,
        4,
        &["field"],
    );
    execute(
        &call,
        "let n=0;assert.equal($FN(()=>++n),1);assert.equal(n,1)",
    );
    let jump = decompile(
        &[4, 97, 0, 77, 2, 96, 4, 122, 0, 0, 0, 0, 100],
        1,
        4,
        &["field"],
    );
    execute(&jump, "assert.equal($FN(25),25)");
}

#[test]
fn implicit_range_arguments_and_call_receivers_escape_even_through_aliases() {
    for instruction in [
        vec![45, 0, 1],     // receiver
        vec![42, 0, 1],     // explicit argument
        vec![115, 0, 2, 0], // range ending at v1
        vec![49, 0, 1, 0],  // receiver plus one argument
        vec![8, 0, 2, 0],   // constructor plus one argument
        vec![253, 4, 2, 0, 0],
        vec![253, 5, 1, 0, 0],
        vec![253, 1, 2, 0, 0],
        vec![10, 0, 1], // add2 can coerce either argument
    ] {
        // Allocate in v2 and copy to v1. Passing v1 invalidates v2 as well.
        let mut code = vec![5, 0, 97, 2, 68, 33, 96, 6];
        code.extend(&instruction);
        code.extend([121, 0, 2, 0, 0, 100]);
        reject(&code, 3, 4, "unproven_own_property_receiver");
    }
}

#[test]
fn joins_require_all_paths_to_agree_including_every_alias() {
    // Only one path exposes v0 to a call.
    reject(
        &[5, 0, 97, 0, 96, 5, 79, 5, 42, 0, 0, 121, 0, 0, 0, 0, 100],
        2,
        4,
        "unproven_own_property_receiver",
    );
    // v1 may or may not alias v0 at the call. It cannot be treated as unrelated.
    reject(
        &[
            5, 0, 97, 0, 96, 5, 79, 4, 68, 1, 42, 0, 1, 121, 0, 0, 0, 0, 100,
        ],
        2,
        4,
        "unproven_own_property_receiver",
    );
    // One path replaces the receiver with an unknown parameter.
    reject(
        &[5, 0, 97, 0, 96, 5, 79, 4, 97, 0, 121, 0, 0, 0, 0, 100],
        2,
        4,
        "unproven_own_property_receiver",
    );
}
