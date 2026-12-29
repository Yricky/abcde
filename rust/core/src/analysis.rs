//! Borrowed, deterministic index over a single IR snapshot. IDs are preorder
//! positions within this index, never bytecode offsets or cross-revision IDs.
//! The borrow prevents editing the tree underneath an index. Rebuild after edits.
pub mod control;
pub mod dataflow;
pub mod values;

use crate::ir::{
    Expr, Function, Import, Statement, Stmt,
    visit::{self, Visitor},
};
use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct FunctionId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct StatementId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct ExprId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct BindingId(pub usize);

#[derive(Debug, Serialize)]
pub struct FunctionInfo<'ir> {
    #[serde(skip)]
    pub body: &'ir [Statement],
    pub parent: Option<FunctionId>,
    pub enclosing_expression: Option<ExprId>,
}

#[derive(Debug, Serialize)]
pub struct StatementInfo<'ir> {
    pub function: FunctionId,
    pub owner_method: Option<u32>,
    pub offsets: &'ir [u32],
    /// IR `Stmt` variant tag (same spelling as serialized `kind` tags).
    pub kind: &'static str,
    #[serde(skip)]
    pub node: &'ir Statement,
}

#[derive(Debug, Serialize)]
pub struct ExpressionInfo<'ir> {
    pub statement: StatementId,
    pub parent: Option<ExprId>,
    /// Slot role within the enclosing statement (`target`, `value`, `condition`,
    /// `iterable`, ...) when `parent` is `None`, or operand role (`callee`,
    /// `receiver`, `argument`, `object`, `key`, ...) otherwise.
    pub role: &'static str,
    /// IR `Expr` variant tag (same spelling as serialized `Expr` tags).
    pub kind: &'static str,
    #[serde(skip)]
    pub node: &'ir Expr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum BindingKind {
    Import,
    Parameter,
    RestParameter,
    Catch,
    Iteration,
    ClassName,
    Local,
    /// Shared binding requirements of an explicitly selected context.
    OuterLexical,
    OuterReadiness,
    OuterModule,
}

#[derive(Debug, Serialize)]
pub struct Binding<'ir> {
    pub name: &'ir str,
    pub kind: BindingKind,
    pub function: FunctionId,
    pub declaration: Option<StatementId>,
    pub captured: bool,
    /// Index in the supplied imports slice, distinct from the request index
    /// and from the original ABC slot recorded in BindingOrigin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_index: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Access {
    Read,
    Write,
    ReadWrite,
    /// Property operation only. No value is read from the property.
    Delete,
}

#[derive(Debug, Serialize)]
pub struct Reference<'ir> {
    pub expression: ExprId,
    pub name: &'ir str,
    /// None means external or unresolved, including implicit runtime names.
    pub binding: Option<BindingId>,
    pub access: Access,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum CallKind {
    Call,
    ExplicitReceiver,
    Construct,
}

/// Structural IR calls include generated helpers. No target or reachability
/// inference is implied. Arguments and callee are available through expression.
#[derive(Debug, Serialize)]
pub struct CallSite<'ir> {
    /// Present only when the recovered IR maps this expression to exactly
    /// one invocation PC. Synthetic helper calls have no such evidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invocation: Option<&'ir crate::lower::Invocation>,
    pub expression: ExprId,
    pub kind: CallKind,
    pub callee: ExprId,
    pub receiver: Option<ExprId>,
    pub arguments: Vec<ExprId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments_array: Option<ExprId>,
    /// The default constructor forwards the caller's complete argument
    /// list directly, including arguments beyond the formal parameter list.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub forwards_all_arguments: bool,
}

impl CallSite<'_> {
    /// No fixed arity is known for a spread or a forwarded argument list.
    pub fn argument_count(&self) -> Option<usize> {
        (self.arguments_array.is_none() && !self.forwards_all_arguments)
            .then_some(self.arguments.len())
    }
}

#[derive(Debug, Serialize)]
pub struct PropertyAccess {
    pub expression: ExprId,
    pub object: ExprId,
    pub key: ExprId,
    pub access: Access,
    /// Present only for a data descriptor definition. A normal assignment
    /// may invoke a setter and is represented by its enclosing statement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defined_value: Option<ExprId>,
}

