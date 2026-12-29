use super::*;
use crate::ir::{CatchClause, Function, FunctionFlavor};
const ACC: &str = "__abc_acc";
const V0: &str = "__abc_v0";
const V1: &str = "__abc_v1";
fn n(s: &str) -> Expr {
    Expr::name(s)
}
fn num(v: f64) -> Expr {
    Expr::Number(v)
}
fn assign(name: &str, value: Expr) -> Stmt {
    Stmt::Assign {
        target: n(name),
        value,
    }
}
fn ret(value: Expr) -> Stmt {
    Stmt::Return(Some(value))
}
fn property(object: Expr, key: &str) -> Expr {
    Expr::property(object, Expr::String(key.into()))
}
fn call(name: &str, args: Vec<Expr>) -> Expr {
    Expr::call(n(name), args)
}
fn statements(items: Vec<Stmt>) -> Vec<Statement> {
    items
        .into_iter()
        .enumerate()
        .map(|(i, s)| Statement::at(i as u32, s))
        .collect()
}
fn body(items: Vec<Stmt>) -> Vec<Statement> {
    let mut result: Vec<_> = [ACC, V0, V1]
        .into_iter()
        .map(|n| {
            Statement::synthetic(Stmt::Let {
                name: n.into(),
                value: None,
            })
        })
        .collect();
    result.extend(statements(items));
    result
}
fn closure(items: Vec<Stmt>) -> Expr {
    Expr::Closure {
        flavor: FunctionFlavor::Sync,
        has_rest: false,
        params: vec![],
        body: statements(items),
        arrow: false,
    }
}
fn compare(body: Vec<Statement>, assertion: &str) -> String {
    let params = vec!["arg0".into(), "arg1".into(), "arg2".into()];
    let mut simplified = body.clone();
    scope(&mut simplified, &params);
    let source = |name: &str, body| {
        crate::emit::emit(&Function {
            flavor: FunctionFlavor::Sync,
            has_rest: false,
            name: name.into(),
            params: params.clone(),
            body,
        })
        .unwrap()
    };
    let original = source("original", body);
    let result = source("simplified", simplified);
    let script = format!(
        "const assert = require('node:assert/strict');\n{original}\n{result}\nfor (const subject of [original, simplified]) {{ {assertion} }}"
    );
    let output =
        std::process::Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
            .args(["-e", &script])
            .output()
            .unwrap();
    assert!(
        output.status.success(),
        "{}\n{script}",
        String::from_utf8_lossy(&output.stderr)
    );
    result
}
#[test]
fn acc_copies_expression_chains_and_offsets() {
    let original = body(vec![
        assign(ACC, Expr::String("token".into())),
        assign(V0, n(ACC)),
        assign(ACC, Expr::Object(vec![("identifier".into(), Expr::Null)])),
        assign(V1, n(ACC)),
        assign(ACC, n(V0)),
        Stmt::Assign {
            target: property(n(V1), "identifier"),
            value: n(ACC),
        },
        assign(ACC, n(V1)),
        ret(n(ACC)),
    ]);
    let result = compare(
        original.clone(),
        "assert.deepEqual(subject(), {identifier: 'token'});",
    );
    assert!(!result.contains(ACC), "{result}");
    let changed = simplify(&original);
    let offsets: Names = changed
        .iter()
        .flat_map(|s| s.offsets.iter().map(u32::to_string))
        .collect();
    assert_eq!(offsets, (0..8).map(|i| i.to_string()).collect());
    assert_eq!(original[3].offsets, vec![0]);
}
#[test]
fn getter_effects_and_detached_receiver_are_preserved() {
    let result = compare(
        body(vec![
            assign(ACC, property(n("arg0"), "method")),
            ret(Expr::call(n(ACC), vec![])),
        ]),
        r#"
let reads=0; const object={get method(){reads++;return function(){'use strict';return this;}}};
assert.equal(subject(object),undefined);assert.equal(reads,1);
const marker={};assert.throws(()=>subject({get method(){throw marker;}}),e=>e===marker);
"#,
    );
    assert!(!result.contains("return arg0[\"method\"]()"));
    compare(
        body(vec![
            assign(ACC, property(n("arg0"), "value")),
            assign(ACC, num(0.)),
            ret(n(ACC)),
        ]),
        r#"
let reads=0;assert.equal(subject({get value(){reads++;return 8;}}),0);assert.equal(reads,1);
const marker={};assert.throws(()=>subject({get value(){throw marker;}}),e=>e===marker);
"#,
    );
}
#[test]
fn preserves_argument_and_getter_order() {
    compare(
        body(vec![
            assign(ACC, call("arg0", vec![])),
            assign(ACC, property(n(ACC), "value")),
            assign(V0, n(ACC)),
            assign(ACC, call("arg1", vec![])),
            ret(Expr::binary("+", n(V0), n(ACC))),
        ]),
        r#"
const events=[];assert.equal(subject(()=>{events.push('call');return {get value(){events.push('get');return 2;}}},()=>{events.push('arg');return 3;}),5);assert.deepEqual(events,['call','get','arg']);
"#,
    );
}
#[test]
fn captured_writes_and_parameter_snapshots_are_preserved() {
    compare(
        body(vec![
            assign(ACC, num(1.)),
            assign(V0, closure(vec![assign(ACC, num(2.))])),
            Stmt::Expr(call(V0, vec![])),
            ret(n(ACC)),
        ]),
        "assert.equal(subject(),2);",
    );
    compare(
        body(vec![
            assign(ACC, n("arg0")),
            assign(V0, closure(vec![assign("arg0", num(9.))])),
            Stmt::Expr(call(V0, vec![])),
            ret(n(ACC)),
        ]),
        "assert.equal(subject(4),4);",
    );
}
#[test]
fn loop_entry_facts_do_not_escape_into_condition() {
    compare(
        body(vec![
            assign(V0, Expr::Bool(true)),
            Stmt::While {
                condition: n(V0),
                body: statements(vec![
                    Stmt::Expr(call("arg0", vec![])),
                    assign(V0, Expr::Bool(false)),
                ]),
            },
            ret(n(V0)),
        ]),
        "let calls=0;assert.equal(subject(()=>{if(++calls>3)throw Error('loop did not terminate');}),false);assert.equal(calls,1);",
    );
}
#[test]
fn exception_scope_retains_register_prestate() {
    let original = body(vec![
        assign(V0, num(1.)),
        Stmt::Try {
            body: statements(vec![assign(V0, call("arg0", vec![]))]),
            catch: Some(CatchClause {
                binding: "error".into(),
                body: statements(vec![ret(n(V0))]),
            }),
            finally: vec![],
        },
        ret(n(V0)),
    ]);
    let result = compare(
        original,
        "assert.equal(subject(()=>{throw Error('fail')}),1);assert.equal(subject(()=>5),5);",
    );
    assert!(
        result.contains("return 1;") && !result.contains(ACC),
        "{result}"
    );
}
#[test]
fn object_identity_and_anonymous_function_names() {
    compare(
        body(vec![
            assign(ACC, Expr::Object(vec![])),
            assign(V0, n(ACC)),
            assign(V1, n(ACC)),
            ret(Expr::binary("===", n(V0), n(V1))),
        ]),
        "assert.equal(subject(),true);",
    );
    compare(
        body(vec![
            assign(ACC, closure(vec![])),
            ret(property(n(ACC), "name")),
        ]),
        "assert.equal(subject(),'__abc_acc');",
    );
}
#[test]
fn updates_invalidate_snapshot_aliases() {
    compare(
        body(vec![
            assign(ACC, n("arg0")),
            assign(
                V0,
                Expr::Update {
                    op: "++".into(),
                    value: Box::new(n("arg0")),
                },
            ),
            ret(n(ACC)),
        ]),
        "assert.equal(subject(4),4);",
    );
}
fn jnez() -> Expr {
    Expr::binary(
        "||",
        Expr::binary("===", n(ACC), Expr::Bool(true)),
        Expr::binary(
            "&&",
            Expr::binary(
                "===",
                Expr::unary("typeof", n(ACC)),
                Expr::String("number".into()),
            ),
            Expr::binary("!==", n(ACC), num(0.)),
        ),
    )
}
#[test]
fn boolean_branches_simplify_only_with_a_proof() {
    let branch = Stmt::If {
        condition: jnez(),
        then_body: statements(vec![ret(num(1.))]),
        else_body: statements(vec![ret(num(2.))]),
    };
    let result = compare(
        body(vec![
            assign(ACC, Expr::binary("===", n("arg0"), num(7.))),
            branch.clone(),
        ]),
        "assert.equal(subject(7),1);assert.equal(subject('7'),2);",
    );
    assert!(!result.contains("typeof"), "{result}");
    let result = compare(
        body(vec![assign(ACC, n("arg0")), branch]),
        "for(const [v,want] of [[{},2],['x',2],[NaN,1],[true,1],[false,2],[0,2],[1,1]])assert.equal(subject(v),want);",
    );
    assert!(result.contains("typeof"), "{result}");
}
#[test]
fn effectful_boolean_comparison_is_not_dropped() {
    compare(
        body(vec![ret(Expr::binary(
            "===",
            Expr::binary("===", call("arg0", vec![]), num(1.)),
            num(0.),
        ))]),
        "let calls=0;assert.equal(subject(()=>{calls++;return 1}),false);assert.equal(calls,1);",
    );
}
#[test]
fn typeof_unbound_and_indirect_eval_remain_observable() {
    compare(
        body(vec![
            assign(ACC, n("__not_defined_abcde_test")),
            ret(Expr::unary("typeof", n(ACC))),
        ]),
        "assert.throws(()=>subject(),ReferenceError);",
    );
    compare(
        body(vec![
            assign(V0, num(7.)),
            assign(ACC, n("eval")),
            ret(Expr::call(
                n(ACC),
                vec![Expr::String("typeof __abc_v0".into())],
            )),
        ]),
        "assert.equal(subject(),'undefined');",
    );
}
#[test]
fn late_declaration_tdz_is_not_treated_as_a_pure_local_read() {
    compare(
        statements(vec![
            Stmt::Let {
                name: V0.into(),
                value: None,
            },
            assign(V0, n(V1)),
            Stmt::Let {
                name: V1.into(),
                value: None,
            },
            ret(num(1.)),
        ]),
        "assert.throws(()=>subject(),ReferenceError);",
    );
}
#[test]
fn empty_then_inverts_without_repeating_condition() {
    let result = compare(
        body(vec![
            Stmt::If {
                condition: call("arg0", vec![]),
                then_body: vec![],
                else_body: statements(vec![ret(num(3.))]),
            },
            ret(num(4.)),
        ]),
        "let calls=0;assert.equal(subject(()=>{calls++;return false}),3);assert.equal(calls,1);",
    );
    assert!(!result.contains("else"), "{result}");
}
fn metadata() -> crate::metadata::ModuleRecord {
    crate::metadata::ModuleRecord {
        offset: 0,
        commonjs: None,
        literal_count: 0,
        shared: false,
        shared_requests: vec![],
        module_requests: vec![],
        request_phases: Some(vec![]),
        phase_table_offset: None,
        imports: vec![],
        local_exports: vec![],
        indirect_exports: vec![],
        star_exports: vec![],
    }
}
#[test]
fn readable_property_syntax_preserves_proto_and_full_output() {
    let data = statements(vec![
        Stmt::Let {
            name: "object".into(),
            value: Some(Expr::Object(vec![
                ("name".into(), num(1.)),
                ("__proto__".into(), Expr::Null),
                ("not-an-id".into(), num(3.)),
            ])),
        },
        Stmt::Expr(property(n("object"), "name")),
        Stmt::Assign {
            target: property(n("object"), "name"),
            value: num(4.),
        },
    ]);
    let full = crate::emit::emit_module(&data, &[], &metadata()).unwrap();
    let readable = crate::emit::emit_simplified_module(
        &data,
        &[],
        &metadata(),
        crate::module::ModuleFormat::EcmaScript,
    )
    .unwrap();
    assert!(full.contains("[\"name\"]"));
    assert!(readable.contains("object.name"));
    assert!(readable.contains("name: 1"));
    assert!(readable.contains("[\"__proto__\"]: null"));
    assert_eq!(
        full,
        crate::emit::emit_module(&data, &[], &metadata()).unwrap()
    );
    let script = format!(
        "const assert=require('node:assert/strict');{readable}\nassert.equal(Object.getPrototypeOf(object),Object.prototype);assert.equal(Object.getOwnPropertyDescriptor(object,'__proto__').value,null);assert.equal(object.name,4);"
    );
    assert!(
        std::process::Command::new("node")
            .args(["-e", &script])
            .status()
            .unwrap()
            .success()
    );
}
#[test]
fn lazy_reads_are_neither_discarded_nor_coalesced() {
    let binding = crate::ir::Import {
        phase: crate::metadata::RequestPhase::Lazy,
        module_request_index: 0,
        source: "./dep".into(),
        imported: Some("value".into()),
        local: "lazyValue".into(),
    };
    let value = Expr::LazyImportRead { binding };
    let input = body(vec![
        assign(ACC, value.clone()),
        assign(ACC, value),
        ret(n(ACC)),
    ]);
    let result = simplify(&input);
    assert!(
        matches!(&result[0].kind, Stmt::Expr(Expr::LazyImportRead { .. })),
        "{result:?}"
    );
    assert!(
        matches!(
            &result[1].kind,
            Stmt::Return(Some(Expr::LazyImportRead { .. }))
        ),
        "{result:?}"
    );
}
#[test]
fn saved_acc_reuses_register_without_repeating_the_source() {
    let values = [
        Expr::LazyImportRead {
            binding: crate::ir::Import {
                phase: crate::metadata::RequestPhase::Lazy,
                module_request_index: 0,
                source: "./dep".into(),
                imported: Some("TokenVerifier".into()),
                local: "TokenVerifier".into(),
            },
        },
        n("TokenVerifier"),
        call("makeVerifier", vec![]),
        property(n("provider"), "verifier"),
        Expr::Object(vec![("verify".into(), num(7.))]),
    ];
    for value in values {
        let original = body(vec![
            assign(ACC, value.clone()),
            assign(V1, n(ACC)),
            assign(ACC, property(n(ACC), "verify")),
            ret(Expr::Array(vec![n(V1), n(ACC)])),
        ]);
        let result = simplify(&original);
        let actual: Vec<_> = result
            .iter()
            .filter(|s| !matches!(s.kind, Stmt::Let { .. }))
            .map(|s| s.kind.clone())
            .collect();
        assert_eq!(
            actual,
            vec![
                assign(V1, value),
                ret(Expr::Array(vec![n(V1), property(n(V1), "verify")])),
            ]
        );
        let offsets: BTreeSet<_> = result
            .iter()
            .flat_map(|s| s.offsets.iter().copied())
            .collect();
        assert_eq!(offsets, (0..4).collect());
    }
}
#[test]
fn saved_acc_preserves_getter_order_identity_and_detached_calls() {
    let result = compare(
        body(vec![
            assign(ACC, call("arg0", vec![])),
            assign(V1, n(ACC)),
            assign(ACC, property(n(ACC), "verify")),
            ret(Expr::Array(vec![
                n(V1),
                Expr::call(n(ACC), vec![call("arg1", vec![])]),
            ])),
        ]),
        r#"
const events=[];
const verifier={get verify(){events.push('get');return function(value){'use strict';events.push('call');return [this,value];}}};
assert.deepEqual(subject(()=>{events.push('load');return verifier;},()=>{events.push('arg');return 7;}),[verifier,[undefined,7]]);
assert.deepEqual(events,['load','get','arg','call']);
const marker={};
assert.throws(()=>subject(()=>({get verify(){throw marker;}}),()=>{throw Error('unexpected argument');}),e=>e===marker);
"#,
    );
    assert!(result.contains("__abc_v1 = arg0()"), "{result}");
    assert!(
        result.contains("__abc_acc = __abc_v1[\"verify\"]"),
        "{result}"
    );
}
#[test]
fn saved_acc_alias_is_invalidated_when_the_register_changes() {
    for replacement in [
        assign(V1, call("arg1", vec![])),
        Stmt::Expr(Expr::Update {
            op: "++".into(),
            value: Box::new(n(V1)),
        }),
    ] {
        compare(
            body(vec![
                assign(ACC, call("arg0", vec![])),
                assign(V1, n(ACC)),
                replacement,
                ret(Expr::Array(vec![n(ACC), n(V1)])),
            ]),
            "assert.deepEqual(subject(()=>7,()=>8),[7,8]);",
        );
    }
    compare(
        body(vec![
            assign(ACC, call("arg0", vec![])),
            assign(V1, n(ACC)),
            assign(ACC, call("arg1", vec![])),
            ret(Expr::Array(vec![n(V1), n(ACC)])),
        ]),
        "assert.deepEqual(subject(()=>7,()=>8),[7,8]);",
    );
}
#[test]
fn saved_acc_keeps_values_across_branches_and_loops() {
    compare(
        body(vec![
            assign(ACC, call("arg0", vec![])),
            assign(V1, n(ACC)),
            Stmt::If {
                condition: n("arg1"),
                then_body: statements(vec![assign(V1, num(9.))]),
                else_body: vec![],
            },
            ret(Expr::Array(vec![n(ACC), n(V1)])),
        ]),
        "assert.deepEqual(subject(()=>7,true),[7,9]);assert.deepEqual(subject(()=>7,false),[7,7]);",
    );
    compare(
        body(vec![
            assign(ACC, call("arg0", vec![])),
            assign(V1, n(ACC)),
            Stmt::While {
                condition: n("arg1"),
                body: statements(vec![assign(V1, num(9.)), assign("arg1", Expr::Bool(false))]),
            },
            ret(Expr::Array(vec![n(ACC), n(V1)])),
        ]),
        "assert.deepEqual(subject(()=>7,true),[7,9]);assert.deepEqual(subject(()=>7,false),[7,7]);",
    );
}
#[test]
fn saved_acc_preserves_captured_register_prestate_and_definition_names() {
    compare(
        body(vec![
            assign(V1, num(3.)),
            assign(V0, closure(vec![ret(n(V1))])),
            assign(ACC, call("arg0", vec![n(V0)])),
            assign(V1, n(ACC)),
            assign(ACC, call(V0, vec![])),
            ret(Expr::Array(vec![n(V1), n(ACC)])),
        ]),
        "assert.deepEqual(subject(read=>{assert.equal(read(),3);return 7;}),[7,7]);",
    );
    compare(
        body(vec![
            assign(ACC, num(3.)),
            assign(V0, closure(vec![assign(ACC, num(9.))])),
            assign(ACC, call("arg0", vec![])),
            assign(V1, n(ACC)),
            Stmt::Expr(call(V0, vec![])),
            ret(Expr::Array(vec![n(V1), n(ACC)])),
        ]),
        "assert.deepEqual(subject(()=>7),[7,9]);",
    );
    compare(
        body(vec![
            assign(ACC, closure(vec![])),
            assign(V1, n(ACC)),
            assign(ACC, property(n(ACC), "name")),
            ret(Expr::Array(vec![property(n(V1), "name"), n(ACC)])),
        ]),
        "assert.deepEqual(subject(),['__abc_acc','__abc_acc']);",
    );
}
#[test]
fn logical_simplification_preserves_reference_context() {
    compare(
        body(vec![ret(Expr::call(
            Expr::binary("&&", Expr::Bool(true), property(n("arg0"), "method")),
            vec![],
        ))]),
        "assert.equal(subject({method(){'use strict';return this;}}),undefined);",
    );
    compare(
        body(vec![ret(Expr::unary(
            "typeof",
            Expr::binary("||", Expr::Bool(false), n("__not_defined_abcde_test")),
        ))]),
        "assert.throws(()=>subject(),ReferenceError);",
    );
    compare(
        body(vec![ret(Expr::call(
            Expr::binary("||", Expr::Bool(false), n("eval")),
            vec![Expr::String("typeof arg0".into())],
        ))]),
        "assert.equal(subject(7),'undefined');",
    );
    let deleted = statements(vec![ret(Expr::unary(
        "delete",
        Expr::binary("&&", Expr::Bool(true), property(n("arg0"), "value")),
    ))]);
    assert_eq!(simplify(&deleted), deleted);
}
#[test]
fn block_shadow_and_deferred_partial_shadow_remain_conservative() {
    compare(
        body(vec![
            Stmt::If {
                condition: Expr::Bool(true),
                then_body: statements(vec![
                    assign(V0, n(V1)),
                    Stmt::Let {
                        name: V1.into(),
                        value: None,
                    },
                ]),
                else_body: vec![],
            },
            ret(num(1.)),
        ]),
        "assert.throws(()=>subject(),ReferenceError);",
    );
    compare(
        body(vec![
            assign(ACC, num(1.)),
            assign(
                V0,
                closure(vec![
                    assign(ACC, num(2.)),
                    Stmt::If {
                        condition: Expr::Bool(false),
                        then_body: statements(vec![Stmt::Let {
                            name: ACC.into(),
                            value: None,
                        }]),
                        else_body: vec![],
                    },
                ]),
            ),
            Stmt::Expr(call(V0, vec![])),
            ret(n(ACC)),
        ]),
        "assert.equal(subject(),2);",
    );
}
#[test]
fn direct_eval_scope_is_not_optimized() {
    let original = body(vec![
        assign(V0, num(7.)),
        ret(call("eval", vec![Expr::String("__abc_v0".into())])),
    ]);
    assert_eq!(simplify(&original), original);
    compare(original, "assert.equal(subject(),7);");
}
#[test]
fn deferred_direct_eval_preserves_ancestor_temporaries() {
    compare(
        body(vec![
            assign(ACC, num(7.)),
            assign(
                V0,
                closure(vec![ret(call(
                    "eval",
                    vec![Expr::String("__abc_acc".into())],
                ))]),
            ),
            ret(call(V0, vec![])),
        ]),
        "assert.equal(subject(),7);",
    );
}

