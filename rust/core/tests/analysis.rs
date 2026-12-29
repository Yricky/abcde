use abcde::{
    abc::Abc,
    analysis::{Access, BindingId, BindingKind, CallKind, Index},
    ir::{
        CatchClause, Expr, Function, FunctionFlavor, Statement, Stmt,
        visit::{self, Visitor, VisitorMut},
    },
    isa::Isa,
    module::{self, ModuleFormat},
};

fn stmt(s: Stmt) -> Statement {
    Statement::at(0, s)
}
fn read(name: &str) -> Statement {
    stmt(Stmt::Expr(Expr::name(name)))
}
fn local(name: &str) -> Statement {
    stmt(Stmt::Let {
        name: name.into(),
        value: None,
    })
}
fn function(body: Vec<Statement>) -> Function {
    Function {
        name: "example".into(),
        flavor: FunctionFlavor::Sync,
        has_rest: false,
        params: vec!["x".into()],
        body,
    }
}

#[test]
fn shadowing_captures_and_accesses_have_separate_identities() {
    let f = function(vec![
        read("x"),
        stmt(Stmt::If {
            condition: Expr::name("external"),
            then_body: vec![
                read("x"),
                local("x"),
                stmt(Stmt::Expr(Expr::Closure {
                    flavor: FunctionFlavor::Sync,
                    has_rest: false,
                    arrow: true,
                    params: vec![],
                    body: vec![stmt(Stmt::Assign {
                        target: Expr::name("x"),
                        value: Expr::Number(1.),
                    })],
                })),
            ],
            else_body: vec![read("x")],
        }),
        stmt(Stmt::Try {
            body: vec![read("x")],
            catch: Some(CatchClause {
                binding: "x".into(),
                body: vec![read("x")],
            }),
            finally: vec![stmt(Stmt::Expr(Expr::Update {
                op: "++".into(),
                value: Box::new(Expr::name("x")),
            }))],
        }),
    ]);
    let i = Index::function(&f, &[]).unwrap();
    assert_eq!(i.bindings.len(), 3);
    assert_eq!(i.bindings[0].kind, BindingKind::Parameter);
    assert!(!i.bindings[0].captured);
    assert!(i.bindings[1].captured);
    assert_eq!(i.bindings[2].kind, BindingKind::Catch);
    let accesses = |id| {
        i.references_to(BindingId(id))
            .map(|r| r.access)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        accesses(0),
        [Access::Read, Access::Read, Access::Read, Access::ReadWrite]
    );
    assert_eq!(accesses(1), [Access::Read, Access::Write]);
    assert_eq!(accesses(2), [Access::Read]);
    assert_eq!(i.references[1].binding, None);
    assert_eq!(i.bindings[1].declaration.unwrap().0, 3);
    assert_eq!(i.functions.len(), 2);
    assert_eq!(i.functions[1].parent.unwrap().0, 0);
    assert_eq!(
        serde_json::to_value(&i).unwrap(),
        serde_json::to_value(Index::function(&f, &[]).unwrap()).unwrap()
    );
}

#[test]
fn switch_cases_share_one_scope_and_discriminant_uses_outer_scope() {
    let f = function(vec![stmt(Stmt::Switch {
        value: Expr::name("x"),
        cases: vec![(0., vec![read("x")]), (1., vec![local("x")])],
    })]);
    let i = Index::function(&f, &[]).unwrap();
    assert_eq!(i.references[0].binding, Some(BindingId(0)));
    assert_eq!(i.references[1].binding, Some(BindingId(1)));
    assert!(Index::function(&function(vec![local("x")]), &[]).is_err());
}

