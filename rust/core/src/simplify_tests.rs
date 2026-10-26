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
    assert_eq!(simplify(&original), original);
    compare(
        original,
        "assert.equal(subject(()=>{throw Error('fail')}),1);assert.equal(subject(()=>5),5);",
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
        literal_count: 0,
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
                assign(ACC, property(n(V1), "verify")),
                ret(Expr::Array(vec![n(V1), n(ACC)])),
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