#[derive(Default, Debug, Serialize)]
pub struct Index<'ir> {
    pub functions: Vec<FunctionInfo<'ir>>,
    pub statements: Vec<StatementInfo<'ir>>,
    pub expressions: Vec<ExpressionInfo<'ir>>,
    pub bindings: Vec<Binding<'ir>>,
    pub references: Vec<Reference<'ir>>,
    pub calls: Vec<CallSite<'ir>>,
    pub properties: Vec<PropertyAccess>,
}

impl<'ir> Index<'ir> {
    pub fn function(function: &'ir Function, imports: &'ir [Import]) -> Result<Self> {
        Self::build(
            &function.body,
            Some((&function.params, function.has_rest)),
            imports,
            true,
            None,
        )
    }

    /// Index a recovered method together with its original call instructions.
    pub fn method(lowered: &'ir crate::lower::Lowered) -> Result<Self> {
        Ok(Self::function(&lowered.function, &lowered.imports)?.with_invocations(lowered))
    }

    pub fn module(module: &'ir crate::module::RecoveredModule) -> Result<Self> {
        let params = module
            .metadata
            .commonjs
            .as_ref()
            .map(|_| (module.lowered.function.params.as_slice(), false));
        Ok(
            Self::build(module.body(), params, &module.lowered.imports, true, None)?
                .with_invocations(&module.lowered),
        )
    }

    fn with_invocations(mut self, lowered: &'ir crate::lower::Lowered) -> Self {
        for call in &mut self.calls {
            let expr = &self.expressions[call.expression.0];
            let stmt = &self.statements[expr.statement.0];
            if expr.parent.is_none()
                && let Some(owner) = stmt.owner_method
            {
                let mut matched = stmt
                    .offsets
                    .iter()
                    .filter_map(|&pc| lowered.invocations.get(&(owner, pc)));
                if let Some(first) = matched.next()
                    && matched.next().is_none()
                {
                    call.invocation = Some(first);
                }
            }
        }
        self
    }

    /// Resolve required outer bindings without inventing local definitions.
    pub fn template(template: &'ir crate::context::ContextTemplate) -> Result<Self> {
        let lowered = &template.lowered;
        Ok(Self::build(
            &lowered.function.body,
            Some((&lowered.function.params, lowered.function.has_rest)),
            &lowered.imports,
            true,
            Some(template),
        )?
        .with_invocations(lowered))
    }

    pub fn references_to(&self, id: BindingId) -> impl Iterator<Item = &Reference<'ir>> {
        self.references
            .iter()
            .filter(move |r| r.binding == Some(id))
    }

    pub(crate) fn scope(body: &'ir [Statement], params: &'ir [String]) -> Result<Self> {
        Self::build(body, Some((params, false)), &[], false, None)
    }

    fn build(
        body: &'ir [Statement],
        params: Option<(&'ir [String], bool)>,
        imports: &'ir [Import],
        descend: bool,
        template: Option<&'ir crate::context::ContextTemplate>,
    ) -> Result<Self> {
        let mut builder = Builder {
            descend,
            ..Builder::default()
        };
        builder.index.functions.push(FunctionInfo {
            body,
            parent: None,
            enclosing_expression: None,
        });
        builder.begin_scope();
        for (n, import) in imports.iter().enumerate() {
            builder.declare(&import.local, BindingKind::Import, None);
            builder.index.bindings.last_mut().unwrap().import_index = Some(n);
        }
        if let Some(template) = template {
            // A nested closure and its parent can require the same slot.
            let mut outer = BTreeMap::new();
            for slot in &template.required_lexical {
                outer.insert(&slot.binding, BindingKind::OuterLexical);
                if let Some(flag) = &slot.initialized_binding {
                    outer.insert(flag, BindingKind::OuterReadiness);
                }
            }
            for slot in &template.required_module {
                outer.insert(&slot.binding, BindingKind::OuterModule);
            }
            for (name, kind) in outer {
                builder.declare(name, kind, None);
            }
        }
        if let Some((params, has_rest)) = params {
            builder.begin_scope();
            builder.parameters(params, has_rest);
        }
        builder.visit_body(body);
        if let Some(name) = builder.duplicate {
            anyhow::bail!("duplicate binding {name:?} in one scope");
        }
        Ok(builder.index)
    }
}

