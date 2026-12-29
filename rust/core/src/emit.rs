//! Direct owned IR -> Oxc AST -> JavaScript. Parsing is only used to validate output.
use anyhow::{Context, Result, bail, ensure};
use oxc::{
    allocator::{Allocator, Vec as ArenaVec},
    ast::{AstBuilder, NONE, ast::*},
    codegen::Codegen,
    parser::Parser,
    semantic::SemanticBuilder,
    span::{SPAN, SourceType},
    syntax::{
        identifier::is_identifier_name,
        keyword::is_reserved_keyword,
        number::{BigintBase, NumberBase},
        operator::{
            AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator, UpdateOperator,
        },
    },
};

use crate::ir::{self, Expr, Stmt};

/// Build AST nodes directly. Empty spans deliberately do not pretend bytecode offsets
/// are JavaScript source positions; source origins remain on the owned IR statements.
pub fn emit(function: &ir::Function) -> Result<String> {
    emit_with_imports(function, &[])
}

pub fn emit_with_imports(function: &ir::Function, imports: &[ir::Import]) -> Result<String> {
    emit_function_style(function, imports, false, crate::MethodFormat::EcmaScript)
}

pub fn emit_simplified_function(function: &ir::Function, imports: &[ir::Import]) -> Result<String> {
    emit_function_style(
        &crate::simplify::function(function),
        imports,
        true,
        crate::MethodFormat::EcmaScript,
    )
}

pub(crate) fn emit_function_style(
    function: &ir::Function,
    imports: &[ir::Import],
    readable: bool,
    format: crate::MethodFormat,
) -> Result<String> {
    let allocator = Allocator::default();
    let emitter = Emitter {
        ast: AstBuilder::new(&allocator),
        arkts: format == crate::MethodFormat::ArkTs,
        readable,
        names: if readable {
            crate::readable_names::method_names(function, imports)
        } else {
            Default::default()
        },
    };
    let mut program = emitter.program(function)?;
    let mut body = emitter.ast.vec_with_capacity(imports.len() + 1);
    let mut lazy = std::collections::BTreeSet::new();
    let mut ordered = imports.iter().collect::<Vec<_>>();
    if emitter.arkts {
        // Only requests used by the method are present. Retain the original
        // relative order and keep eager and lazy references distinct.
        ordered.sort_by_key(|import| import.module_request_index);
    }
    for import in ordered {
        if import.phase == crate::metadata::RequestPhase::Lazy {
            lazy.insert(body.len());
        }
        body.push(emitter.import(import)?);
    }
    body.extend(program.body);
    program.body = body;
    print_program(emitter.ast, program, &lazy)
        .context("generated method projection failed Oxc validation")
}

/// Module requests are emitted first in their original evaluation order, including
/// requests used only for side effects. Export specifiers preserve live bindings.
pub fn emit_module(
    body: &[ir::Statement],
    imports: &[ir::Import],
    metadata: &crate::metadata::ModuleRecord,
) -> Result<String> {
    emit_module_with_format(
        body,
        imports,
        metadata,
        crate::module::ModuleFormat::EcmaScript,
    )
}

pub fn emit_module_with_format(
    body: &[ir::Statement],
    imports: &[ir::Import],
    metadata: &crate::metadata::ModuleRecord,
    format: crate::module::ModuleFormat,
) -> Result<String> {
    emit_module_style(body, imports, metadata, format, false)
}

/// Readable view only: the original IR and complete-source emitter are unchanged.
pub fn emit_simplified_module(
    body: &[ir::Statement],
    imports: &[ir::Import],
    metadata: &crate::metadata::ModuleRecord,
    format: crate::module::ModuleFormat,
) -> Result<String> {
    let body = if metadata.commonjs.is_some() {
        crate::simplify::with_params(body, &crate::commonjs::PARAMETERS.map(String::from))
    } else {
        crate::simplify::simplify(body)
    };
    emit_module_style(&body, imports, metadata, format, true)
}

fn emit_module_style(
    body: &[ir::Statement],
    imports: &[ir::Import],
    metadata: &crate::metadata::ModuleRecord,
    format: crate::module::ModuleFormat,
    readable: bool,
) -> Result<String> {
    let cjs = format == crate::module::ModuleFormat::CommonJs;
    ensure!(
        cjs == metadata.commonjs.is_some(),
        "unsupported_module_kind: CommonJS requires its own format and verified loader"
    );
    let allocator = Allocator::default();
    let emitter = Emitter {
        ast: AstBuilder::new(&allocator),
        arkts: format == crate::module::ModuleFormat::ArkTs,
        readable,
        names: if readable {
            crate::readable_names::module_names(body, imports, metadata)
        } else {
            Default::default()
        },
    };
    ensure!(
        emitter.arkts || (!metadata.shared && metadata.shared_requests.is_empty()),
        "unsupported_shared_module: ArkTS output required"
    );
    let a = emitter.ast;
    if cjs {
        ensure!(
            imports.is_empty()
                && metadata.module_requests.is_empty()
                && metadata.imports.is_empty()
                && metadata.local_exports.is_empty()
                && metadata.indirect_exports.is_empty()
                && metadata.star_exports.is_empty()
                && metadata.request_phases.is_none()
                && metadata.phase_table_offset.is_none(),
            "unsupported_commonjs_wrapper: unexpected static module bindings"
        );
        let program = a.program(
            SPAN,
            SourceType::cjs(),
            "",
            a.vec(),
            None,
            a.vec1(a.use_strict_directive()),
            emitter.statements(body)?,
        );
        let source = Codegen::new().build(&program).code;
        // Validate in the native loader scope, including arguments,
        // new.target, early returns and redeclarations of loader parameters.
        let params = crate::commonjs::PARAMETERS.join(",");
        validate(&format!("(function({params}) {{\n{source}\n}});"))
            .context("generated CommonJS wrapper failed Oxc validation")?;
        return Ok(source);
    }
    let mut statements = a.vec();
    let directives = || {
        if metadata.shared {
            a.vec1(a.directive(
                SPAN,
                a.string_literal(SPAN, "use shared", None),
                "use shared",
            ))
        } else {
            a.vec()
        }
    };
    let mut lazy_declarations = std::collections::BTreeSet::new();
    ensure!(
        metadata
            .request_phases
            .as_ref()
            .context("unattached_module_request_phases: use Abc::module_record")?
            .len()
            == metadata.module_requests.len(),
        "module_request_phase_count_mismatch"
    );
    let mut imports_by_request = std::collections::BTreeMap::<u32, Vec<&ir::Import>>::new();
    let mut lazy_bindings = std::collections::BTreeMap::new();
    for import in imports {
        ensure!(
            metadata.request_phase(import.module_request_index)? == import.phase,
            "module_import_phase_mismatch"
        );
        ensure!(
            metadata.module_requests[import.module_request_index as usize].as_ref()
                == import.source,
            "module_import_source_mismatch"
        );
        if !metadata.indirect_exports.is_empty()
            && import.phase == crate::metadata::RequestPhase::Lazy
            && let Some(name) = import.imported.as_deref()
        {
            lazy_bindings
                .entry((import.module_request_index, name))
                .or_insert(import);
        }
        imports_by_request
            .entry(import.module_request_index)
            .or_default()
            .push(import);
    }
    let has_lazy = metadata.has_lazy_requests();
    for (index, request) in metadata.module_requests.iter().enumerate() {
        let lazy = metadata.request_phase(index as u32)? == crate::metadata::RequestPhase::Lazy;
        if lazy {
            ensure!(emitter.arkts, "unsupported_lazy_module_requests");
            ensure!(
                imports_by_request.contains_key(&(index as u32)),
                "unsupported_lazy_request_without_binding: request {index}"
            );
        } else if metadata.shared {
            ensure!(
                imports_by_request.contains_key(&(index as u32)),
                "unsupported_shared_module: missing named request binding"
            );
        } else if !readable || !imports_by_request.contains_key(&(index as u32)) {
            // A binding declaration already requests the eager dependency.
            // Preserve bare side-effect requests and original request order.
            statements.push(
                a.module_declaration_import_declaration(
                    SPAN,
                    None,
                    a.string_literal(SPAN, a.str(request), None),
                    None,
                    NONE,
                    ImportOrExportKind::Value,
                )
                .into(),
            );
        }
        if has_lazy || readable || metadata.shared {
            // Phase is part of request identity. Preserve serialized ordering
            // even when one URL occurs as both eager and lazy requests.
            for import in imports_by_request
                .get(&(index as u32))
                .into_iter()
                .flatten()
            {
                if lazy {
                    lazy_declarations.insert(statements.len());
                }
                statements.push(emitter.import(import)?);
            }
        }
    }
    if !has_lazy && !readable && !metadata.shared {
        // Preserve existing eager-only source byte for byte.
        for import in imports {
            statements.push(emitter.import(import)?);
        }
    }
    statements.extend(emitter.statements(body)?);
    for export in &metadata.local_exports {
        let name = crate::module::slot_name(export.slot);
        statements.push(
            a.module_declaration_export_named_declaration(
                SPAN,
                None,
                a.vec1(a.export_specifier(
                    SPAN,
                    emitter.export_name(emitter.local_name(&name)),
                    emitter.export_name(&export.export_name),
                    ImportOrExportKind::Value,
                )),
                None,
                ImportOrExportKind::Value,
                NONE,
            )
            .into(),
        );
    }
    for export in &metadata.indirect_exports {
        let request = u32::from(export.module_request_index);
        // A direct export-from creates an eager request in es2abc. Export
        // the original lazy binding locally so the compiler records its
        // indirect export without performing a read or changing its phase.
        let (local, source) =
            if metadata.request_phase(request)? == crate::metadata::RequestPhase::Lazy {
                let binding = lazy_bindings
                    .get(&(request, export.import_name.as_str()))
                    .context("unsupported_lazy_indirect_export: missing matching live binding")?;
                ensure!(
                    binding.source == export.module_request.as_ref(),
                    "unsupported_lazy_indirect_export: mismatched request"
                );
                (emitter.local_name(&binding.local), None)
            } else {
                (
                    export.import_name.as_str(),
                    Some(a.string_literal(SPAN, a.str(&export.module_request), None)),
                )
            };
        statements.push(
            a.module_declaration_export_named_declaration(
                SPAN,
                None,
                a.vec1(a.export_specifier(
                    SPAN,
                    emitter.export_name(local),
                    emitter.export_name(&export.export_name),
                    ImportOrExportKind::Value,
                )),
                source,
                ImportOrExportKind::Value,
                NONE,
            )
            .into(),
        );
    }
    for export in &metadata.star_exports {
        ensure!(
            metadata.request_phase(u32::from(export.module_request_index))?
                == crate::metadata::RequestPhase::Eager,
            "unsupported_lazy_star_export"
        );
        statements.push(
            a.module_declaration_export_all_declaration(
                SPAN,
                None,
                a.string_literal(SPAN, a.str(&export.module_request), None),
                NONE,
                ImportOrExportKind::Value,
            )
            .into(),
        );
    }
    let source_type = if emitter.arkts {
        SourceType::ts()
    } else {
        SourceType::mjs()
    };
    let program = a.program(
        SPAN,
        source_type,
        "",
        a.vec(),
        None,
        directives(),
        statements,
    );
    print_program(a, program, &lazy_declarations)
        .context("generated module projection failed Oxc validation")
}