#[test]
fn receiver_calls_fold_only_an_adjacent_matching_read() {
    let invoke = |receiver| Expr::call_with_receiver(n(ACC), receiver, vec![call("arg1", vec![])]);
    let original = body(vec![
        assign(ACC, property(n("arg0"), "method")),
        ret(invoke(n("arg0"))),
    ]);
    let result = compare(
        original.clone(),
        r#"
        const log = [], marker = {};
        const receiver = {get method() {
            log.push('read');
            return function(v) { log.push('call'); assert.equal(this, receiver); return v; };
        }};
        assert.equal(subject(receiver, () => { log.push('arg'); return 7; }), 7);
        assert.deepEqual(log, ['read', 'arg', 'call']);
        assert.throws(() => subject({get method(){throw marker}}, () => assert.fail()), e=>e===marker);
    "#,
    );
    assert!(result.contains("arg0[\"method\"](arg1())"), "{result}");
    let mut changed = original;
    scope(&mut changed, &["arg0".into(), "arg1".into()]);
    assert_eq!(changed.last().unwrap().offsets, vec![0, 1]);
    let detached = compare(
        body(vec![
            assign(ACC, property(n("arg0"), "method")),
            ret(invoke(n("arg2"))),
        ]),
        "const other={}; assert.equal(subject({method(){return this}},()=>1,other),other);",
    );
    assert!(detached.contains("Reflect"), "{detached}");
}