struct Builder<'ir> {
    index: Index<'ir>,
    descend: bool,
    scopes: Vec<BTreeMap<&'ir str, BindingId>>,
    duplicate: Option<&'ir str>,
    function: usize,
    statement: usize,
    parent: Option<ExprId>,
    role: &'static str,
}

impl<'ir> Default for Builder<'ir> {
    fn default() -> Self {
        Self {
            index: Index::default(),
            descend: false,
            scopes: Vec::new(),
            duplicate: None,
            function: 0,
            statement: 0,
            parent: None,
            role: "root",
        }
    }
}

impl<'ir> Builder<'ir> {
    fn begin_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
    }

    fn declare(&mut self, name: &'ir str, kind: BindingKind, declaration: Option<StatementId>) {
        let id = BindingId(self.index.bindings.len());
        if self.scopes.last_mut().unwrap().insert(name, id).is_some() {
            self.duplicate = Some(name);
        }
        self.index.bindings.push(Binding {
            name,
            kind,
            declaration,
            function: FunctionId(self.function),
            captured: false,
            import_index: None,
        });
    }

    fn parameters(&mut self, params: &'ir [String], has_rest: bool) {
        for (i, p) in params.iter().enumerate() {
            let kind = if has_rest && i + 1 == params.len() {
                BindingKind::RestParameter
            } else {
                BindingKind::Parameter
            };
            self.declare(p, kind, None);
        }
    }

    // Let bindings are visible (possibly in TDZ) throughout their block.
    fn predeclare(&mut self, body: &'ir [Statement]) {
        for s in body {
            if let Stmt::Let { name, .. } = &s.kind {
                self.declare(name, BindingKind::Local, None);
            }
        }
    }

    fn reference(&mut self, name: &'ir str, expression: ExprId, access: Access) {
        let binding = self
            .scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied());
        if let Some(id) = binding {
            let b = &mut self.index.bindings[id.0];
            b.captured |= b.function != FunctionId(self.function);
        }
        self.index.references.push(Reference {
            name,
            expression,
            binding,
            access,
        });
    }

    fn expr(&mut self, e: &'ir Expr, access: Access) -> ExprId {
        let id = ExprId(self.index.expressions.len());
        self.index.expressions.push(ExpressionInfo {
            statement: StatementId(self.statement),
            parent: self.parent,
            role: self.role,
            kind: e.kind_name(),
            node: e,
        });
        let parent = self.parent.replace(id);
        let role = std::mem::replace(&mut self.role, "child");
        match e {
            Expr::Class {
                sendable_name: Some(name),
                ..
            } => {
                // A named class expression owns an immutable inner name.
                // Do not resolve references in the body to a same-named import.
                self.begin_scope();
                self.declare(
                    name,
                    BindingKind::ClassName,
                    Some(StatementId(self.statement)),
                );
                visit::walk_expr(self, e);
                self.scopes.pop();
            }
            Expr::Name(name) => self.reference(name, id, access),
            Expr::LazyImportRead { binding } => self.reference(&binding.local, id, Access::Read),
            Expr::Update { value, .. } => {
                self.expr_role(value, Access::ReadWrite, "value");
            }
            Expr::Property { object, key }
            | Expr::DeleteProperty { object, key }
            | Expr::SuperProperty {
                home: object, key, ..
            }
            | Expr::DefineDataProperty { object, key, .. } => {
                let object = self.expr_role(object, Access::Read, "object");
                let key = self.expr_role(key, Access::Read, "key");
                if let Expr::SuperProperty { receiver, .. } = e {
                    self.expr_role(receiver, Access::Read, "receiver");
                }
                let (access, defined_value) = if let Expr::DefineDataProperty { value, .. } = e {
                    (
                        Access::Write,
                        Some(self.expr_role(value, Access::Read, "value")),
                    )
                } else if matches!(e, Expr::DeleteProperty { .. }) {
                    (Access::Delete, None)
                } else {
                    (access, None)
                };
                self.index.properties.push(PropertyAccess {
                    expression: id,
                    object,
                    key,
                    access,
                    defined_value,
                });
            }
            Expr::Call { callee, args }
            | Expr::New { callee, args }
            | Expr::CallWithReceiver { callee, args, .. } => {
                let callee = self.expr_role(callee, Access::Read, "callee");
                let (kind, receiver) = match e {
                    Expr::CallWithReceiver { receiver, .. } => (
                        CallKind::ExplicitReceiver,
                        Some(self.expr_role(receiver, Access::Read, "receiver")),
                    ),
                    Expr::New { .. } => (CallKind::Construct, None),
                    Expr::Call { callee, .. } if matches!(callee.as_ref(), Expr::Super) => {
                        (CallKind::Construct, None)
                    }
                    _ => (CallKind::Call, None),
                };
                let arguments = args
                    .iter()
                    .map(|arg| self.expr_role(arg, Access::Read, "argument"))
                    .collect();
                self.index.calls.push(CallSite {
                    invocation: None,
                    expression: id,
                    kind,
                    callee,
                    receiver,
                    arguments,
                    arguments_array: None,
                    forwards_all_arguments: false,
                });
            }
            Expr::SuperForwardAllArgs => {
                let callee = self.expr_role(&Expr::Super, Access::Read, "callee");
                self.index.calls.push(CallSite {
                    invocation: None,
                    expression: id,
                    kind: CallKind::Construct,
                    callee,
                    receiver: None,
                    arguments: vec![],
                    arguments_array: None,
                    forwards_all_arguments: true,
                });
            }
            Expr::Apply { arguments, .. }
            | Expr::ConstructWithArray { arguments, .. }
            | Expr::SuperSpread(arguments) => {
                let callee = match e {
                    Expr::Apply { callee, .. } | Expr::ConstructWithArray { callee, .. } => {
                        callee.as_ref()
                    }
                    _ => &Expr::Super,
                };
                let callee = self.expr_role(callee, Access::Read, "callee");
                let (kind, receiver) = if let Expr::Apply { receiver, .. } = e {
                    (
                        CallKind::ExplicitReceiver,
                        Some(self.expr_role(receiver, Access::Read, "receiver")),
                    )
                } else {
                    (CallKind::Construct, None)
                };
                let arguments_array = Some(self.expr_role(arguments, Access::Read, "arguments"));
                self.index.calls.push(CallSite {
                    invocation: None,
                    expression: id,
                    kind,
                    callee,
                    receiver,
                    arguments: vec![],
                    arguments_array,
                    forwards_all_arguments: false,
                });
            }
            _ => visit::walk_expr(self, e),
        }
        self.parent = parent;
        self.role = role;
        id
    }

    fn expr_role(&mut self, e: &'ir Expr, access: Access, role: &'static str) -> ExprId {
        let outer = self.role;
        self.role = role;
        let id = self.expr(e, access);
        self.role = outer;
        id
    }

    fn block(&mut self, body: &'ir [Statement]) {
        self.begin_scope();
        self.visit_body(body);
        self.scopes.pop();
    }
}