fn print_program<'a>(
    a: AstBuilder<'a>,
    program: Program<'a>,
    lazy_declarations: &std::collections::BTreeSet<usize>,
) -> Result<String> {
    let source_type = program.source_type;
    let source = Codegen::new().build(&program).code;
    validate_with_type(&source, source_type)?;
    if lazy_declarations.is_empty() {
        return Ok(source);
    }
    // Oxc 0.137 models source/defer import phases, but not Ark's lazy phase.
    // Print each structured declaration separately, adapting only its import
    // keyword. The body and all export nodes remain direct Oxc AST output.
    // The validated ordinary-import projection is not Ark semantic validation.
    let mut source = if !program.directives.is_empty() {
        let prologue = a.program(
            SPAN,
            source_type,
            "",
            a.vec(),
            None,
            program.directives,
            a.vec(),
        );
        Codegen::new().build(&prologue).code
    } else {
        String::new()
    };
    for (index, statement) in program.body.into_iter().enumerate() {
        let single = a.program(
            SPAN,
            source_type,
            "",
            a.vec(),
            None,
            a.vec(),
            a.vec1(statement),
        );
        let printed = Codegen::new().build(&single).code;
        if lazy_declarations.contains(&index) {
            source.push_str("import lazy ");
            source.push_str(
                printed
                    .strip_prefix("import ")
                    .context("invalid_lazy_import_ast")?,
            );
        } else {
            source.push_str(&printed);
        }
    }
    Ok(source)
}

/// Syntax validation includes Oxc's semantic early-error checks (e.g. duplicate
/// lexical declarations and invalid break/continue), beyond the parser alone.
pub fn validate(source: &str) -> Result<()> {
    validate_with_type(source, SourceType::mjs())
}

fn validate_with_type(source: &str, source_type: SourceType) -> Result<()> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    ensure!(
        !parsed.panicked && parsed.diagnostics.is_empty(),
        "JavaScript parse error: {:?}",
        parsed.diagnostics
    );
    let checked = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&parsed.program);
    ensure!(
        checked.diagnostics.is_empty(),
        "JavaScript semantic error: {:?}",
        checked.diagnostics
    );
    Ok(())
}

struct Emitter<'a> {
    ast: AstBuilder<'a>,
    arkts: bool,
    readable: bool,
    names: std::collections::BTreeMap<String, String>,
}