#[test]
fn receiver_calls_keep_snapshot_for_capture_updates_and_live_callee() {
    let invoke = || Expr::call_with_receiver(n(ACC), n("arg0"), vec![]);
    let captured = compare(
        body(vec![
            assign(V0, closure(vec![assign("arg0", n("arg1"))])),
            Stmt::Expr(call("arg2", vec![n(V0)])),
            assign(ACC, property(n("arg0"), "method")),
            ret(invoke()),
        ]),
        r#"
        let change; const other={};
        const obj={get method(){change(); return function(){return this}}};
        assert.equal(subject(obj, other, f=>change=f), other);
    "#,
    );
    assert!(captured.contains("Reflect"), "{captured}");
    let updated = compare(
        body(vec![
            assign(
                ACC,
                Expr::property(
                    n("arg0"),
                    Expr::Update {
                        op: "++".into(),
                        value: Box::new(n("arg0")),
                    },
                ),
            ),
            ret(invoke()),
        ]),
        r#"
        const obj={valueOf(){return 1},2:function(){'use strict';return this}};
        assert.equal(subject(obj), 2);
    "#,
    );
    assert!(updated.contains("Reflect"), "{updated}");
    let live = compare(
        body(vec![
            assign(ACC, property(n("arg0"), "method")),
            Stmt::Expr(invoke()),
            ret(n(ACC)),
        ]),
        "const f=()=>42; assert.equal(subject({method:f}), f);",
    );
    assert!(live.contains("Reflect"), "{live}");
}