#[test]
fn receiver_call_tracks_arguments_nested_method_and_instruction_origin() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/abc24/o0.abc").as_slice(),
        include_bytes!("fixtures/abc24/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let module = module::recover_module(&abc, "&abc24&1", &isa).unwrap();
        let index = Index::module(&module).unwrap();
        assert!(index.statements.iter().all(|s| s.owner_method.is_some()));
        let call = index
            .calls
            .iter()
            .find(|c| c.kind == CallKind::ExplicitReceiver)
            .unwrap();
        let expr = &index.expressions[call.expression.0];
        assert!(matches!(expr.node, Expr::CallWithReceiver { .. }));
        let invocation = call.invocation.unwrap();
        assert_eq!(invocation.opcode, "callthis1");
        assert_eq!(call.arguments.len(), 1);
        for id in [call.callee, call.receiver.unwrap(), call.arguments[0]] {
            assert_eq!(index.expressions[id.0].parent, Some(call.expression));
        }
        let stmt = &index.statements[expr.statement.0];
        let method = abc.method(stmt.owner_method.unwrap()).unwrap();
        assert_ne!(method.offset, module.entry_method);
        assert_eq!(invocation.method, method.offset);
        assert!(stmt.offsets.contains(&invocation.pc));
        let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
        assert!(
            code.iter()
                .any(|ins| ins.name == invocation.opcode && ins.offset == invocation.pc)
        );
        assert!(
            module
                .emit(ModuleFormat::EcmaScript)
                .unwrap()
                .contains("Reflect[\"apply\"]")
        );
        assert!(
            module
                .simplified_source(ModuleFormat::EcmaScript)
                .unwrap()
                .contains(".method(")
        );
    }
}

#[test]
fn visitors_walk_receiver_and_deferred_expressions_once() {
    struct Rename;
    impl<'a> VisitorMut<'a> for Rename {
        fn visit_expr(&mut self, e: &'a mut Expr) {
            if let Expr::Name(s) = e {
                s.push('!');
            }
            visit::walk_expr_mut(self, e);
        }
    }
    #[derive(Default)]
    struct Names(Vec<String>);
    impl<'a> Visitor<'a> for Names {
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Name(n) = e {
                self.0.push(n.clone());
            }
            visit::walk_expr(self, e);
        }
    }
    let mut e = Expr::call_with_receiver(
        Expr::name("callee"),
        Expr::name("self"),
        vec![
            Expr::name("a"),
            Expr::Method {
                literal_length: None,
                flavor: FunctionFlavor::Sync,
                has_rest: false,
                params: vec![],
                body: vec![read("b")],
            },
        ],
    );
    Rename.visit_expr(&mut e);
    let mut names = Names::default();
    names.visit_expr(&e);
    assert_eq!(names.0, ["callee!", "self!", "a!", "b!"]);
}

fn set(name: &str, value: Expr) -> Statement {
    stmt(Stmt::Assign {
        target: Expr::name(name),
        value,
    })
}

fn definitions_at(
    i: &Index<'_>,
    flow: &abcde::analysis::dataflow::DataFlow,
    statement: usize,
    name: &str,
) -> Vec<Option<usize>> {
    let reference = i
        .references
        .iter()
        .find(|r| {
            r.name == name
                && r.access != Access::Write
                && i.expressions[r.expression.0].statement.0 == statement
        })
        .unwrap();
    let mut result: Vec<_> = flow.reaching[reference.expression.0]
        .iter()
        .map(|d| {
            let definition = &flow.definitions[d.0];
            assert!(definition.uses.contains(&reference.expression));
            definition.statement.map(|s| s.0)
        })
        .collect();
    result.sort_unstable();
    result
}

