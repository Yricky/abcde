//! Optimizers may reuse the incoming receiver register for a local after
//! the last use of this. Keep the original receiver immutable and seed a
//! per-call local. The bytecode graphs and lexical facts stay unchanged.
use crate::{
    abc::{Code, Method},
    classes::Role,
    flow::writes_register,
    ir::{
        Expr, Statement,
        visit::{self, VisitorMut},
    },
    isa::Instruction,
};

pub(super) const LOCAL: &str = "__abc_receiver";

pub(super) fn reused_by_local(
    method: &Method,
    code: &Code,
    ins: &[Instruction],
    role: Role,
) -> bool {
    // Derived constructors bind their receiver through native super. Arrow
    // receivers belong to another scope. Neither is a free local register.
    matches!(
        role,
        Role::Function | Role::Ordinary | Role::Method | Role::InstalledMethod(_)
    ) && matches!(method.function_kind(), 0 | 1 | 4)
        && ins
            .iter()
            .any(|i| writes_register(i, i64::from(code.num_vregs) + 2))
        && !ins.iter().any(|i| {
            let op = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            op.starts_with("ldthis") || op.starts_with("stthis") || op.contains("super")
        })
}

pub(super) fn rewrite(body: &mut [Statement]) {
    struct Current;
    impl<'ir> VisitorMut<'ir> for Current {
        fn visit_expr(&mut self, expr: &mut Expr) {
            if matches!(expr, Expr::This) {
                *expr = Expr::name(LOCAL);
            } else {
                visit::walk_expr_mut(self, expr);
            }
        }
        fn visit_function(&mut self, _: &mut [String], _: &mut [Statement]) {}
    }
    Current.visit_body(body);
}