#[test]
fn nonconstant_exception_snapshots_survive_inlining_and_overwrites() {
    let result = compare(
        body(vec![
            assign(V0, call("arg0", vec![])),
            Stmt::Try {
                body: statements(vec![
                    assign(V0, call("arg1", vec![])),
                    assign(V0, property(n(V0), "value")),
                    ret(n(V0)),
                ]),
                catch: Some(CatchClause {
                    binding: "e".into(),
                    body: statements(vec![ret(Expr::Array(vec![n(V0), n("e")]))]),
                }),
                finally: vec![],
            },
        ]),
        r#"
    const a={}, marker={}, b={get value(){throw marker}};
    assert.deepEqual(subject(()=>a,()=>{throw marker}),[a,marker]);
    assert.deepEqual(subject(()=>a,()=>b),[b,marker]);
    assert.equal(subject(()=>a,()=>({value:42})),42);
    "#,
    );
    assert!(result.contains("__abc_v0 = arg1()"), "{result}");
}

#[test]
fn branch_join_agrees_on_constants_and_immutable_parameter_copies() {
    for value in [num(19.), n("arg1")] {
        let result = compare(
            body(vec![
                Stmt::If {
                    condition: call("arg0", vec![]),
                    then_body: statements(vec![assign(V0, value.clone())]),
                    else_body: statements(vec![assign(V0, value)]),
                },
                ret(n(V0)),
            ]),
            r#"
        let calls=0;
        for (const flag of [true,false]) assert.equal(subject(()=>{calls++;return flag},19),19);
        assert.equal(calls,2);
        "#,
        );
        assert!(!result.contains(V0), "{result}");
    }
    compare(
        body(vec![
            Stmt::If {
                condition: n("arg0"),
                then_body: statements(vec![assign(V0, num(0.))]),
                else_body: statements(vec![assign(V0, num(-0.))]),
            },
            ret(n(V0)),
        ]),
        "assert(Object.is(subject(true),0));assert(Object.is(subject(false),-0));",
    );
}