impl<'a> Emitter<'a> {
    fn local_name<'b>(&'b self, name: &'b str) -> &'b str {
        self.names.get(name).map(String::as_str).unwrap_or(name)
    }
    fn export_name(&self, name: &str) -> ModuleExportName<'a> {
        if is_identifier_name(name) {
            self.ast
                .module_export_name_identifier_name(SPAN, self.ast.ident(name))
        } else {
            self.ast
                .module_export_name_string_literal(SPAN, self.ast.str(name), None)
        }
    }
    fn import(&self, import: &ir::Import) -> Result<Statement<'a>> {
        if import.phase == crate::metadata::RequestPhase::Lazy {
            ensure!(self.arkts, "unsupported_lazy_module_requests");
            ensure!(
                import.imported.is_some(),
                "unsupported_lazy_namespace_import"
            );
        }
        let a = self.ast;
        let name = self.local_name(&import.local);
        self.check_name(name)?;
        let local = a.binding_identifier(SPAN, a.ident(name));
        let specifier = match import.imported.as_deref() {
            None => a.import_declaration_specifier_import_namespace_specifier(SPAN, local),
            Some("default") => a.import_declaration_specifier_import_default_specifier(SPAN, local),
            Some(name) => {
                let name = if is_identifier_name(name) {
                    a.module_export_name_identifier_name(SPAN, a.ident(name))
                } else {
                    a.module_export_name_string_literal(SPAN, a.str(name), None)
                };
                a.import_declaration_specifier_import_specifier(
                    SPAN,
                    name,
                    local,
                    ImportOrExportKind::Value,
                )
            }
        };
        Ok(a.module_declaration_import_declaration(
            SPAN,
            Some(a.vec1(specifier)),
            a.string_literal(SPAN, a.str(&import.source), None),
            None,
            NONE,
            ImportOrExportKind::Value,
        )
        .into())
    }
    fn check_name(&self, name: &str) -> Result<()> {
        ensure!(
            is_identifier_name(name) && !is_reserved_keyword(name),
            "invalid JavaScript identifier: {name:?}"
        );
        Ok(())
    }

    fn binding(&self, name: &str) -> Result<BindingPattern<'a>> {
        let name = self.local_name(name);
        self.check_name(name)?;
        Ok(self
            .ast
            .binding_pattern_binding_identifier(SPAN, self.ast.ident(name)))
    }

    fn parameters(&self, names: &[String], has_rest: bool) -> Result<FormalParameters<'a>> {
        self.method_parameters(names, has_rest, None)
    }

    fn method_parameters(
        &self,
        names: &[String],
        has_rest: bool,
        length: Option<u32>,
    ) -> Result<FormalParameters<'a>> {
        let a = self.ast;
        let (names, rest) = if has_rest {
            let (last, fixed) = names.split_last().context("missing rest parameter")?;
            (
                fixed,
                Some(a.alloc_formal_parameter_rest(
                    SPAN,
                    a.vec(),
                    a.binding_rest_element(SPAN, self.binding(last)?),
                    NONE,
                )),
            )
        } else {
            (names, None)
        };
        let mut parameters = a.vec_with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            // Defaults execute in the recovered body. A no-op initializer on
            // the first optional parameter restores native Function.length.
            let initializer =
                (length.map(|n| n as usize) == Some(index)).then(|| a.alloc(a.void_0(SPAN)));
            parameters.push(a.formal_parameter(
                SPAN,
                a.vec(),
                self.binding(name)?,
                NONE,
                initializer,
                false,
                None,
                false,
                false,
            ));
        }
        Ok(a.formal_parameters(SPAN, FormalParameterKind::FormalParameter, parameters, rest))
    }

    fn program(&self, function: &ir::Function) -> Result<Program<'a>> {
        let a = self.ast;
        ensure!(
            !function.flavor.is_concurrent(),
            "unsupported_concurrent_context: complete ArkTS module required"
        );
        self.check_name(&function.name)?;
        let params = self.parameters(&function.params, function.has_rest)?;
        // Non-simple parameter lists cannot have their own strict
        // directive. Preserve strictness for standalone script callers
        // by placing it at program scope instead.
        let (directives, inner) = if function.has_rest {
            (a.vec1(a.use_strict_directive()), a.vec())
        } else {
            (a.vec(), a.vec1(a.use_strict_directive()))
        };
        let body = a.function_body(SPAN, inner, self.statements(&function.body)?);
        let declaration = a.declaration_function(
            SPAN,
            FunctionType::FunctionDeclaration,
            Some(a.binding_identifier(SPAN, a.ident(&function.name))),
            false,
            function.flavor == ir::FunctionFlavor::Async,
            false,
            NONE,
            NONE,
            params,
            NONE,
            Some(body),
        );
        Ok(a.program(
            SPAN,
            if self.arkts {
                SourceType::ts()
            } else {
                SourceType::mjs()
            },
            "",
            a.vec(),
            None,
            directives,
            a.vec1(declaration.into()),
        ))
    }

    fn statements(&self, statements: &[ir::Statement]) -> Result<ArenaVec<'a, Statement<'a>>> {
        let mut body = self.ast.vec_with_capacity(statements.len());
        for statement in statements {
            body.push(
                self.statement(&statement.kind)
                    .with_context(|| format!("statement origins {:?}", statement.offsets))?,
            );
        }
        Ok(body)
    }

    fn block(&self, body: &[ir::Statement]) -> Result<Statement<'a>> {
        Ok(self.ast.statement_block(SPAN, self.statements(body)?))
    }

    fn statement(&self, statement: &Stmt) -> Result<Statement<'a>> {
        let a = self.ast;
        Ok(match statement {
            Stmt::Let { name, value } => {
                let declaration = a.variable_declarator(
                    SPAN,
                    VariableDeclarationKind::Let,
                    self.binding(name)?,
                    NONE,
                    value
                        .as_ref()
                        .map(|v| self.initializer(name, v))
                        .transpose()?,
                    false,
                );
                a.declaration_variable(
                    SPAN,
                    VariableDeclarationKind::Let,
                    a.vec1(declaration),
                    false,
                )
                .into()
            }
            Stmt::Assign {
                target:
                    Expr::SuperProperty {
                        home,
                        key,
                        receiver,
                    },
                value,
            } => {
                // Strict super writes must throw when [[Set]] returns
                // false. A null property read raises the native TypeError
                // without consulting a shadowable TypeError constructor.
                let success = self.home_property(home, key, receiver, Some(value))?;
                a.statement_if(
                    SPAN,
                    a.expression_unary(SPAN, UnaryOperator::LogicalNot, success),
                    a.statement_block(
                        SPAN,
                        a.vec1(a.statement_expression(
                            SPAN,
                            self.expr(&Expr::property(Expr::Null, Expr::String("super".into())))?,
                        )),
                    ),
                    None,
                )
            }
            Stmt::Assign { target, value } => a.statement_expression(
                SPAN,
                a.expression_assignment(
                    SPAN,
                    AssignmentOperator::Assign,
                    self.target(target)?.into(),
                    if let Expr::Name(name) = target {
                        self.initializer(name, value)?
                    } else {
                        self.expr(value)?
                    },
                ),
            ),
            Stmt::Destructure { targets, iterable } => {
                let mut elements = a.vec_with_capacity(targets.len());
                for target in targets {
                    ensure!(
                        matches!(target, Expr::Name(_)),
                        "invalid destructuring target"
                    );
                    let target: AssignmentTarget = self.target(target)?.into();
                    elements.push(Some(target.into()));
                }
                let pattern =
                    a.assignment_target_pattern_array_assignment_target(SPAN, elements, NONE);
                a.statement_expression(
                    SPAN,
                    a.expression_assignment(
                        SPAN,
                        AssignmentOperator::Assign,
                        pattern.into(),
                        self.expr(iterable)?,
                    ),
                )
            }
            Stmt::Expr(value) => a.statement_expression(SPAN, self.expr(value)?),
            Stmt::Return(value) => {
                // Anonymous function expressions in a return have an empty
                // runtime name. A surrounding assignment could infer a name.
                a.statement_return(
                    SPAN,
                    value
                        .as_ref()
                        .map(|v| self.initializer("", v))
                        .transpose()?,
                )
            }
            Stmt::Throw(value) => a.statement_throw(SPAN, self.expr(value)?),
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => a.statement_if(
                SPAN,
                self.expr(condition)?,
                self.block(then_body)?,
                if else_body.is_empty() {
                    None
                } else {
                    Some(self.block(else_body)?)
                },
            ),
            Stmt::Try {
                body,
                catch,
                finally,
            } => {
                let handler = catch
                    .as_ref()
                    .map(|c| -> Result<_> {
                        Ok(a.alloc_catch_clause(
                            SPAN,
                            Some(a.catch_parameter(SPAN, self.binding(&c.binding)?, NONE)),
                            a.block_statement(SPAN, self.statements(&c.body)?),
                        ))
                    })
                    .transpose()?;
                let finalizer = if finally.is_empty() {
                    None
                } else {
                    Some(a.alloc_block_statement(SPAN, self.statements(finally)?))
                };
                a.statement_try(
                    SPAN,
                    a.block_statement(SPAN, self.statements(body)?),
                    handler,
                    finalizer,
                )
            }
            Stmt::ForOf {
                binding,
                iterable,
                body,
            }
            | Stmt::ForIn {
                binding,
                object: iterable,
                body,
            } => {
                let decl = a.variable_declarator(
                    SPAN,
                    VariableDeclarationKind::Const,
                    self.binding(binding)?,
                    NONE,
                    None,
                    false,
                );
                let left = a.for_statement_left_variable_declaration(
                    SPAN,
                    VariableDeclarationKind::Const,
                    a.vec1(decl),
                    false,
                );
                if matches!(statement, Stmt::ForIn { .. }) {
                    a.statement_for_in(SPAN, left, self.expr(iterable)?, self.block(body)?)
                } else {
                    a.statement_for_of(SPAN, false, left, self.expr(iterable)?, self.block(body)?)
                }
            }
            Stmt::While { condition, body } => {
                a.statement_while(SPAN, self.expr(condition)?, self.block(body)?)
            }
            Stmt::Switch { value, cases } => {
                let mut ast_cases = a.vec_with_capacity(cases.len());
                for (test, body) in cases {
                    ast_cases.push(a.switch_case(
                        SPAN,
                        Some(self.number(*test)),
                        self.statements(body)?,
                    ));
                }
                a.statement_switch(SPAN, self.expr(value)?, ast_cases)
            }
            Stmt::Break => a.statement_break(SPAN, None),
            Stmt::Continue => a.statement_continue(SPAN, None),
        })
    }

    fn home_property(
        &self,
        home: &Expr,
        key: &Expr,
        receiver: &Expr,
        value: Option<&Expr>,
    ) -> Result<Expression<'a>> {
        let a = self.ast;
        let get_proto = self.member(
            &Expr::name("Object"),
            &Expr::String("getPrototypeOf".into()),
        )?;
        let base = a.expression_call(
            SPAN,
            get_proto.into(),
            NONE,
            a.vec1(self.expr(home)?.into()),
            false,
        );
        let op = if value.is_some() { "set" } else { "get" };
        let reflect = self.member(&Expr::name("Reflect"), &Expr::String(op.into()))?;
        let mut args = a.vec_with_capacity(4);
        args.push(base.into());
        args.push(self.expr(key)?.into());
        if let Some(value) = value {
            args.push(self.expr(value)?.into());
        }
        args.push(self.expr(receiver)?.into());
        Ok(a.expression_call(SPAN, reflect.into(), NONE, args, false))
    }

    fn member(&self, object: &Expr, key: &Expr) -> Result<MemberExpression<'a>> {
        if self.readable
            && let Expr::String(name) = key
            && is_identifier_name(name)
        {
            return Ok(self.ast.member_expression_static(
                SPAN,
                self.expr(object)?,
                self.ast.identifier_name(SPAN, self.ast.str(name)),
                false,
            ));
        }
        Ok(self
            .ast
            .member_expression_computed(SPAN, self.expr(object)?, self.expr(key)?, false))
    }

    fn target(&self, value: &Expr) -> Result<SimpleAssignmentTarget<'a>> {
        let a = self.ast;
        Ok(match value {
            Expr::Name(name) => {
                let name = self.local_name(name);
                self.check_name(name)?;
                a.simple_assignment_target_assignment_target_identifier(SPAN, a.ident(name))
            }
            Expr::Property { object, key } => self.member(object, key)?.into(),
            _ => bail!("assignment/update target must be a name or property"),
        })
    }

    fn number(&self, value: f64) -> Expression<'a> {
        let a = self.ast;
        if value.is_nan() {
            return a.expression_binary(SPAN, a.number_0(), BinaryOperator::Division, a.number_0());
        }
        if value.is_sign_negative() {
            return a.expression_unary(SPAN, UnaryOperator::UnaryNegation, self.number(-value));
        }
        if value.is_infinite() {
            return a.expression_binary(
                SPAN,
                self.number(1.0),
                BinaryOperator::Division,
                a.number_0(),
            );
        }
        a.expression_numeric_literal(SPAN, value, None, NumberBase::Decimal)
    }

    fn array(&self, values: &[Expr]) -> Result<Expression<'a>> {
        let mut elements = self.ast.vec_with_capacity(values.len());
        for value in values {
            elements.push(self.expr(value)?.into());
        }
        Ok(self.ast.expression_array(SPAN, elements))
    }

    fn method(
        &self,
        flavor: ir::FunctionFlavor,
        params: &[String],
        has_rest: bool,
        body: &[ir::Statement],
        length: Option<u32>,
    ) -> Result<Expression<'a>> {
        let a = self.ast;
        ensure!(
            !flavor.is_concurrent(),
            "unsupported_concurrent_context: method"
        );
        Ok(a.expression_function(
            SPAN,
            FunctionType::FunctionExpression,
            None,
            false,
            flavor == ir::FunctionFlavor::Async,
            false,
            NONE,
            NONE,
            self.method_parameters(params, has_rest, length)?,
            NONE,
            Some(a.function_body(SPAN, a.vec(), self.statements(body)?)),
        ))
    }

    fn object<'e>(
        &self,
        values: impl ExactSizeIterator<Item = (&'e str, &'e Expr)>,
    ) -> Result<Expression<'a>> {
        let a = self.ast;
        let mut properties = a.vec_with_capacity(values.len());
        for (key, value) in values {
            // __proto__ must remain a data property, including in readable output.
            let computed = !self.readable || key == "__proto__";
            let key = if !computed && is_identifier_name(key) {
                a.property_key_static_identifier(SPAN, a.str(key))
            } else {
                a.expression_string_literal(SPAN, a.str(key), None).into()
            };
            let (value, method) = if let Expr::Method {
                flavor,
                params,
                has_rest,
                body,
                literal_length: Some(length),
            } = value
            {
                (
                    self.method(*flavor, params, *has_rest, body, Some(*length))?,
                    true,
                )
            } else {
                (self.expr(value)?, false)
            };
            properties.push(a.object_property_kind_object_property(
                SPAN,
                PropertyKind::Init,
                key,
                value,
                method,
                false,
                computed,
            ));
        }
        Ok(a.expression_object(SPAN, properties))
    }

    fn define_property(
        &self,
        object: &Expr,
        key: &Expr,
        value: &Expr,
        enumerable: bool,
    ) -> Result<Expression<'a>> {
        let a = self.ast;
        let define = self.member(
            &Expr::name("Object"),
            &Expr::String("defineProperty".into()),
        )?;
        let set_proto = self.member(
            &Expr::name("Object"),
            &Expr::String("setPrototypeOf".into()),
        )?;
        // Runtime descriptors have no inherited get/set fields.
        let descriptor = self.object(
            [
                ("value", value),
                ("writable", &Expr::Bool(true)),
                ("enumerable", &Expr::Bool(enumerable)),
                ("configurable", &Expr::Bool(true)),
            ]
            .into_iter(),
        )?;
        let mut args = a.vec_with_capacity(2);
        args.push(descriptor.into());
        args.push(a.expression_null_literal(SPAN).into());
        let clean = a.expression_call(SPAN, set_proto.into(), NONE, args, false);
        let mut args = a.vec_with_capacity(3);
        args.push(self.expr(object)?.into());
        args.push(self.expr(key)?.into());
        args.push(clean.into());
        Ok(a.expression_call(SPAN, define.into(), NONE, args, false))
    }

    /// Native array syntax when a chain is already one expression.
    /// Otherwise append in place, bypassing both prototype setters and
    /// application iterators on the previously materialized array.
    fn append_spread(&self, array: &Expr, iterable: &Expr) -> Result<Expression<'a>> {
        let a = self.ast;
        let mut prior = array;
        let mut inputs = vec![iterable];
        while let Expr::AppendSpread { array, iterable } = prior {
            inputs.push(iterable);
            prior = array;
        }
        let prefix = match prior {
            Expr::SpreadArray(first) => {
                inputs.push(first);
                Some(&[][..])
            }
            Expr::ArrayWithSpread { prefix, iterable } => {
                inputs.push(iterable);
                Some(prefix.as_slice())
            }
            _ => None,
        };
        if let Some(prefix) = prefix {
            let mut elements = a.vec_with_capacity(prefix.len() + inputs.len());
            for value in prefix {
                elements.push(self.expr(value)?.into());
            }
            for input in inputs.into_iter().rev() {
                elements.push(a.array_expression_element_spread_element(SPAN, self.expr(input)?));
            }
            return Ok(a.expression_array(SPAN, elements));
        }
        let object = Expr::name("__abc_spread_array");
        let append = Expr::DefineDataProperty {
            object: Box::new(object.clone()),
            key: Box::new(Expr::property(
                object.clone(),
                Expr::String("length".into()),
            )),
            value: Box::new(Expr::name("__abc_spread_item")),
            enumerable: true,
        };
        let statement = ir::Statement::synthetic;
        let body = self.statements(&[
            statement(Stmt::ForOf {
                binding: "__abc_spread_item".into(),
                iterable: Expr::name("__abc_spread_input"),
                body: vec![statement(Stmt::Expr(append))],
            }),
            statement(Stmt::Return(Some(object))),
        ])?;
        let helper = a.expression_arrow_function(
            SPAN,
            false,
            false,
            NONE,
            self.parameters(
                &["__abc_spread_array".into(), "__abc_spread_input".into()],
                false,
            )?,
            NONE,
            a.function_body(SPAN, a.vec(), body),
        );
        let mut args = a.vec_with_capacity(2);
        args.push(self.expr(array)?.into());
        args.push(self.expr(iterable)?.into());
        Ok(a.expression_call(SPAN, helper, NONE, args, false))
    }

    fn arguments(&self, args: &[Expr]) -> Result<ArenaVec<'a, Argument<'a>>> {
        let mut arguments = self.ast.vec_with_capacity(args.len());
        for arg in args {
            arguments.push(self.expr(arg)?.into());
        }
        Ok(arguments)
    }

    fn shared_field(&self, field: &crate::sendable::Field) -> ClassElement<'a> {
        let a = self.ast;
        let mut types = a.vec();
        for bit in [1, 2, 4, 16, crate::sendable::GENERIC, 64, 128] {
            if field.type_mask & bit == 0 {
                continue;
            }
            types.push(match bit {
                1 => a.ts_type_number_keyword(SPAN),
                2 => a.ts_type_string_keyword(SPAN),
                4 => a.ts_type_boolean_keyword(SPAN),
                16 => a.ts_type_big_int_keyword(SPAN),
                crate::sendable::GENERIC => a.ts_type_type_reference(
                    SPAN,
                    a.ts_type_name_identifier_reference(SPAN, crate::sendable::GENERIC_NAME),
                    NONE,
                ),
                64 => a.ts_type_null_keyword(SPAN),
                128 => a.ts_type_undefined_keyword(SPAN),
                _ => unreachable!(),
            });
        }
        let ty = if types.len() == 1 {
            types.pop().unwrap()
        } else {
            a.ts_type_union_type(SPAN, types)
        };
        let initial_value = field.initial_value.as_ref().and_then(|value| {
            use crate::sendable::StaticValue;
            Some(match value {
                StaticValue::Undefined => return None,
                StaticValue::Null => a.expression_null_literal(SPAN),
                StaticValue::Bool(b) => a.expression_boolean_literal(SPAN, *b),
                StaticValue::Number(n) => self.number(*n),
                StaticValue::String(s) => a.expression_string_literal(SPAN, a.str(s), None),
            })
        });
        a.class_element_property_definition(
            SPAN,
            PropertyDefinitionType::PropertyDefinition,
            a.vec(),
            a.property_key_static_identifier(SPAN, a.str(&field.name)),
            Some(a.alloc_ts_type_annotation(SPAN, ty)),
            initial_value,
            false,
            field.is_static,
            false,
            false,
            false,
            false,
            false,
            None,
        )
    }

    fn class_method(
        &self,
        key: &str,
        is_static: bool,
        function: &ir::ClassFunction,
        constructor: bool,
        sendable: bool,
    ) -> Result<ClassElement<'a>> {
        let a = self.ast;
        ensure!(
            !function.flavor.is_concurrent()
                && (!constructor || function.flavor == ir::FunctionFlavor::Sync),
            "async constructor is invalid"
        );
        ensure!(
            function.literal_length.is_none_or(|length| {
                sendable
                    && (length as usize)
                        < function
                            .params
                            .len()
                            .saturating_sub(usize::from(function.has_rest))
            }),
            "invalid shared method length"
        );
        let directives = if sendable && constructor {
            a.vec1(a.directive(
                SPAN,
                a.string_literal(SPAN, "use sendable", None),
                "use sendable",
            ))
        } else {
            a.vec()
        };
        let function = a.alloc_function(
            SPAN,
            FunctionType::FunctionExpression,
            None,
            false,
            function.flavor == ir::FunctionFlavor::Async,
            false,
            NONE,
            NONE,
            self.method_parameters(&function.params, function.has_rest, function.literal_length)?,
            NONE,
            Some(a.function_body(SPAN, directives, self.statements(&function.body)?)),
        );
        let plain = sendable || (self.readable && is_identifier_name(key));
        let key = if plain {
            // Computed keys may be omitted from Ark's shared method buffer.
            ensure!(
                is_identifier_name(key),
                "unsupported_sendable_class: member key"
            );
            a.property_key_static_identifier(SPAN, a.str(key))
        } else {
            a.expression_string_literal(SPAN, a.str(key), None).into()
        };
        Ok(a.class_element_method_definition(
            SPAN,
            MethodDefinitionType::MethodDefinition,
            a.vec(),
            key,
            function,
            if constructor {
                MethodDefinitionKind::Constructor
            } else {
                MethodDefinitionKind::Method
            },
            !constructor && !plain,
            is_static,
            false,
            false,
            None,
        ))
    }

    /// Ark's forwarding opcode copies frame arguments, not an iterable. A fresh
    /// own iterator adapts the untouched strict arguments object to native super
    /// without observing Array/arguments/IteratorPrototype hooks. Only the
    /// standard Symbol.iterator key is an intrinsic dependency.
    fn super_forward_all_args(&self) -> Result<Expression<'a>> {
        let a = self.ast;
        let args = Expr::name("__abc_forward_args");
        let index = Expr::name("__abc_forward_index");
        let statement = ir::Statement::synthetic;
        let next = Expr::Closure {
            flavor: ir::FunctionFlavor::Sync,
            has_rest: false,
            params: vec![],
            arrow: true,
            body: vec![
                statement(Stmt::If {
                    condition: Expr::binary(
                        "<",
                        index.clone(),
                        Expr::property(args.clone(), Expr::String("length".into())),
                    ),
                    then_body: vec![
                        statement(Stmt::Let {
                            name: "__abc_forward_value".into(),
                            value: Some(Expr::property(args, index.clone())),
                        }),
                        statement(Stmt::Expr(Expr::Update {
                            op: "++".into(),
                            value: Box::new(index),
                        })),
                        statement(Stmt::Return(Some(Expr::Object(vec![
                            ("done".into(), Expr::Bool(false)),
                            ("value".into(), Expr::name("__abc_forward_value")),
                        ])))),
                    ],
                    else_body: vec![],
                }),
                statement(Stmt::Return(Some(Expr::Object(vec![
                    ("done".into(), Expr::Bool(true)),
                    ("value".into(), Expr::Undefined),
                ])))),
            ],
        };
        let iterator = Expr::Closure {
            flavor: ir::FunctionFlavor::Sync,
            has_rest: false,
            params: vec![],
            arrow: true,
            body: vec![statement(Stmt::Return(Some(Expr::Object(vec![(
                "next".into(),
                next,
            )]))))],
        };
        let key = self.expr(&Expr::property(
            Expr::name("Symbol"),
            Expr::String("iterator".into()),
        ))?;
        let iterable = a.expression_object(
            SPAN,
            a.vec1(a.object_property_kind_object_property(
                SPAN,
                PropertyKind::Init,
                key.into(),
                self.expr(&iterator)?,
                false,
                false,
                true,
            )),
        );
        let mut body = self.statements(&[statement(Stmt::Let {
            name: "__abc_forward_index".into(),
            value: Some(Expr::Number(0.0)),
        })])?;
        body.push(a.statement_return(SPAN, Some(iterable)));
        let factory = a.expression_arrow_function(
            SPAN,
            false,
            false,
            NONE,
            self.parameters(&["__abc_forward_args".into()], false)?,
            NONE,
            a.function_body(SPAN, a.vec(), body),
        );
        let iterable = a.expression_call(
            SPAN,
            factory,
            NONE,
            self.arguments(&[Expr::name("arguments")])?,
            false,
        );
        Ok(a.expression_call(
            SPAN,
            a.expression_super(SPAN),
            NONE,
            a.vec1(a.argument_spread_element(SPAN, iterable)),
            false,
        ))
    }

    /// Assignment to an identifier supplies a native inferred name. Match
    /// it *after* import/export renaming. An explicit named function would
    /// introduce a new inner binding and could change recursive reads.
    fn initializer(&self, target: &str, expr: &Expr) -> Result<Expression<'a>> {
        if self.readable
            && let Expr::FunctionObject {
                value,
                name,
                length,
                member_overrides,
            } = expr
            && member_overrides.is_empty()
            && self.local_name(target) == name
        {
            let arity = match value.as_ref() {
                Expr::Closure {
                    params, has_rest, ..
                } => params.len().checked_sub(usize::from(*has_rest)),
                Expr::Class {
                    sendable_name: None,
                    constructor,
                    ..
                } => constructor
                    .params
                    .len()
                    .checked_sub(usize::from(constructor.has_rest)),
                _ => None,
            };
            if arity == Some(*length as usize) {
                return self.expr(value);
            }
        }
        self.expr(expr)
    }

    fn function_object(
        &self,
        value: &Expr,
        name: &str,
        length: u32,
        overrides: &[ir::MethodDescriptor],
    ) -> Result<Expression<'a>> {
        let a = self.ast;
        let descriptor = |value| {
            Expr::call(
                Expr::property(Expr::name("Object"), Expr::String("setPrototypeOf".into())),
                vec![
                    Expr::Object(vec![
                        ("value".into(), value),
                        ("configurable".into(), Expr::Bool(true)),
                    ]),
                    Expr::Null,
                ],
            )
        };
        let descriptors = |name: &str, length: u32| {
            Expr::Object(vec![
                ("name".into(), descriptor(Expr::String(name.into()))),
                ("length".into(), descriptor(Expr::Number(f64::from(length)))),
            ])
        };
        let define = || {
            Expr::property(
                Expr::name("Object"),
                Expr::String("defineProperties".into()),
            )
        };
        let mut args = a.vec_with_capacity(2);
        args.push(self.expr(value)?.into());
        let callee = match value {
            Expr::Closure { .. } | Expr::Method { .. } => {
                ensure!(overrides.is_empty(), "member descriptors on a non-class");
                args.push(self.expr(&descriptors(name, length))?.into());
                self.expr(&define())?
            }
            Expr::Class {
                sendable_name: None,
                methods,
                ..
            } => {
                let class = Expr::name("__abc_class");
                let fix = |target, name: &str, length| {
                    ir::Statement::synthetic(Stmt::Expr(Expr::call(
                        define(),
                        vec![target, descriptors(name, length)],
                    )))
                };
                let mut body = vec![fix(class.clone(), name, length)];
                for item in overrides {
                    let member = methods
                        .get(item.member_index)
                        .context("invalid class descriptor index")?;
                    let owner = if member.is_static {
                        class.clone()
                    } else {
                        Expr::property(class.clone(), Expr::String("prototype".into()))
                    };
                    let method = Expr::property(owner, Expr::String(member.key.clone()));
                    body.push(fix(method, &item.name, item.length));
                }
                body.push(ir::Statement::synthetic(Stmt::Return(Some(class))));
                self.expr(&Expr::Closure {
                    flavor: ir::FunctionFlavor::Sync,
                    has_rest: false,
                    params: vec!["__abc_class".into()],
                    body,
                    arrow: true,
                })?
            }
            _ => bail!("unsupported native function descriptor target"),
        };
        Ok(a.expression_call(SPAN, callee, NONE, args, false))
    }

    fn expr(&self, expr: &Expr) -> Result<Expression<'a>> {
        let a = self.ast;
        Ok(match expr {
            Expr::Undefined => a.void_0(SPAN),
            Expr::Null => a.expression_null_literal(SPAN),
            Expr::Bool(value) => a.expression_boolean_literal(SPAN, *value),
            Expr::Number(value) => self.number(*value),
            Expr::BigInt(value) => a.expression_big_int_literal(
                SPAN,
                a.str(value.decimal()),
                None,
                BigintBase::Decimal,
            ),
            Expr::String(value) => a.expression_string_literal(SPAN, a.str(value), None),
            Expr::Name(name) => {
                let name = self.local_name(name);
                self.check_name(name)?;
                a.expression_identifier(SPAN, a.ident(name))
            }
            Expr::LazyImportRead { binding } => {
                ensure!(self.arkts, "unsupported_lazy_module_requests");
                ensure!(
                    binding.phase == crate::metadata::RequestPhase::Lazy
                        && binding.imported.is_some(),
                    "invalid_lazy_import_binding"
                );
                let name = self.local_name(&binding.local);
                self.check_name(name)?;
                a.expression_identifier(SPAN, a.ident(name))
            }
            Expr::GlobalObject => a.expression_identifier(SPAN, "globalThis"),
            Expr::This => a.expression_this(SPAN),
            Expr::Super => a.expression_super(SPAN),
            Expr::SuperForwardAllArgs => self.super_forward_all_args()?,
            Expr::SuperSpread(arguments) => a.expression_call(
                SPAN,
                a.expression_super(SPAN),
                NONE,
                a.vec1(a.argument_spread_element(SPAN, self.expr(arguments)?)),
                false,
            ),
            Expr::NewTarget => a.expression_meta_property(
                SPAN,
                a.identifier_name(SPAN, a.ident("new")),
                a.identifier_name(SPAN, a.ident("target")),
            ),
            Expr::Await(value) => a.expression_await(SPAN, self.expr(value)?),
            Expr::DynamicImport(value) => a.expression_import(SPAN, self.expr(value)?, None, None),
            Expr::DeleteProperty { object, key } => a.expression_unary(
                SPAN,
                UnaryOperator::Delete,
                self.member(object, key)?.into(),
            ),
            Expr::Unary { op, value } => a.expression_unary(
                SPAN,
                match op.as_str() {
                    "typeof" => UnaryOperator::Typeof,
                    "!" => UnaryOperator::LogicalNot,
                    "~" => UnaryOperator::BitwiseNot,
                    "+" => UnaryOperator::UnaryPlus,
                    "-" => UnaryOperator::UnaryNegation,
                    "void" => UnaryOperator::Void,
                    _ => bail!("unsupported unary operator {op:?}"),
                },
                self.expr(value)?,
            ),
            Expr::Update { op, value } => a.expression_update(
                SPAN,
                match op.as_str() {
                    "++" => UpdateOperator::Increment,
                    "--" => UpdateOperator::Decrement,
                    _ => bail!("unsupported update operator {op:?}"),
                },
                true,
                self.target(value)?,
            ),
            Expr::Binary { op, left, right } => {
                let left = self.expr(left)?;
                let right = self.expr(right)?;
                match op.as_str() {
                    "&&" => a.expression_logical(SPAN, left, LogicalOperator::And, right),
                    "||" => a.expression_logical(SPAN, left, LogicalOperator::Or, right),
                    "??" => a.expression_logical(SPAN, left, LogicalOperator::Coalesce, right),
                    _ => a.expression_binary(SPAN, left, binary_operator(op)?, right),
                }
            }
            Expr::Conditional {
                condition,
                consequent,
                alternate,
            } => a.expression_conditional(
                SPAN,
                self.expr(condition)?,
                self.expr(consequent)?,
                self.expr(alternate)?,
            ),
            Expr::Property { object, key } => self.member(object, key)?.into(),
            Expr::SuperProperty {
                home,
                key,
                receiver,
            } => self.home_property(home, key, receiver, None)?,
            Expr::DefineDataProperty {
                object,
                key,
                value,
                enumerable,
            } => self.define_property(object, key, value, *enumerable)?,
            Expr::Call { callee, args } => {
                a.expression_call(SPAN, self.expr(callee)?, NONE, self.arguments(args)?, false)
            }
            Expr::CallWithReceiver {
                callee,
                receiver,
                args,
            } => {
                let apply = self.member(&Expr::name("Reflect"), &Expr::String("apply".into()))?;
                let mut arguments = a.vec_with_capacity(3);
                arguments.push(self.expr(callee)?.into());
                arguments.push(self.expr(receiver)?.into());
                arguments.push(self.array(args)?.into());
                a.expression_call(SPAN, apply.into(), NONE, arguments, false)
            }
            Expr::AppendSpread { array, iterable } => self.append_spread(array, iterable)?,
            Expr::ArrayWithSpread { prefix, iterable } => {
                let mut elements = a.vec_with_capacity(prefix.len() + 1);
                for value in prefix {
                    elements.push(self.expr(value)?.into());
                }
                elements
                    .push(a.array_expression_element_spread_element(SPAN, self.expr(iterable)?));
                a.expression_array(SPAN, elements)
            }
            Expr::SpreadArray(iterable) => {
                let spread = a.array_expression_element_spread_element(SPAN, self.expr(iterable)?);
                a.expression_array(SPAN, a.vec1(spread))
            }
            Expr::Apply {
                callee,
                receiver,
                arguments,
            } => {
                let apply = self.member(&Expr::name("Reflect"), &Expr::String("apply".into()))?;
                let mut args = a.vec_with_capacity(3);
                args.push(self.expr(callee)?.into());
                args.push(self.expr(receiver)?.into());
                args.push(self.expr(arguments)?.into());
                a.expression_call(SPAN, apply.into(), NONE, args, false)
            }
            Expr::ConstructWithArray { callee, arguments } => {
                let construct =
                    self.member(&Expr::name("Reflect"), &Expr::String("construct".into()))?;
                let mut args = a.vec_with_capacity(2);
                args.push(self.expr(callee)?.into());
                args.push(self.expr(arguments)?.into());
                a.expression_call(SPAN, construct.into(), NONE, args, false)
            }
            Expr::New { callee, args } => {
                a.expression_new(SPAN, self.expr(callee)?, NONE, self.arguments(args)?)
            }
            Expr::FunctionObject {
                value,
                name,
                length,
                member_overrides,
            } => self.function_object(value, name, *length, member_overrides)?,
            Expr::Closure {
                flavor,
                params,
                has_rest,
                body,
                arrow,
            } => {
                let params = self.parameters(params, *has_rest)?;
                // Both forms inherit strict mode from the enclosing function.
                let directives = if flavor.is_concurrent() {
                    ensure!(
                        self.arkts && !arrow,
                        "unsupported_concurrent_context: ArkTS ordinary function required"
                    );
                    a.vec1(a.directive(
                        SPAN,
                        a.string_literal(SPAN, "use concurrent", None),
                        "use concurrent",
                    ))
                } else {
                    a.vec()
                };
                let body = a.function_body(SPAN, directives, self.statements(body)?);
                if *arrow {
                    a.expression_arrow_function(
                        SPAN,
                        false,
                        flavor.is_async(),
                        NONE,
                        params,
                        NONE,
                        body,
                    )
                } else {
                    a.expression_function(
                        SPAN,
                        FunctionType::FunctionExpression,
                        None,
                        false,
                        flavor.is_async(),
                        false,
                        NONE,
                        NONE,
                        params,
                        NONE,
                        Some(body),
                    )
                }
            }
            Expr::Method {
                flavor,
                params,
                has_rest,
                body,
                literal_length,
            } => {
                ensure!(
                    literal_length.is_none(),
                    "literal method outside its object"
                );
                let function = self.method(*flavor, params, *has_rest, body, None)?;
                let key = a.expression_string_literal(SPAN, "m", None).into();
                let property = a.object_property_kind_object_property(
                    SPAN,
                    PropertyKind::Init,
                    key,
                    function,
                    true,
                    false,
                    true,
                );
                a.member_expression_computed(
                    SPAN,
                    a.expression_object(SPAN, a.vec1(property)),
                    a.expression_string_literal(SPAN, "m", None),
                    false,
                )
                .into()
            }
            Expr::Class {
                sendable_name,
                sendable_fields,
                heritage,
                constructor,
                methods,
            } => {
                let sendable = sendable_name.is_some();
                let id = if let Some(name) = sendable_name {
                    ensure!(
                        self.arkts && heritage.is_none(),
                        "unsupported_sendable_class: ArkTS output required for shared classes"
                    );
                    self.check_name(name)?;
                    Some(a.binding_identifier(SPAN, a.ident(name)))
                } else {
                    None
                };
                ensure!(
                    sendable || sendable_fields.is_empty(),
                    "unexpected shared fields on an ordinary class"
                );
                crate::sendable::validate_fields(sendable_fields)?;
                let generic = sendable_fields
                    .iter()
                    .any(|f| f.type_mask & crate::sendable::GENERIC != 0);
                let type_params = generic.then(|| {
                    a.alloc_ts_type_parameter_declaration(
                        SPAN,
                        a.vec1(a.ts_type_parameter(
                            SPAN,
                            a.binding_identifier(SPAN, crate::sendable::GENERIC_NAME),
                            None,
                            None,
                            false,
                            false,
                            false,
                        )),
                    )
                });
                let mut elements = a.vec_with_capacity(methods.len() + sendable_fields.len() + 1);
                for field in sendable_fields {
                    elements.push(self.shared_field(field));
                }
                elements.push(self.class_method(
                    "constructor",
                    false,
                    constructor,
                    true,
                    sendable,
                )?);
                for method in methods {
                    elements.push(self.class_method(
                        &method.key,
                        method.is_static,
                        &method.function,
                        false,
                        sendable,
                    )?);
                }
                a.expression_class(
                    SPAN,
                    ClassType::ClassExpression,
                    a.vec(),
                    id,
                    type_params,
                    heritage
                        .as_ref()
                        .map(|value| self.expr(value))
                        .transpose()?,
                    NONE,
                    a.vec(),
                    a.class_body(SPAN, elements),
                    false,
                    false,
                )
            }
            Expr::Array(values) => self.array(values)?,
            Expr::Object(values) => self.object(values.iter().map(|(k, v)| (k.as_str(), v)))?,
        })
    }
}