#[test]
fn reaching_definitions_join_branches_and_split_exception_prestates() {
    let f = function(vec![
        local("v"),
        stmt(Stmt::If {
            condition: Expr::name("x"),
            then_body: vec![set("v", Expr::Bool(true))],
            else_body: vec![set("v", Expr::Bool(false))],
        }),
        read("v"),
        stmt(Stmt::Try {
            body: vec![set("v", Expr::call(Expr::name("unknown"), vec![]))],
            catch: Some(CatchClause {
                binding: "e".into(),
                body: vec![stmt(Stmt::Return(Some(Expr::name("v"))))],
            }),
            finally: vec![],
        }),
        stmt(Stmt::Return(Some(Expr::name("v")))),
        read("v"),
    ]);
    let i = Index::function(&f, &[]).unwrap();
    let flow = i.dataflow().unwrap();
    let b = BindingId(1);
    assert_eq!(definitions_at(&i, &flow, 4, "v"), [Some(2), Some(3)]);
    assert_eq!(definitions_at(&i, &flow, 7, "v"), [Some(2), Some(3)]);
    assert_eq!(definitions_at(&i, &flow, 8, "v"), [Some(6)]);
    assert!(!flow.control.reachable[9]);
    assert!(definitions_at(&i, &flow, 9, "v").is_empty());
    assert!(flow.liveness[6].normal_out.contains(&b));
    assert!(flow.liveness[6].exceptional_out.contains(&b));
    assert!(flow.liveness[6].live_in.contains(&b));
    assert_eq!(
        flow.control.edges[6].exceptional,
        [abcde::analysis::StatementId(7)]
    );
}

#[test]
fn loop_backedges_switch_fallthrough_break_and_continue_reach_a_fixpoint() {
    let f = function(vec![
        local("v"),
        set("v", Expr::Number(1.)),
        stmt(Stmt::While {
            condition: Expr::name("x"),
            body: vec![
                read("v"),
                stmt(Stmt::Switch {
                    value: Expr::name("x"),
                    cases: vec![
                        (1., vec![set("v", Expr::Number(2.))]),
                        (2., vec![read("v"), stmt(Stmt::Continue)]),
                        (3., vec![stmt(Stmt::Break)]),
                    ],
                }),
                set("v", Expr::Number(3.)),
                stmt(Stmt::Break),
            ],
        }),
        read("v"),
    ]);
    let i = Index::function(&f, &[]).unwrap();
    let flow = i.dataflow().unwrap();
    assert_eq!(definitions_at(&i, &flow, 3, "v"), [Some(1), Some(5)]);
    assert_eq!(definitions_at(&i, &flow, 6, "v"), [Some(1), Some(5)]);
    assert_eq!(
        definitions_at(&i, &flow, 11, "v"),
        [Some(1), Some(5), Some(9)]
    );
    assert_eq!(flow.control.edges[7].normal[0].0, 2);
    assert_eq!(flow.control.edges[8].normal[0].0, 9);
    assert_eq!(flow.control.edges[10].normal[0].0, 11);
}

#[test]
fn dataflow_keeps_function_boundaries_and_reports_untracked_bindings() {
    use abcde::analysis::dataflow::{DefinitionKind, Tracking};
    let f = function(vec![
        read("v"),
        local("v"),
        read("v"),
        stmt(Stmt::Expr(Expr::Closure {
            flavor: FunctionFlavor::Sync,
            has_rest: false,
            params: vec!["v".into()],
            arrow: true,
            body: vec![read("x"), read("v")],
        })),
        read("v"),
    ]);
    let i = Index::function(&f, &[]).unwrap();
    let flow = i.dataflow().unwrap();
    assert_eq!(flow.tracking[0], Tracking::Captured);
    assert_eq!(flow.control.entries[1].unwrap().0, 4);
    assert_eq!(flow.control.edges[3].normal[0].0, 6);
    assert!(flow.control.edges[5].normal.is_empty());
    assert_eq!(
        flow.definitions[flow.reaching[0][0].0].kind,
        DefinitionKind::Uninitialized
    );
    assert_eq!(definitions_at(&i, &flow, 2, "v"), [Some(1)]);
    assert_eq!(definitions_at(&i, &flow, 5, "v"), [None]);
    assert_eq!(definitions_at(&i, &flow, 6, "v"), [Some(1)]);
    let f = function(vec![
        stmt(Stmt::Expr(Expr::call(Expr::name("eval"), vec![]))),
        read("x"),
    ]);
    assert_eq!(
        Index::function(&f, &[])
            .unwrap()
            .dataflow()
            .unwrap()
            .tracking,
        [Tracking::DynamicScope]
    );
    let f = function(vec![stmt(Stmt::Try {
        body: vec![],
        catch: None,
        finally: vec![read("x")],
    })]);
    assert!(Index::function(&f, &[]).unwrap().dataflow().is_err());
}