#[test]
fn loop_and_exception_uses_keep_reassigned_parameter_snapshots() {
    compare(
        body(vec![
            assign(V0, n("arg0")),
            Stmt::While {
                condition: n("arg1"),
                body: statements(vec![
                    assign("arg0", num(8.)),
                    assign("arg1", Expr::Bool(false)),
                    Stmt::Continue,
                ]),
            },
            Stmt::Try {
                body: statements(vec![Stmt::Throw(n("arg0"))]),
                catch: Some(CatchClause {
                    binding: "err".into(),
                    body: statements(vec![ret(Expr::Array(vec![n(V0), n("err")]))]),
                }),
                finally: vec![],
            },
        ]),
        "assert.deepEqual(subject(3,true),[3,8]);assert.deepEqual(subject(3,false),[3,3]);",
    );
}

#[test]
fn nested_catch_keeps_old_value_when_second_operation_fails() {
    compare(
        body(vec![
            assign(ACC, call("arg0", vec![])),
            Stmt::Try {
                body: statements(vec![Stmt::Try {
                    body: statements(vec![assign(ACC, call("arg1", vec![])), ret(n(ACC))]),
                    catch: Some(CatchClause {
                        binding: "inner".into(),
                        body: statements(vec![
                            assign(ACC, call("arg2", vec![n("inner")])),
                            ret(n(ACC)),
                        ]),
                    }),
                    finally: vec![],
                }]),
                catch: Some(CatchClause {
                    binding: "outer".into(),
                    body: statements(vec![ret(Expr::Array(vec![n(ACC), n("outer")]))]),
                }),
                finally: vec![],
            },
        ]),
        r#"
    const e={},other={},v={};
    assert.deepEqual(subject(()=>v,()=>{throw e},err=>{assert.equal(err,e);throw other}),[v,other]);
    assert.equal(subject(()=>v,()=>{throw e},err=>err),e);
    assert.equal(subject(()=>v,()=>other,()=>assert.fail()),other);
    "#,
    );
}