fn binary_operator(op: &str) -> Result<BinaryOperator> {
    Ok(match op {
        "==" => BinaryOperator::Equality,
        "!=" => BinaryOperator::Inequality,
        "===" => BinaryOperator::StrictEquality,
        "!==" => BinaryOperator::StrictInequality,
        "<" => BinaryOperator::LessThan,
        "<=" => BinaryOperator::LessEqualThan,
        ">" => BinaryOperator::GreaterThan,
        ">=" => BinaryOperator::GreaterEqualThan,
        "+" => BinaryOperator::Addition,
        "-" => BinaryOperator::Subtraction,
        "*" => BinaryOperator::Multiplication,
        "/" => BinaryOperator::Division,
        "%" => BinaryOperator::Remainder,
        "**" => BinaryOperator::Exponential,
        "<<" => BinaryOperator::ShiftLeft,
        ">>" => BinaryOperator::ShiftRight,
        ">>>" => BinaryOperator::ShiftRightZeroFill,
        "|" => BinaryOperator::BitwiseOR,
        "^" => BinaryOperator::BitwiseXOR,
        "&" => BinaryOperator::BitwiseAnd,
        "in" => BinaryOperator::In,
        "instanceof" => BinaryOperator::Instanceof,
        _ => bail!("unsupported binary operator {op:?}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn function(body: Vec<Stmt>) -> ir::Function {
        ir::Function {
            flavor: ir::FunctionFlavor::Sync,
            has_rest: false,
            name: "example".into(),
            params: vec!["a".into(), "b".into(), "c".into()],
            body: body.into_iter().map(ir::Statement::synthetic).collect(),
        }
    }

    fn returns(expr: Expr) -> String {
        emit(&function(vec![Stmt::Return(Some(expr))])).unwrap()
    }

    #[test]
    fn closure_forms_build_anonymous_ast_and_nested_returns() {
        for arrow in [false, true] {
            let closure = Expr::Closure {
                flavor: ir::FunctionFlavor::Sync,
                has_rest: false,
                params: vec!["value".into()],
                body: vec![ir::Statement::synthetic(Stmt::Return(Some(
                    Expr::Closure {
                        flavor: ir::FunctionFlavor::Sync,
                        has_rest: false,
                        params: vec![],
                        body: vec![ir::Statement::synthetic(Stmt::Return(Some(Expr::name(
                            "value",
                        ))))],
                        arrow: !arrow,
                    },
                )))],
                arrow,
            };
            let allocator = Allocator::default();
            let emitter = Emitter {
                ast: AstBuilder::new(&allocator),
                arkts: false,
                readable: false,
                names: Default::default(),
            };
            let expression = emitter.expr(&closure).unwrap();
            let (params, body) = match &expression {
                Expression::FunctionExpression(function) => {
                    assert!(!arrow);
                    assert!(function.id.is_none());
                    assert!(!function.generator && !function.r#async);
                    (&function.params, function.body.as_ref().unwrap())
                }
                Expression::ArrowFunctionExpression(function) => {
                    assert!(arrow);
                    assert!(!function.expression && !function.r#async);
                    (&function.params, &function.body)
                }
                _ => panic!("closure expression expected"),
            };
            assert_eq!(params.items.len(), 1);
            assert!(body.directives.is_empty());
            let Statement::ReturnStatement(returned) = &body.statements[0] else {
                panic!("nested return expected")
            };
            match returned.argument.as_ref().unwrap() {
                Expression::FunctionExpression(nested) => {
                    assert!(arrow);
                    assert!(nested.id.is_none());
                    assert!(matches!(
                        nested.body.as_ref().unwrap().statements[0],
                        Statement::ReturnStatement(_)
                    ));
                }
                Expression::ArrowFunctionExpression(nested) => {
                    assert!(!arrow);
                    assert!(!nested.expression);
                    assert!(matches!(
                        nested.body.statements[0],
                        Statement::ReturnStatement(_)
                    ));
                }
                _ => panic!("returned closure expected"),
            }
            let source = returns(closure);
            validate(&source).unwrap();
            assert_eq!(source.matches("use strict").count(), 1, "{source}");
        }
    }

    #[test]
    fn closure_parameters_obey_enclosing_strict_mode() {
        for arrow in [false, true] {
            for params in [
                vec!["x", "x"],
                vec!["eval"],
                vec!["arguments"],
                vec!["this"],
                vec!["a-b"],
                vec!["x); evil(); ("],
            ] {
                let result = emit(&function(vec![Stmt::Return(Some(Expr::Closure {
                    flavor: ir::FunctionFlavor::Sync,
                    has_rest: false,
                    params: params.iter().map(|name| (*name).into()).collect(),
                    body: vec![],
                    arrow,
                }))]));
                assert!(result.is_err(), "arrow={arrow}, params={params:?}");
            }
        }
    }

    #[test]
    fn async_flavor_uses_native_ast_and_rejects_async_constructors() {
        let mut f = function(vec![Stmt::Return(Some(Expr::Bool(false)))]);
        f.flavor = ir::FunctionFlavor::Async;
        assert!(emit(&f).unwrap().starts_with("async function"));
        for arrow in [false, true] {
            let expr = Expr::Closure {
                flavor: ir::FunctionFlavor::Async,
                has_rest: false,
                params: vec![],
                body: vec![],
                arrow,
            };
            let source = returns(expr);
            assert!(source.contains("async"), "{source}");
            validate(&source).unwrap();
        }
        let source = returns(Expr::Method {
            literal_length: None,
            flavor: ir::FunctionFlavor::Async,
            has_rest: false,
            params: vec![],
            body: vec![],
        });
        assert!(source.contains("async"), "{source}");
        let expr = Expr::Class {
            sendable_name: None,
            sendable_fields: vec![],
            heritage: None,
            constructor: ir::ClassFunction {
                literal_length: None,
                flavor: ir::FunctionFlavor::Async,
                has_rest: false,
                params: vec![],
                body: vec![],
            },
            methods: vec![],
        };
        assert!(emit(&function(vec![Stmt::Return(Some(expr))])).is_err());
    }

    #[test]
    fn preserves_operator_tree_and_parentheses() {
        let source = returns(Expr::binary(
            "*",
            Expr::binary("+", Expr::name("a"), Expr::name("b")),
            Expr::binary("-", Expr::name("b"), Expr::name("c")),
        ));
        assert!(source.contains("(a + b) * (b - c)"), "{source}");
        let source = returns(Expr::binary(
            "-",
            Expr::name("a"),
            Expr::binary("-", Expr::name("b"), Expr::name("c")),
        ));
        assert!(source.contains("a - (b - c)"), "{source}");
        let source = returns(Expr::binary(
            "**",
            Expr::unary("-", Expr::name("a")),
            Expr::Number(2.0),
        ));
        assert!(source.contains("(-a) ** 2"), "{source}");
        let source = returns(Expr::binary(
            "??",
            Expr::name("a"),
            Expr::binary("||", Expr::name("b"), Expr::name("c")),
        ));
        assert!(source.contains("a ?? (b || c)"), "{source}");
    }

    #[test]
    fn escaped_strings_round_trip_in_ast() {
        let value = "quote\" slash\\ newline\n nul\0 emoji😀 separators\u{2028}\u{2029}";
        let source = returns(Expr::String(value.into()));
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &source, SourceType::mjs()).parse();
        let Statement::FunctionDeclaration(function) = &parsed.program.body[0] else {
            panic!("function expected")
        };
        let Statement::ReturnStatement(statement) = &function.body.as_ref().unwrap().statements[0]
        else {
            panic!("return expected")
        };
        let Expression::StringLiteral(string) = statement.argument.as_ref().unwrap() else {
            panic!("string expected")
        };
        assert_eq!(string.value.as_str(), value);
        assert_eq!(function.params.items.len(), 3);
        assert!(function.this_param.is_none());
        assert_eq!(function.body.as_ref().unwrap().directives.len(), 1);
    }

    #[test]
    fn receiver_and_side_effecting_property_stay_in_call_ast() {
        let receiver = Expr::call(Expr::name("makeReceiver"), vec![]);
        let source = returns(Expr::call(
            Expr::property(receiver, Expr::String("method-with-dash".into())),
            vec![Expr::call(Expr::name("effect"), vec![])],
        ));
        assert_eq!(source.matches("makeReceiver()").count(), 1, "{source}");
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &source, SourceType::mjs()).parse();
        let Statement::FunctionDeclaration(function) = &parsed.program.body[0] else {
            panic!("function expected")
        };
        let Statement::ReturnStatement(statement) = &function.body.as_ref().unwrap().statements[0]
        else {
            panic!("return expected")
        };
        let Expression::CallExpression(call) = statement.argument.as_ref().unwrap() else {
            panic!("call expected")
        };
        let Expression::ComputedMemberExpression(member) = &call.callee else {
            panic!("member callee retains receiver")
        };
        assert!(matches!(member.object, Expression::CallExpression(_)));
        assert!(matches!(call.arguments[0], Argument::CallExpression(_)));
    }

    #[test]
    fn all_statement_forms_and_control_flow_validate() {
        use ir::Statement as S;
        let source = emit(&function(vec![
            Stmt::Let {
                name: "state".into(),
                value: Some(Expr::Number(0.0)),
            },
            Stmt::Let {
                name: "result".into(),
                value: None,
            },
            Stmt::While {
                condition: Expr::Bool(true),
                body: vec![
                    S::synthetic(Stmt::Switch {
                        value: Expr::name("state"),
                        cases: vec![
                            (
                                0.0,
                                vec![
                                    S::synthetic(Stmt::Assign {
                                        target: Expr::name("state"),
                                        value: Expr::Number(1.0),
                                    }),
                                    S::synthetic(Stmt::Continue),
                                ],
                            ),
                            (1.0, vec![S::synthetic(Stmt::Break)]),
                        ],
                    }),
                    S::synthetic(Stmt::If {
                        condition: Expr::name("a"),
                        then_body: vec![S::synthetic(Stmt::Throw(Expr::String("failed".into())))],
                        else_body: vec![S::synthetic(Stmt::Break)],
                    }),
                ],
            },
            Stmt::Expr(Expr::Update {
                op: "++".into(),
                value: Box::new(Expr::name("state")),
            }),
            Stmt::Assign {
                target: Expr::property(Expr::name("a"), Expr::String("x".into())),
                value: Expr::This,
            },
            Stmt::Return(None),
        ]))
        .unwrap();
        assert!(source.contains("switch (state)"), "{source}");
        assert!(source.contains("case 0:"), "{source}");
        assert!(source.contains("continue;"), "{source}");
        assert!(source.contains("++state"), "{source}");
    }

    #[test]
    fn object_array_new_and_nonfinite_numbers_are_safe_nodes() {
        let source = returns(Expr::Object(vec![(
            "__proto__".into(),
            Expr::Array(vec![
                Expr::Undefined,
                Expr::Null,
                Expr::Bool(false),
                Expr::Number(-0.0),
                Expr::Number(f64::NAN),
                Expr::Number(f64::INFINITY),
                Expr::Number(f64::NEG_INFINITY),
                Expr::New {
                    callee: Box::new(Expr::name("a")),
                    args: vec![Expr::This],
                },
            ]),
        )]));
        assert!(source.contains("[\"__proto__\"]:"), "{source}");
        assert!(source.contains("void 0"), "{source}");
        assert!(source.contains("-0"), "{source}");
        assert!(source.contains("0 / 0"), "{source}");
        assert!(source.contains("1 / 0"), "{source}");
        assert!(
            !source.contains("NaN") && !source.contains("Infinity"),
            "{source}"
        );
    }

    #[test]
    fn rejects_invalid_ir_instead_of_source_injection() {
        for name in ["", "this", "a-b", "x); evil(); (", "for", "😀"] {
            assert!(
                emit(&function(vec![Stmt::Return(Some(Expr::name(name)))])).is_err(),
                "{name:?}"
            );
        }
        assert!(
            emit(&function(vec![Stmt::Assign {
                target: Expr::Number(3.0),
                value: Expr::Null
            }]))
            .is_err()
        );
        assert!(
            emit(&function(vec![Stmt::Expr(Expr::Update {
                op: "++".into(),
                value: Box::new(Expr::Null)
            })]))
            .is_err()
        );
        assert!(
            emit(&function(vec![Stmt::Expr(Expr::unary(
                "unknown",
                Expr::Null
            ))]))
            .is_err()
        );
        assert!(
            emit(&function(vec![Stmt::Return(Some(Expr::binary(
                "unknown",
                Expr::Null,
                Expr::Null
            )))]))
            .is_err()
        );
        let mut duplicate = function(vec![]);
        duplicate.params = vec!["x".into(), "x".into()];
        assert!(emit(&duplicate).is_err());
        let mut hidden_this = function(vec![]);
        hidden_this.params = vec!["this".into()];
        assert!(emit(&hidden_this).is_err());
        let mut bad_name = function(vec![]);
        bad_name.name = "a-b".into();
        assert!(emit(&bad_name).is_err());
    }

    #[test]
    fn validation_includes_semantic_early_errors() {
        assert!(validate("function f() { let x; let x; }").is_err());
        assert!(validate("function f() { break; }").is_err());
        assert!(validate("function f() { continue; }").is_err());
        assert!(validate("function f( { ").is_err());
        assert!(validate("function f() { return unknownGlobal; }").is_ok());
    }
}