#[test]
fn call_origin_paths_keep_member_order_receiver_identity_and_import_phase() {
    use abcde::analysis::values::Root;
    use abcde::metadata::RequestPhase;
    let abc = Abc::parse(include_bytes!("fixtures/sendable/fieldless-o2.abc").to_vec()).unwrap();
    let m = module::recover_module(&abc, "&shared&1", &Isa::load().unwrap()).unwrap();
    let index = Index::module(&m).unwrap();
    let values = index.values().unwrap();
    let origins = values.call_origins().unwrap();
    assert_eq!(origins.len(), index.calls.len());
    for (key, imported, phase) in [
        ("no", "Test", RequestPhase::Lazy),
        ("value", "Other", RequestPhase::Eager),
    ] {
        let call = origins
            .iter()
            .find(|c| {
                c.callee
                    .origins
                    .iter()
                    .any(|v| v.path.last().is_some_and(|p| p.name == Some(key)))
            })
            .unwrap();
        assert!(!call.callee.truncated && !call.callee.cycle);
        let [src] = call.callee.origins.as_slice() else {
            panic!("expected a unique value source")
        };
        assert_eq!(src.root, Root::Import);
        assert!(!src.definitions.is_empty());
        assert_eq!(src.path.len(), 1);
        let binding = &index.bindings[src.binding.unwrap().0];
        let import = &m.lowered.imports[binding.import_index.unwrap()];
        assert_eq!(import.imported.as_deref(), Some(imported));
        assert_eq!(import.phase, phase);
        let receiver = &call.receiver.as_ref().unwrap().origins[0];
        assert_eq!(receiver.binding, src.binding);
        assert!(receiver.path.is_empty());
        assert_eq!(
            index.expressions[receiver.expression.0].statement,
            index.expressions[src.expression.0].statement
        );
        assert!(
            values
                .trace(src.path[0].key)
                .unwrap()
                .origins
                .iter()
                .all(|o| o.root == Root::Literal)
        );
    }
}

#[test]
fn origin_queries_keep_alternatives_dynamic_keys_cycles_and_unknowns_separate() {
    use abcde::analysis::{ExprId, values::Root};
    let f = function(vec![
        local("receiver"),
        local("fn"),
        stmt(Stmt::If {
            condition: Expr::name("cond"),
            then_body: vec![set("receiver", Expr::GlobalObject)],
            else_body: vec![set("receiver", Expr::name("x"))],
        }),
        set(
            "fn",
            Expr::property(
                Expr::property(Expr::name("receiver"), Expr::String("api".into())),
                Expr::name("key"),
            ),
        ),
        stmt(Stmt::Return(Some(Expr::call_with_receiver(
            Expr::name("fn"),
            Expr::This,
            vec![Expr::name("x")],
        )))),
    ]);
    let i = Index::function(&f, &[]).unwrap();
    let values = i.values().unwrap();
    assert!(values.trace(ExprId(usize::MAX)).is_err());
    let calls = values.call_origins().unwrap();
    let origins = &calls[0].callee.origins;
    assert_eq!(origins.len(), 2);
    assert_eq!(origins[0].root, Root::GlobalObject);
    assert_eq!(origins[1].root, Root::Parameter);
    for o in origins {
        assert_eq!(
            o.path.iter().map(|p| p.name).collect::<Vec<_>>(),
            [Some("api"), None]
        );
    }
    assert_eq!(
        calls[0].receiver.as_ref().unwrap().origins[0].root,
        Root::This
    );
    assert_eq!(
        values.trace(i.calls[0].arguments[0]).unwrap().origins[0].root,
        Root::Parameter
    );

    let f = function(vec![
        local("cur"),
        set("cur", Expr::name("x")),
        stmt(Stmt::While {
            condition: Expr::name("again"),
            body: vec![set(
                "cur",
                Expr::property(Expr::name("cur"), Expr::String("next".into())),
            )],
        }),
        stmt(Stmt::Expr(Expr::call(Expr::name("cur"), vec![]))),
    ]);
    let i = Index::function(&f, &[]).unwrap();
    let values = i.values().unwrap();
    let c = &values.call_origins().unwrap()[0];
    assert!(c.callee.cycle && !c.callee.truncated);
    assert!(c.callee.origins.iter().all(|v| v.root == Root::Parameter));
}