#[test]
fn shared_arms_fold_into_short_circuit_without_repeating_observable_calls() {
    for nested_then in [false, true] {
        for shared_yes in [false, true] {
            let a = statements(vec![ret(call("arg2", vec![num(1.)]))]);
            let b = statements(vec![ret(num(2.))]);
            let nested = statements(vec![
                assign(ACC, call("arg1", vec![])),
                Stmt::If {
                    condition: n(ACC),
                    then_body: if shared_yes { a.clone() } else { b.clone() },
                    else_body: if shared_yes { b } else { a.clone() },
                },
            ]);
            let result = compare(
                body(vec![
                    assign(ACC, call("arg0", vec![])),
                    Stmt::If {
                        condition: n(ACC),
                        then_body: if nested_then {
                            nested.clone()
                        } else {
                            a.clone()
                        },
                        else_body: if nested_then { a } else { nested },
                    },
                ]),
                &format!(
                    r#"
for (const x of [false,true]) for(const y of [false,true]) {{
    const log=[], marker={{}};
    const test = fn => subject(()=>{{log.push(0);return x}},fn,v=>{{log.push(2);return v}});
    const observe=x==={nested_then}, first=!observe || y==={shared_yes};
    assert.equal(test(()=>{{log.push(1);return y}}),first?1:2);
    assert.deepEqual(log,[0,...(observe?[1]:[]),...(first?[2]:[])]);
    if(observe) assert.throws(()=>test(()=>{{throw marker}}),e=>e===marker);
    else assert.equal(test(()=>{{throw marker}}),1);
}}
"#
                ),
            );
            assert_eq!(result.matches("arg2(1)").count(), 1, "{result}");
            assert!(
                result.contains(if nested_then { "&&" } else { "||" }),
                "{result}"
            );
        }
    }
}

#[test]
fn branch_folding_keeps_signed_zero() {
    let result = compare(
        body(vec![Stmt::If {
            condition: n("arg0"),
            then_body: statements(vec![ret(num(-0.))]),
            else_body: statements(vec![Stmt::If {
                condition: n("arg1"),
                then_body: statements(vec![ret(num(0.))]),
                else_body: statements(vec![ret(num(1.))]),
            }]),
        }]),
        "assert.ok(Object.is(subject(true,true),-0));assert.ok(Object.is(subject(false,true),0));assert.equal(subject(false,false),1);",
    );
    assert_eq!(result.matches("if (").count(), 2, "{result}");
}

fn define(object: &str, key: Expr, value: Expr) -> Stmt {
    Stmt::Expr(Expr::DefineDataProperty {
        object: Box::new(n(object)),
        key: Box::new(key),
        value: Box::new(value),
        enumerable: true,
    })
}

#[test]
fn contiguous_data_slots_preserve_order_prototype_and_descriptor_flags() {
    let original = body(vec![
        assign(
            V0,
            Expr::Object(vec![("a".into(), Expr::Null), ("b".into(), num(1.))]),
        ),
        assign(ACC, call("arg0", vec![])),
        define(V0, Expr::String("a".into()), n(ACC)),
        define(V0, Expr::String("__proto__".into()), n("arg1")),
        define(V0, Expr::String("c".into()), call("arg2", vec![])),
        ret(n(V0)),
    ]);
    let source = compare(
        original.clone(),
        r#"
const log=[],proto={};
const obj=subject(()=>{log.push(1); return 10},proto,()=>{log.push(2); return 20});
assert.deepEqual(log,[1,2]);assert.deepEqual(Object.keys(obj),['a','b','__proto__','c']);
assert.deepEqual([obj.a,obj.b,obj.c],[10,1,20]);
assert.equal(Object.getPrototypeOf(obj),Object.prototype);
assert.deepEqual(Object.getOwnPropertyDescriptor(obj,'__proto__'),{value:proto,writable:true,enumerable:true,configurable:true});
"#,
    );
    assert!(!source.contains("defineProperty"), "{source}");
    let simple = simplify(&original);
    assert_eq!(simple.len(), 1);
    assert_eq!(
        simple[0].offsets.iter().copied().collect::<BTreeSet<_>>(),
        (0..6).collect()
    );
}

#[test]
fn throwing_initializer_keeps_partial_array_visible_to_handler() {
    let protected = |catch_result: Expr| {
        body(vec![Stmt::Try {
            body: statements(vec![
                assign(V0, Expr::Array(vec![])),
                define(V0, num(0.), n("arg0")),
                assign(ACC, call("arg1", vec![])),
                define(V0, num(1.), n(ACC)),
                ret(n(V0)),
            ]),
            catch: Some(CatchClause {
                binding: "err".into(),
                body: statements(vec![ret(catch_result)]),
            }),
            finally: vec![],
        }])
    };
    let visible = compare(
        protected(n(V0)),
        r#"
const marker={};
assert.deepEqual(subject(marker,()=>3),[marker,3]);
assert.deepEqual(subject(marker,()=>{throw 42}),[marker]);
"#,
    );
    assert!(visible.contains("defineProperty"), "{visible}");
    let private = compare(
        protected(n("err")),
        r#"
const marker={};
assert.deepEqual(subject(marker,()=>3),[marker,3]);
assert.equal(subject(marker,()=>{throw 42}),42);
"#,
    );
    assert!(!private.contains("defineProperty"), "{private}");
}

#[test]
fn aggregate_guards_keep_holes_self_references_setters_and_dynamic_keys() {
    let source = compare(
        body(vec![
            assign(V0, Expr::Array(vec![])),
            define(V0, num(1.), n(V0)),
            define(V0, n("arg0"), n("arg1")),
            ret(n(V0)),
        ]),
        r#"
let calls=0;const a=subject({[Symbol.toPrimitive](){calls++;return '0'}},'value');
assert.equal(a[0],'value');assert.equal(a[1],a);assert.equal(calls,1);
const b=subject('prop',5);assert(!(0 in b));assert.equal(b.prop,5);
"#,
    );
    assert_eq!(source.matches("defineProperty").count(), 2);
    compare(
        body(vec![
            assign(V0, Expr::Object(vec![])),
            Stmt::Assign {
                target: property(n(V0), "absent"),
                value: n("arg0"),
            },
            ret(n(V0)),
        ]),
        r#"
let calls=0;
Object.defineProperty(Object.prototype,'absent',{set(v){calls++;assert.equal(v,1)},configurable:true});
try{const obj=subject(1);assert.equal(calls,1);assert(!Object.hasOwn(obj,'absent'))}finally{delete Object.prototype.absent}
"#,
    );
    let source = compare(
        body(vec![
            assign(
                V0,
                Expr::Object(vec![
                    ("early".into(), Expr::Null),
                    ("late".into(), call("arg1", vec![])),
                ]),
            ),
            define(V0, Expr::String("early".into()), call("arg0", vec![])),
            ret(n(V0)),
        ]),
        r#"
const log=[];subject(()=>log.push('early'),()=>log.push('late'));assert.deepEqual(log,['late','early']);
"#,
    );
    assert!(source.contains("defineProperty"), "{source}");
}