impl<'ir> Visitor<'ir> for Builder<'ir> {
    fn visit_expr(&mut self, e: &'ir Expr) {
        self.expr(e, Access::Read);
    }

    fn visit_callable(&mut self, params: &'ir [String], has_rest: bool, body: &'ir [Statement]) {
        if !self.descend {
            return;
        }
        let outer = self.function;
        self.function = self.index.functions.len();
        self.index.functions.push(FunctionInfo {
            body,
            parent: Some(FunctionId(outer)),
            enclosing_expression: self.parent,
        });
        self.begin_scope();
        self.parameters(params, has_rest);
        self.visit_body(body);
        self.scopes.pop();
        self.function = outer;
    }

    fn visit_body(&mut self, body: &'ir [Statement]) {
        self.predeclare(body);
        for s in body {
            self.visit_statement(s);
        }
    }

    fn visit_statement(&mut self, s: &'ir Statement) {
        let outer = self.statement;
        let parent = self.parent.take();
        let role = std::mem::replace(&mut self.role, "expression");
        self.statement = self.index.statements.len();
        self.index.statements.push(StatementInfo {
            function: FunctionId(self.function),
            owner_method: s.owner_method,
            offsets: &s.offsets,
            kind: s.kind.kind_name(),
            node: s,
        });
        if let Stmt::Let { name, .. } = &s.kind {
            let binding = self.scopes.last().unwrap()[name.as_str()];
            self.index.bindings[binding.0].declaration = Some(StatementId(self.statement));
        }
        match &s.kind {
            Stmt::Destructure { targets, iterable } => {
                for target in targets {
                    self.expr_role(target, Access::Write, "target");
                }
                self.expr_role(iterable, Access::Read, "iterable");
            }
            Stmt::Assign { target, value } => {
                self.expr_role(target, Access::Write, "target");
                self.expr_role(value, Access::Read, "value");
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                self.expr_role(condition, Access::Read, "condition");
                self.block(then_body);
                self.block(else_body);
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
                self.begin_scope();
                self.declare(
                    binding,
                    BindingKind::Iteration,
                    Some(StatementId(self.statement)),
                );
                self.expr_role(iterable, Access::Read, "iterable");
                self.block(body);
                self.scopes.pop();
            }
            Stmt::While { condition, body } => {
                self.expr_role(condition, Access::Read, "condition");
                self.block(body);
            }
            Stmt::Try {
                body,
                catch,
                finally,
            } => {
                self.block(body);
                if let Some(c) = catch {
                    self.begin_scope();
                    self.declare(
                        &c.binding,
                        BindingKind::Catch,
                        Some(StatementId(self.statement)),
                    );
                    self.visit_body(&c.body);
                    self.scopes.pop();
                }
                self.block(finally);
            }
            Stmt::Switch { value, cases } => {
                self.expr_role(value, Access::Read, "value");
                self.begin_scope();
                for (_, body) in cases {
                    self.predeclare(body);
                }
                for (_, body) in cases {
                    for statement in body {
                        self.visit_statement(statement);
                    }
                }
                self.scopes.pop();
            }
            _ => visit::walk_statement(self, s),
        }
        self.statement = outer;
        self.parent = parent;
        self.role = role;
    }
}