#[test]
fn wide_loop_dispatch_collects_different_length_backedges_before_fanout() {
    // The same switch is revisited by every case. Each group of definitions
    // reaches the loop header at different times. Broadcasting those partial
    // groups exhausted the work budget before linking the single read.
    let mut cases = vec![];
    for n in 0..2048 {
        let mut body = vec![set("x", Expr::Number(f64::from(n)))];
        body.extend((0..n % 48).map(|_| stmt(Stmt::Expr(Expr::Bool(true)))));
        body.push(stmt(Stmt::Continue));
        cases.push((f64::from(n), body));
    }
    for n in 2048..5048 {
        cases.push((f64::from(n), vec![stmt(Stmt::Continue)]));
    }
    let f = function(vec![
        stmt(Stmt::While {
            condition: Expr::name("again"),
            body: vec![stmt(Stmt::Switch {
                value: Expr::name("key"),
                cases,
            })],
        }),
        read("x"),
    ]);
    let index = Index::function(&f, &[]).unwrap();
    let flow = index.dataflow().unwrap();
    let use_id = index
        .references
        .iter()
        .find(|r| r.name == "x" && r.access == Access::Read)
        .unwrap()
        .expression;
    assert_eq!(flow.reaching[use_id.0].len(), 2049);
    for (id, def) in flow.definitions.iter().enumerate() {
        assert_eq!(flow.reaching[use_id.0][id].0, id);
        assert_eq!(def.uses, [use_id]);
    }
}

#[test]
fn wide_join_keeps_sorted_uses_and_traces_report_truncation() {
    let f = function(vec![
        local("v"),
        set("v", Expr::Number(-1.)),
        stmt(Stmt::Switch {
            value: Expr::name("x"),
            cases: (0..155)
                .map(|n| {
                    (
                        f64::from(n),
                        vec![set("v", Expr::Number(f64::from(n))), stmt(Stmt::Break)],
                    )
                })
                .collect(),
        }),
        stmt(Stmt::Try {
            body: vec![set("v", Expr::call(Expr::name("maybe"), vec![]))],
            catch: Some(CatchClause {
                binding: "err".into(),
                body: vec![read("v")],
            }),
            finally: vec![],
        }),
        read("v"),
    ]);
    let i = Index::function(&f, &[]).unwrap();
    let values = i.values().unwrap();
    let flow = values.dataflow();
    let reads = i
        .references
        .iter()
        .filter(|r| r.name == "v" && r.access == Access::Read)
        .collect::<Vec<_>>();
    assert_eq!(reads.len(), 2);
    for (read, count) in reads.iter().zip([156, 157]) {
        let defs = &flow.reaching[read.expression.0];
        assert_eq!(defs.len(), count);
        assert!(defs.windows(2).all(|d| d[0] < d[1]));
        for d in defs {
            assert!(flow.definitions[d.0].uses.contains(&read.expression));
        }
        let trace = values.trace(read.expression).unwrap();
        assert!(trace.truncated && !trace.cycle);
        assert_eq!(trace.origins.len(), 32);
    }
    assert!(
        flow.definitions
            .iter()
            .all(|d| d.uses.windows(2).all(|u| u[0] < u[1]))
    );
}

