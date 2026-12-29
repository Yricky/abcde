use abcde::{
    emit,
    ir::*,
    metadata::{LocalExport, ModuleRecord, RequestPhase},
    module::ModuleFormat,
};
fn stmt(kind: Stmt) -> Statement {
    Statement::synthetic(kind)
}
fn let_value(name: &str, value: Expr) -> Statement {
    stmt(Stmt::Let {
        name: name.into(),
        value: Some(value),
    })
}
fn closure(params: &[&str], body: Vec<Statement>) -> Expr {
    Expr::Closure {
        flavor: FunctionFlavor::Sync,
        has_rest: false,
        params: params.iter().map(|p| (*p).into()).collect(),
        body,
        arrow: false,
    }
}
fn metadata(exports: &[(u32, &str)], lazy: bool) -> ModuleRecord {
    ModuleRecord {
        offset: 0,
        commonjs: None,
        literal_count: 0,
        shared: false,
        shared_requests: vec![],
        module_requests: vec!["./dep".into()],
        request_phases: Some(vec![if lazy {
            RequestPhase::Lazy
        } else {
            RequestPhase::Eager
        }]),
        phase_table_offset: None,
        imports: vec![],
        local_exports: exports
            .iter()
            .map(|(slot, name)| LocalExport {
                slot: *slot,
                local_name: format!("original{slot}"),
                export_name: (*name).into(),
            })
            .collect(),
        indirect_exports: vec![],
        star_exports: vec![],
    }
}
fn import(local: &str, imported: &str, lazy: bool) -> Import {
    Import {
        phase: if lazy {
            RequestPhase::Lazy
        } else {
            RequestPhase::Eager
        },
        module_request_index: 0,
        source: "./dep".into(),
        imported: Some(imported.into()),
        local: local.into(),
    }
}
fn render(body: &[Statement], imports: &[Import], metadata: &ModuleRecord) -> String {
    emit::emit_simplified_module(
        body,
        imports,
        metadata,
        if metadata.has_lazy_requests() {
            ModuleFormat::ArkTs
        } else {
            ModuleFormat::EcmaScript
        },
    )
    .unwrap()
}
#[test]
fn lazy_imports_and_export_binding_use_readable_names_through_nested_bodies() {
    let imports = [
        import("__abc_import_0", "CameraRule", true),
        import("__abc_import_1", "TokenVerifier", true),
    ];
    let body = vec![
        let_value("__abc_module_0", Expr::Name("__abc_import_0".into())),
        let_value(
            "getToken",
            closure(
                &[],
                vec![stmt(Stmt::Return(Some(Expr::LazyImportRead {
                    binding: imports[1].clone(),
                })))],
            ),
        ),
    ];
    let metadata = metadata(&[(0, "CameraWrapper")], true);
    let full =
        emit::emit_module_with_format(&body, &imports, &metadata, ModuleFormat::ArkTs).unwrap();
    let readable = render(&body, &imports, &metadata);
    assert!(
        readable.contains("import lazy { CameraRule }"),
        "{readable}"
    );
    assert!(
        readable.contains("import lazy { TokenVerifier }"),
        "{readable}"
    );
    assert!(readable.contains("return TokenVerifier;"), "{readable}");
    assert!(
        readable.contains("let CameraWrapper = CameraRule;"),
        "{readable}"
    );
    assert!(readable.contains("export { CameraWrapper };"), "{readable}");
    assert!(full.contains("CameraRule as __abc_import_0"));
    assert!(full.contains("__abc_module_0 as CameraWrapper"));
    assert_eq!(
        full,
        emit::emit_module_with_format(&body, &imports, &metadata, ModuleFormat::ArkTs).unwrap()
    );
}
#[test]
fn readable_bindings_preserve_import_and_export_liveness_and_aliases() {
    let imports = [
        import("__abc_import_0", "value", false),
        import("__abc_import_1", "update", false),
    ];
    let body = vec![
        let_value("__abc_module_0", Expr::Number(1.)),
        let_value(
            "__abc_module_1",
            closure(
                &[],
                vec![
                    stmt(Stmt::Expr(Expr::call(Expr::name("__abc_import_1"), vec![]))),
                    stmt(Stmt::Assign {
                        target: Expr::name("__abc_module_0"),
                        value: Expr::name("__abc_import_0"),
                    }),
                    stmt(Stmt::Return(Some(Expr::name("__abc_module_0")))),
                ],
            ),
        ),
    ];
    let metadata = metadata(&[(0, "CameraWrapper"), (0, "Alias"), (1, "change")], false);
    let full = emit::emit_module(&body, &imports, &metadata).unwrap();
    let readable = render(&body, &imports, &metadata);
    assert!(readable.contains("CameraWrapper as Alias"), "{readable}");
    let script = format!(
        r#"const assert=require('node:assert/strict'),vm=require('node:vm');
(async()=>{{for(const source of [{full},{readable}]){{
 const context=vm.createContext({{}}),dep=new vm.SourceTextModule('export let value=1;export function update(){{value++}}',{{context}}),m=new vm.SourceTextModule(source,{{context}});
 await m.link(()=>dep);await m.evaluate();assert.equal(m.namespace.CameraWrapper,1);assert.equal(m.namespace.change(),2);assert.equal(m.namespace.Alias,2);assert.equal(m.namespace.change(),3);assert.equal(m.namespace.CameraWrapper,3);
}}}})().catch(e=>{{console.error(e);process.exitCode=1;}});"#,
        full = serde_json::to_string(&full).unwrap(),
        readable = serde_json::to_string(&readable).unwrap()
    );
    let output = std::process::Command::new("node")
        .args(["--experimental-vm-modules", "-e", &script])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{readable}",
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
fn collisions_free_names_and_strict_keywords_keep_safe_aliases() {
    for candidate in [
        "arg0",
        "existing",
        "Object",
        "arguments",
        "eval",
        "default",
        "await",
        "not-an-id",
        "__abc_class",
    ] {
        let imports = [import("__abc_import_0", candidate, false)];
        let body = vec![
            let_value("existing", Expr::Number(1.)),
            let_value(
                "child",
                closure(
                    &["arg0"],
                    vec![stmt(Stmt::Return(Some(Expr::name("__abc_import_0"))))],
                ),
            ),
        ];
        let readable = render(&body, &imports, &metadata(&[], false));
        assert!(
            readable.contains("__abc_import_0"),
            "candidate {candidate}: {readable}"
        );
    }
    let imports = [
        import("__abc_import_0", "Token", false),
        import("__abc_import_1", "Token", false),
    ];
    let readable = render(&[], &imports, &metadata(&[], false));
    assert!(readable.contains("import { Token }"), "{readable}");
    assert!(readable.contains("Token as __abc_import_1"), "{readable}");
    let body = vec![stmt(Stmt::Expr(Expr::name("GlobalThing")))];
    let readable = render(
        &body,
        &[import("__abc_import_0", "GlobalThing", false)],
        &metadata(&[], false),
    );
    assert!(
        readable.contains("GlobalThing as __abc_import_0"),
        "{readable}"
    );
}
#[test]
fn shadowed_source_names_eval_and_inferred_function_names_are_preserved() {
    let imports = [import("__abc_import_0", "Token", false)];
    let body = vec![let_value(
        "child",
        closure(
            &["__abc_import_0"],
            vec![stmt(Stmt::Return(Some(Expr::name("__abc_import_0"))))],
        ),
    )];
    assert!(render(&body, &imports, &metadata(&[], false)).contains("Token as __abc_import_0"));
    let body = vec![
        let_value("__abc_module_0", Expr::Number(1.)),
        let_value(
            "child",
            closure(
                &[],
                vec![stmt(Stmt::Return(Some(Expr::call(
                    Expr::name("eval"),
                    vec![Expr::String("__abc_module_0".into())],
                ))))],
            ),
        ),
    ];
    assert!(
        render(&body, &imports, &metadata(&[(0, "CameraWrapper")], false))
            .contains("__abc_module_0 as CameraWrapper")
    );
    let body = vec![let_value("__abc_module_0", closure(&[], vec![]))];
    assert!(
        render(&body, &[], &metadata(&[(0, "CameraWrapper")], false))
            .contains("let __abc_module_0 = function")
    );
}

#[test]
fn default_namespace_and_multiple_export_aliases_keep_their_meaning() {
    let mut namespace = import("__abc_import_2", "unused", false);
    namespace.imported = None;
    let imports = [
        import("__abc_import_0", "default", false),
        import("__abc_import_1", "CameraWrapper", false),
        namespace,
    ];
    let body = vec![
        let_value("__abc_module_0", Expr::name("__abc_import_0")),
        let_value("__abc_module_1", Expr::Number(1.)),
        stmt(Stmt::Expr(Expr::String("__abc_module_1".into()))),
    ];
    let readable = render(
        &body,
        &imports,
        &metadata(
            &[(0, "CameraWrapper"), (1, "default"), (1, "PublicValue")],
            false,
        ),
    );
    assert!(
        readable.contains("import __abc_import_0 from"),
        "{readable}"
    );
    assert!(
        readable.contains("import * as __abc_import_2"),
        "{readable}"
    );
    assert!(readable.contains("import { CameraWrapper }"), "{readable}");
    assert!(
        readable.contains("__abc_module_0 as CameraWrapper"),
        "{readable}"
    );
    assert!(readable.contains("let PublicValue = 1;"), "{readable}");
    assert!(readable.contains("PublicValue as default"), "{readable}");
    assert!(readable.contains("export { PublicValue };"), "{readable}");
    assert!(readable.contains("\"__abc_module_1\";"), "{readable}");
}

#[test]
fn unicode_names_are_allowed_and_class_method_shadowing_is_respected() {
    let body = vec![let_value("__abc_module_0", Expr::Number(1.))];
    assert!(
        render(&body, &[], &metadata(&[(0, "相机包装")], false)).contains("export { 相机包装 };")
    );
    let imports = [import("__abc_import_0", "CameraRule", false)];
    let body = vec![let_value(
        "C",
        Expr::Class {
            sendable_name: None,
            sendable_fields: vec![],
            heritage: None,
            constructor: ClassFunction {
                literal_length: None,
                flavor: FunctionFlavor::Sync,
                has_rest: false,
                params: vec![],
                body: vec![],
            },
            methods: vec![ClassMethod {
                key: "read".into(),
                is_static: true,
                function: ClassFunction {
                    literal_length: None,
                    flavor: FunctionFlavor::Sync,
                    has_rest: false,
                    params: vec!["CameraRule".into()],
                    body: vec![stmt(Stmt::Return(Some(Expr::name("__abc_import_0"))))],
                },
            }],
        },
    )];
    assert!(
        render(&body, &imports, &metadata(&[], false)).contains("CameraRule as __abc_import_0")
    );
}

#[test]
fn intrinsic_realm_object_and_named_class_scope_block_import_shadowing() {
    let imports = [
        import("__abc_import_0", "globalThis", false),
        import("__abc_import_1", "Shared", false),
    ];
    let body = vec![
        let_value("realm", Expr::GlobalObject),
        let_value(
            "item",
            Expr::Class {
                sendable_name: Some("Shared".into()),
                sendable_fields: vec![],
                heritage: None,
                constructor: ClassFunction {
                    literal_length: None,
                    flavor: FunctionFlavor::Sync,
                    has_rest: false,
                    params: vec![],
                    body: vec![],
                },
                methods: vec![],
            },
        ),
    ];
    let source =
        emit::emit_simplified_module(&body, &imports, &metadata(&[], false), ModuleFormat::ArkTs)
            .unwrap();
    assert!(
        source.contains("globalThis as __abc_import_0")
            && source.contains("Shared as __abc_import_1"),
        "{source}"
    );
    assert!(source.contains("let realm = globalThis;"), "{source}");
}

#[test]
fn avoid_duplicate_bare_imports_without_reordering_requests_or_erasing_side_effects() {
    let mut m = metadata(&[], false);
    m.module_requests = vec!["./a".into(), "./only-effects".into(), "./b".into()];
    m.request_phases = Some(vec![RequestPhase::Eager; 3]);
    let mut a = import("__abc_import_0", "First", false);
    a.source = "./a".into();
    let mut b = import("__abc_import_1", "Last", false);
    b.source = "./b".into();
    b.module_request_index = 2;
    // The instruction stream need not use the bindings in request order.
    let imports = [b, a];
    let simple = render(&[], &imports, &m);
    let lines = simple.lines().collect::<Vec<_>>();
    assert_eq!(
        lines,
        [
            "import { First } from \"./a\";",
            "import \"./only-effects\";",
            "import { Last } from \"./b\";"
        ]
    );
    let full = emit::emit_module(&[], &imports, &m).unwrap();
    assert!(
        full.starts_with("import \"./a\";\nimport \"./only-effects\";\nimport \"./b\";"),
        "{full}"
    );
    // An eager request and a lazy request for the same URL stay separate.
    m.module_requests[2] = "./a".into();
    m.request_phases.as_mut().unwrap()[2] = RequestPhase::Lazy;
    let mut mixed = imports;
    mixed[0].phase = RequestPhase::Lazy;
    mixed[0].source = "./a".into();
    let s = render(&[], &mixed, &m);
    assert_eq!(
        s.lines().collect::<Vec<_>>(),
        [
            "import { First } from \"./a\";",
            "import \"./only-effects\";",
            "import lazy { Last } from \"./a\";"
        ]
    );
}

#[test]
fn method_import_names_respect_the_wrapper_and_nested_parameters() {
    let f = Function {
        flavor: FunctionFlavor::Sync,
        name: "wrapper".into(),
        params: vec!["arg0".into()],
        has_rest: false,
        body: vec![stmt(Stmt::Return(Some(closure(
            &["nested"],
            vec![stmt(Stmt::Return(Some(Expr::name("__abc_import_0"))))],
        ))))],
    };
    for name in [
        "arg0",
        "wrapper",
        "nested",
        "eval",
        "arguments",
        "Object",
        "wrong-name",
    ] {
        let source =
            emit::emit_simplified_function(&f, &[import("__abc_import_0", name, false)]).unwrap();
        assert!(source.contains(" as __abc_import_0"), "{source}");
    }
    let source =
        emit::emit_simplified_function(&f, &[import("__abc_import_0", "Codec", false)]).unwrap();
    assert!(
        source.contains("import { Codec }") && source.contains("return Codec;"),
        "{source}"
    );
}
