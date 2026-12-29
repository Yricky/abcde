//! Structural traversal in source order. This is not a control-flow walk.
//! Override visit_function to limit a pass to the current scope. Heritage
//! expressions are visited in the enclosing scope, before class members.
use super::{Expr, Statement, Stmt};

// Generate both walks from the same exhaustive matches. The child helpers
// visit only immediate expressions evaluated in the current function.
macro_rules! visitor {
    ($trait:ident, $stmt:ident, $expr:ident, $children:ident, $($mut:tt)?) => {
        pub trait $trait<'ir> {
            fn visit_body(&mut self, body: &'ir $($mut)? [Statement]) {
                for statement in body {
                    self.visit_statement(statement);
                }
            }

            fn visit_statement(&mut self, statement: &'ir $($mut)? Statement) {
                $stmt(self, statement);
            }

            fn visit_expr(&mut self, expr: &'ir $($mut)? Expr) {
                $expr(self, expr);
            }

            /// Carries the final rest binding through nested scopes.
            /// Visitors concerned only with scoping may keep overriding visit_function.
            fn visit_callable(&mut self, params: &'ir $($mut)? [String], _has_rest: bool, body: &'ir $($mut)? [Statement]) {
                self.visit_function(params, body);
            }

            fn visit_function(&mut self, _params: &'ir $($mut)? [String], body: &'ir $($mut)? [Statement]) {
                self.visit_body(body);
            }
        }

        pub fn $stmt<'ir, V: $trait<'ir> + ?Sized>(v: &mut V, s: &'ir $($mut)? Statement) {
            match & $($mut)? s.kind {
                Stmt::Let { value: Some(e), .. } | Stmt::Return(Some(e))
                | Stmt::Expr(e) | Stmt::Throw(e) => v.visit_expr(e),
                Stmt::Assign { target, value } => {
                    v.visit_expr(target);
                    v.visit_expr(value);
                }
                Stmt::Destructure {targets, iterable} => {
                    for target in targets { v.visit_expr(target); }
                    v.visit_expr(iterable);
                }
                Stmt::If { condition, then_body, else_body } => {
                    v.visit_expr(condition);
                    v.visit_body(then_body);
                    v.visit_body(else_body);
                }
                Stmt::Try { body, catch, finally } => {
                    v.visit_body(body);
                    if let Some(c) = catch {
                        v.visit_body(& $($mut)? c.body);
                    }
                    v.visit_body(finally);
                }
                Stmt::ForOf { iterable: condition, body, .. } | Stmt::ForIn { object: condition, body, .. } | Stmt::While { condition, body } => {
                    v.visit_expr(condition);
                    v.visit_body(body);
                }
                Stmt::Switch { value, cases } => {
                    v.visit_expr(value);
                    for (_, body) in cases {
                        v.visit_body(body);
                    }
                }
                Stmt::Let { value: None, .. } | Stmt::Return(None)
                | Stmt::Break | Stmt::Continue => {}
            }
        }

        pub fn $expr<'ir, V: $trait<'ir> + ?Sized>(v: &mut V, e: &'ir $($mut)? Expr) {
            match e {
                Expr::Closure { params, has_rest, body, .. } | Expr::Method { params, has_rest, body, .. } =>
                    v.visit_callable(params, *has_rest, body),
                Expr::Class { heritage, constructor, methods, .. } => {
                    if let Some(base) = heritage { v.visit_expr(base); }
                    v.visit_callable(& $($mut)? constructor.params, constructor.has_rest, & $($mut)? constructor.body);
                    for m in methods {
                        v.visit_callable(& $($mut)? m.function.params, m.function.has_rest, & $($mut)? m.function.body);
                    }
                }
                _ => $children(e, &mut |child| v.visit_expr(child)),
            }
        }

        pub fn $children<'ir>(e: &'ir $($mut)? Expr, visit: &mut impl FnMut(&'ir $($mut)? Expr)) {
            match e {
                Expr::FunctionObject { value:v,.. } | Expr::SpreadArray(v) | Expr::SuperSpread(v) | Expr::Await(v) | Expr::DynamicImport(v) | Expr::Unary { value: v, .. }
                | Expr::Update { value: v, .. } => visit(v),
                Expr::Binary { left, right, .. } => { visit(left); visit(right); }
                Expr::Conditional { condition, consequent, alternate } => {
                    visit(condition);
                    visit(consequent);
                    visit(alternate);
                }
                Expr::Property { object, key } | Expr::DeleteProperty { object, key } => { visit(object); visit(key); }
                Expr::SuperProperty {home, key, receiver} => {visit(home);visit(key);visit(receiver);}
                Expr::DefineDataProperty { object, key, value, .. } => {
                    visit(object);
                    visit(key);
                    visit(value);
                }
                Expr::Call { callee, args } | Expr::New { callee, args } => {
                    visit(callee);
                    for arg in args { visit(arg); }
                }
                Expr::Apply {callee,receiver,arguments} => {
                    visit(callee);
                    visit(receiver);
                    visit(arguments);
                }
                Expr::ConstructWithArray {callee,arguments} => {
                    visit(callee);
                    visit(arguments);
                }
                Expr::CallWithReceiver { callee, receiver, args } => {
                    visit(callee);
                    visit(receiver);
                    for arg in args { visit(arg); }
                }
                Expr::Class { heritage: Some(base), .. } => visit(base),
                Expr::AppendSpread {array, iterable} => { visit(array); visit(iterable); }
                Expr::ArrayWithSpread { prefix, iterable } => {
                    for value in prefix { visit(value); }
                    visit(iterable);
                }
                Expr::Array(values) => { for value in values { visit(value); } }
                Expr::Object(values) => { for (_, value) in values { visit(value); } }
                Expr::Class { heritage: None, .. } | Expr::Closure { .. } | Expr::Method { .. }
                | Expr::Name(_) | Expr::LazyImportRead { .. } | Expr::This | Expr::GlobalObject | Expr::Super
                | Expr::NewTarget | Expr::SuperForwardAllArgs | Expr::Undefined | Expr::Null
                | Expr::Bool(_) | Expr::Number(_) | Expr::BigInt(_) | Expr::String(_) => {}
            }
        }
    };
}
visitor!(Visitor, walk_statement, walk_expr, children,);
visitor!(
    VisitorMut,
    walk_statement_mut,
    walk_expr_mut,
    children_mut,
    mut
);