#[test]
fn for_of_acquires_once_and_iterator_errors_observe_committed_body_writes() {
    let f = function(vec![
        local("v"),
        set("v", Expr::name("x")),
        stmt(Stmt::Try {
            body: vec![stmt(Stmt::ForOf {
                binding: "item".into(),
                iterable: Expr::name("v"),
                body: vec![read("item"), set("v", Expr::Number(9.))],
            })],
            catch: Some(CatchClause {
                binding: "e".into(),
                body: vec![read("v")],
            }),
            finally: vec![],
        }),
        read("v"),
    ]);
    let i = Index::function(&f, &[]).unwrap();
    let flow = i.dataflow().unwrap();
    assert_eq!(definitions_at(&i, &flow, 3, "v"), [Some(1)]);
    assert_eq!(definitions_at(&i, &flow, 6, "v"), [Some(1), Some(5)]);
    assert_eq!(definitions_at(&i, &flow, 7, "v"), [Some(1), Some(5)]);
    assert!(flow.control.edges[5].normal.iter().all(|t| t.0 != 3));
    assert!(flow.control.edges[5].normal.iter().any(|t| t.0 == 4));
}

#[test]
fn named_class_inner_scope_never_resolves_to_an_import_of_the_same_name() {
    use abcde::{
        analysis::values::Root,
        ir::{ClassFunction, Import},
        metadata::RequestPhase,
    };
    let f = function(vec![stmt(Stmt::Return(Some(Expr::Class {
        sendable_name: Some("Packet".into()),
        sendable_fields: vec![],
        heritage: None,
        constructor: ClassFunction {
            literal_length: None,
            flavor: FunctionFlavor::Sync,
            has_rest: false,
            params: vec![],
            body: vec![read("Packet")],
        },
        methods: vec![],
    })))]);
    let imports = [Import {
        phase: RequestPhase::Eager,
        module_request_index: 0,
        source: "./other".into(),
        imported: Some("Packet".into()),
        local: "Packet".into(),
    }];
    let i = Index::function(&f, &imports).unwrap();
    assert_eq!(i.bindings[0].kind, BindingKind::Import);
    assert_eq!(i.bindings[2].kind, BindingKind::ClassName);
    let trace = i
        .values()
        .unwrap()
        .trace(i.references[0].expression)
        .unwrap();
    assert_eq!(trace.origins[0].root, Root::Class);
    assert_eq!(trace.origins[0].binding, Some(BindingId(2)));
}

#[test]
fn data_descriptors_index_the_actual_write_and_value_without_fabricated_calls() {
    use abcde::analysis::values::Root;
    let f = function(vec![stmt(Stmt::Expr(Expr::DefineDataProperty {
        object: Box::new(Expr::name("x")),
        key: Box::new(Expr::String("value".into())),
        value: Box::new(Expr::call(Expr::name("make"), vec![])),
        enumerable: false,
    }))]);
    let index = Index::function(&f, &[]).unwrap();
    assert_eq!(index.calls.len(), 1);
    assert_eq!(index.properties.len(), 1);
    let access = &index.properties[0];
    assert_eq!(access.access, Access::Write);
    assert_eq!(access.defined_value, Some(index.calls[0].expression));
    let values = index.values().unwrap();
    let result = values.trace(access.expression).unwrap();
    assert_eq!(result.origins[0].root, Root::Parameter);
    assert!(result.origins[0].path.is_empty());
    assert_eq!(
        values.trace(access.defined_value.unwrap()).unwrap().origins[0].root,
        Root::CallResult
    );
    assert!(index.references.iter().all(|r| r.access == Access::Read));
}