#[cfg(test)]
mod role_tests {
    use super::*;
    use crate::ir::{FunctionFlavor, Statement};

    #[test]
    fn expression_roles_and_kinds_distinguish_statement_slots_from_operands() {
        let function = Function {
            flavor: FunctionFlavor::Sync,
            name: "f".into(),
            params: vec!["arg0".into()],
            has_rest: false,
            body: vec![Statement::at(
                1,
                Stmt::Assign {
                    target: Expr::name("acc"),
                    value: Expr::call(Expr::name("callee"), vec![Expr::name("arg0")]),
                },
            )],
        };
        let index = Index::function(&function, &[]).unwrap();
        assert_eq!(index.statements.len(), 1);
        assert_eq!(index.statements[0].kind, "Assign");

        let exprs = &index.expressions;
        let root_assign_value = exprs
            .iter()
            .position(|e| e.parent.is_none() && e.role == "value")
            .expect("statement value root");
        let target = exprs
            .iter()
            .find(|e| e.parent.is_none() && e.role == "target")
            .expect("statement target root");
        assert_eq!(target.kind, "Name");
        assert!(matches!(target.node, Expr::Name(n) if n == "acc"));

        assert_eq!(exprs[root_assign_value].kind, "Call");
        let children: Vec<_> = exprs
            .iter()
            .filter(|e| e.parent == Some(ExprId(root_assign_value)))
            .map(|e| (e.role, e.kind))
            .collect();
        assert_eq!(children, vec![("callee", "Name"), ("argument", "Name")]);
    }
}