#[test]
fn conditional_temp_evaluates_one_arm_and_preserves_exception_prestate() {
    let source = compare(
        body(vec![
            assign(V0, n("arg2")),
            Stmt::Try {
                body: statements(vec![
                    Stmt::If {
                        condition: call("arg0", vec![]),
                        then_body: statements(vec![assign(V0, property(n("arg1"), "a"))]),
                        else_body: statements(vec![assign(V0, property(n("arg1"), "b"))]),
                    },
                    ret(n(V0)),
                ]),
                catch: Some(CatchClause {
                    binding: "err".into(),
                    body: statements(vec![ret(Expr::Array(vec![n("err"), n(V0)]))]),
                }),
                finally: vec![],
            },
        ]),
        r#"
const marker={}, old={}, log=[];
const getters={get a(){log.push('a');return 88},get b(){log.push('b');throw marker}};
assert.equal(subject(()=>{log.push(0);return true},getters,old),88);
assert.deepEqual(subject(()=>{log.push(1);return false},getters,old),[marker,old]);
assert.deepEqual(subject(()=>{log.push(2);throw marker},getters,old),[marker,old]);
assert.deepEqual(log,[0,'a',1,'b',2]);
"#,
    );
    assert!(source.contains('?'), "{source}");
}

#[test]
fn conditional_assignment_preserves_function_names_and_detached_callees() {
    let named = compare(
        body(vec![
            Stmt::If {
                condition: n("arg0"),
                then_body: statements(vec![assign(ACC, closure(vec![ret(num(1.))]))]),
                else_body: statements(vec![assign(ACC, closure(vec![ret(num(2.))]))]),
            },
            ret(n(ACC)),
        ]),
        r#"
for(const flag of [true,false]){
    const fn=subject(flag);assert.equal(fn.name,"__abc_acc");assert.equal(fn(),flag?1:2)
}
"#,
    );
    assert!(named.contains("if ("), "{named}");
    let detached = compare(
        body(vec![
            Stmt::If {
                condition: n("arg0"),
                then_body: statements(vec![assign(ACC, property(n("arg1"), "a"))]),
                else_body: statements(vec![assign(ACC, property(n("arg1"), "b"))]),
            },
            ret(call(ACC, vec![])),
        ]),
        r#"
const obj={a(){'use strict';assert.equal(this,undefined);return 1},b(){'use strict';assert.equal(this,undefined);return 2}};
assert.equal(subject(true,obj),1);assert.equal(subject(false,obj),2);
"#,
    );
    assert!(detached.contains('?'), "{detached}");
}

#[test]
fn closing_iterator_can_observe_last_write_even_on_literal_return_or_break() {
    for exit in [ret(n(V0)), ret(num(1.)), Stmt::Break] {
        compare(
            body(vec![
                Stmt::Try {
                    body: statements(vec![Stmt::ForOf {
                        binding: "item".into(),
                        iterable: n("arg0"),
                        body: statements(vec![assign(V0, Expr::Array(vec![n("item")])), exit]),
                    }]),
                    catch: Some(CatchClause {
                        binding: "err".into(),
                        body: statements(vec![ret(Expr::Array(vec![n("err"), n(V0)]))]),
                    }),
                    finally: vec![],
                },
                ret(Expr::Undefined),
            ]),
            r#"
const marker={}, item={};
let acquisitions=0,closed=0;
const seq={ [Symbol.iterator]() {
    acquisitions++;
    return { next(){return {value:item,done:false}}, return(){closed++; throw marker} };
} };
assert.deepEqual(subject(seq),[marker,[item]]);
assert.equal(acquisitions,1);assert.equal(closed,1);
"#,
        );
    }
}

#[test]
fn argument_folding_preserves_receiver_getter_argument_order_and_exceptions() {
    let source = compare(
        body(vec![
            assign(V0, property(n("arg0"), "work")),
            assign(V1, call("arg1", vec![])),
            assign(ACC, property(n("arg2"), "value")),
            ret(Expr::call_with_receiver(
                n(V0),
                n("arg0"),
                vec![num(0.), n(V1), n(ACC)],
            )),
        ]),
        r#"
for(const fail of ['ok','get','arg1','arg2','call']){
    const log=[], marker={};
    const step=k=>{ log.push(k); if(k===fail)throw marker; };
    const obj={get work(){
        step('get');return function(z,a,b){assert.equal(this,obj);step('call');return z+a+b}
    }};
    const run=()=>subject(obj,()=>{step('arg1');return 10},{get value(){step('arg2');return 5}});
    const order=['get','arg1','arg2','call'];
    if(fail==='ok'){assert.equal(run(),15);assert.deepEqual(log,order)}
    else {assert.throws(run,e=>e===marker);assert.deepEqual(log,order.slice(0,order.indexOf(fail)+1))}
}
"#,
    );
    assert!(
        source.contains("return arg0[\"work\"](0, arg1(), arg2[\"value\"])"),
        "{source}"
    );
    assert!(!source.contains("Reflect"), "{source}");
}

#[test]
fn argument_folding_keeps_earlier_effects_and_short_circuit_rhs_separate() {
    for value in [
        Expr::call(property(n("arg0"), "work"), vec![n(V1)]),
        Expr::call(n("arg2"), vec![property(n("arg0"), "first"), n(V1)]),
        Expr::Array(vec![property(n("arg0"), "first"), n(V1)]),
    ] {
        compare(
            body(vec![assign(V1, call("arg1", vec![])), ret(value)]),
            r#"
const log=[];
const obj={get work(){log.push(2);return ()=>{}},get first(){log.push(2);return 1}};
subject(obj,()=>log.push(1),()=>{});
assert.deepEqual(log,[1,2]);
"#,
        );
    }
    for op in ["&&", "||", "??"] {
        compare(
            body(vec![
                assign(V1, call("arg1", vec![])),
                ret(Expr::binary(op, n("arg0"), n(V1))),
            ]),
            r#"
let hits=0;
for(const first of [false,true,1,null]) subject(first,()=>hits++);
assert.equal(hits,4);
"#,
        );
    }
    compare(
        body(vec![
            assign(
                V0,
                Expr::Update {
                    op: "++".into(),
                    value: Box::new(n("arg0")),
                },
            ),
            ret(call("arg1", vec![n("arg0"), n(V0)])),
        ]),
        "assert.deepEqual(subject(5,(a,b)=>[a,b]),[6,6]);",
    );
}