#[test]
fn empty_handler_at_end_of_for_of_resumes_step_without_rereading_the_iterable() {
    use abcde::analysis::StatementId;
    let f = function(vec![
        local("v"),
        set("v", Expr::name("x")),
        stmt(Stmt::ForOf {
            binding: "item".into(),
            iterable: Expr::name("v"),
            body: vec![
                set("v", Expr::Number(9.)),
                stmt(Stmt::Try {
                    body: vec![stmt(Stmt::Throw(Expr::name("item")))],
                    catch: Some(CatchClause {
                        binding: "e".into(),
                        body: vec![],
                    }),
                    finally: vec![],
                }),
            ],
        }),
        read("v"),
    ]);
    let index = Index::function(&f, &[]).unwrap();
    let flow = index.dataflow().unwrap();
    assert_eq!(definitions_at(&index, &flow, 2, "v"), [Some(1)]);
    assert_eq!(
        flow.control.edges[5].exceptional,
        [StatementId(3), StatementId(6)]
    );
    assert_eq!(definitions_at(&index, &flow, 6, "v"), [Some(1), Some(3)]);
}

#[test]
fn iterator_close_targets_the_handler_outside_the_loop_on_break_and_return() {
    use abcde::analysis::StatementId;
    for exit in [
        Stmt::Break,
        Stmt::Return(None),
        Stmt::Return(Some(Expr::Number(12.))),
    ] {
        let f = function(vec![
            local("v"),
            stmt(Stmt::Try {
                body: vec![stmt(Stmt::ForOf {
                    binding: "item".into(),
                    iterable: Expr::name("x"),
                    body: vec![
                        set("v", Expr::name("item")),
                        stmt(Stmt::Try {
                            body: vec![stmt(exit)],
                            catch: Some(CatchClause {
                                binding: "inner".into(),
                                body: vec![read("inner")],
                            }),
                            finally: vec![],
                        }),
                    ],
                })],
                catch: Some(CatchClause {
                    binding: "outer".into(),
                    body: vec![read("v")],
                }),
                finally: vec![],
            }),
        ]);
        let index = Index::function(&f, &[]).unwrap();
        let flow = index.dataflow().unwrap();
        assert_eq!(flow.control.edges[5].exceptional, [StatementId(7)]);
        assert!(!flow.control.reachable[6]);
        assert!(definitions_at(&index, &flow, 7, "v").contains(&Some(3)));
    }
}

#[test]
fn accessor_helpers_have_no_invocation_even_when_they_have_owner_offsets() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(include_bytes!("fixtures/property-recovery/O2.abc").to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#accessors"))
        .unwrap();
    let lowered = abcde::recover_method(&abc, method, &isa).unwrap();
    let index = Index::method(&lowered).unwrap();
    assert!(!index.calls.is_empty());
    assert!(index.calls.iter().all(|site| site.invocation.is_none()));
}

#[test]
fn array_pattern_writes_commit_in_order_and_are_not_copies_of_the_iterable() {
    use abcde::analysis::dataflow::DefinitionKind;
    let result = || {
        stmt(Stmt::Return(Some(Expr::Array(vec![
            Expr::name("a"),
            Expr::name("b"),
        ]))))
    };
    let f = function(vec![
        local("a"),
        local("b"),
        set("a", Expr::Number(1.0)),
        set("b", Expr::Number(2.0)),
        stmt(Stmt::Try {
            body: vec![stmt(Stmt::Destructure {
                targets: vec![Expr::name("a"), Expr::name("b")],
                iterable: Expr::name("x"),
            })],
            catch: Some(CatchClause {
                binding: "error".into(),
                body: vec![result()],
            }),
            finally: vec![],
        }),
        result(),
    ]);
    let index = Index::function(&f, &[]).unwrap();
    let flow = index.dataflow().unwrap();
    for (name, previous) in [("a", 2), ("b", 3)] {
        assert_eq!(
            definitions_at(&index, &flow, 6, name),
            [Some(previous), Some(5)]
        );
        assert_eq!(definitions_at(&index, &flow, 7, name), [Some(5)]);
    }
    let definitions: Vec<_> = flow
        .definitions
        .iter()
        .filter(|d| d.kind == DefinitionKind::Destructure)
        .collect();
    assert_eq!(definitions.len(), 2);
    assert!(definitions.iter().all(|d| d.value.is_none()));
    let source = abcde::emit::emit(&f).unwrap();
    assert!(source.contains("[a, b] = x"), "{source}");
}