#[test]
fn native_this_method_and_private_argument_share_one_ordered_expression() {
    let source = compare(
        body(vec![
            assign(ACC, property(Expr::This, "method")),
            ret(Expr::call_with_receiver(
                n(ACC),
                Expr::This,
                vec![n("arg0")],
            )),
        ]),
        r#"
let gets=0;const obj={get method(){gets++;return function(v){assert.equal(this,obj);return v+1}}};
assert.equal(subject.call(obj,5),6);assert.equal(gets,1);
assert.throws(()=>subject.call(undefined,0),TypeError);
"#,
    );
    assert!(source.contains("return this[\"method\"](arg0)"), "{source}");
}

#[test]
fn argument_snapshots_survive_handler_reads_and_mutable_callee_captures() {
    compare(
        body(vec![Stmt::Try {
            body: statements(vec![
                assign(V1, call("arg1", vec![])),
                ret(call("arg0", vec![n(V1)])),
            ]),
            catch: Some(CatchClause {
                binding: "e".into(),
                body: statements(vec![ret(n(V1))]),
            }),
            finally: vec![],
        }]),
        r#"
const marker={};
assert.equal(subject(()=>{throw 42},()=>marker),marker);
assert.equal(subject(()=>assert.fail(),()=>{throw 10}),undefined);
"#,
    );
    compare(
        body(vec![
            Stmt::Expr(call("arg2", vec![closure(vec![assign("arg0", n("arg1"))])])),
            assign(V0, call("arg1", vec![])),
            ret(call("arg0", vec![n(V0)])),
        ]),
        r#"
let change;
function replacement(v){if(v===undefined){change();return 8} return v}
assert.equal(subject(()=>assert.fail(),replacement,fn=>change=fn),8);
"#,
    );
}

#[test]
fn shared_tail_marker_needs_exactly_one_adjacent_producer_and_consumer() {
    const FLAG: &str = "__abc_join_2";
    let make = || {
        statements(vec![
            Stmt::Let {
                name: FLAG.into(),
                value: Some(Expr::Bool(false)),
            },
            Stmt::If {
                condition: call("arg0", vec![]),
                then_body: vec![Statement::at(7, assign(FLAG, Expr::Bool(true)))],
                else_body: vec![],
            },
            Stmt::If {
                condition: n(FLAG),
                then_body: statements(vec![ret(num(1.))]),
                else_body: statements(vec![ret(num(0.))]),
            },
        ])
    };
    let mut code = make();
    branches::remove_join_markers(&mut code);
    assert_eq!(code.len(), 1);
    assert_eq!(code[0].offsets, vec![0, 1, 7, 2]);
    let text = compare(
        make(),
        "let n=0;assert.equal(subject(()=>++n),1);assert.equal(subject(()=>0),0);assert.equal(n,1);",
    );
    assert!(!text.contains(FLAG));
    for extra in [
        Stmt::Expr(call("arg1", vec![])),
        assign(FLAG, Expr::Bool(false)),
    ] {
        let mut code = make();
        code.insert(2, Statement::synthetic(extra));
        let original = code.clone();
        branches::remove_join_markers(&mut code);
        assert_eq!(code, original);
    }
    let mut captured = make();
    captured.insert(
        1,
        Statement::synthetic(Stmt::Expr(closure(vec![ret(n(FLAG))]))),
    );
    let original = captured.clone();
    branches::remove_join_markers(&mut captured);
    assert_eq!(captured, original);
}

#[test]
fn identity_rethrow_only_flattens_a_scope_free_block_and_retains_pcs() {
    let identity = |body: Vec<Statement>| Stmt::Try {
        body,
        catch: Some(CatchClause {
            binding: "caught".into(),
            body: vec![Statement::at(58, Stmt::Throw(n("caught")))],
        }),
        finally: vec![],
    };
    let input = body(vec![
        identity(vec![Statement::at(13, Stmt::Expr(call("arg0", vec![])))]),
        ret(n("arg1")),
    ]);
    let source = compare(
        input.clone(),
        r#"
const value={};
assert.equal(subject(()=>{},value),value);
for(const x of [value,null,undefined,Symbol()])assert.throws(()=>subject(()=>{throw x}),e=>x===e);
"#,
    );
    assert!(!source.contains("catch"), "{source}");
    let simple = simplify(&input);
    assert_eq!(simple[0].offsets, [0, 13, 58]);
    assert!(matches!(input[3].kind, Stmt::Try { .. }));
    for body in [
        statements(vec![Stmt::Let {
            name: "x".into(),
            value: Some(num(1.)),
        }]),
        statements(vec![Stmt::Expr(Expr::String("use strict".into()))]),
        statements(vec![Stmt::Expr(call("eval", vec![n("arg0")]))]),
    ] {
        let output = simplify(&statements(vec![identity(body)]));
        assert!(matches!(output[0].kind, Stmt::Try { .. }));
    }
    let mut observed = identity(statements(vec![Stmt::Throw(n("arg0"))]));
    if let Stmt::Try { catch: Some(c), .. } = &mut observed {
        c.body.insert(
            0,
            Statement::at(39, Stmt::Expr(call("arg1", vec![n("caught")]))),
        );
    }
    let output = compare(
        body(vec![observed]),
        r#"
const marker={},log=[];
assert.throws(()=>subject(marker,x=>log.push(x)),e=>e===marker);
assert.deepEqual(log,[marker]);
"#,
    );
    assert!(output.contains("catch"));
}
