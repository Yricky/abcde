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
use anyhow::{Result, ensure};
use std::borrow::Cow;

pub(super) const LOCAL: &str = "__abc_receiver";

/// Called only for the verified ESM func_main_0, never a standalone
/// method, CommonJS wrapper or child arrow. EcmaVM::CommonInvokeEcmaEntrypoint
/// and JSFunction::GetArgsData supply undefined for this and new.target.
/// Preserve PCs and lexical slots when the compiler captures them at entry.
/// An optimized receiver register reused as a local must keep later writes.
pub(super) fn module_entry<'a>(
    code: &Code,
    raw: &'a [Instruction],
) -> Result<Cow<'a, [Instruction]>> {
    ensure!(
        code.num_args == 3 && code.num_vregs <= 65533,
        "invalid module frame"
    );
    let target = i64::from(code.num_vregs) + 1;
    let receiver = target + 1;
    let mut ins = Cow::Borrowed(raw);
    let mut end = 0;
    if raw.first().is_some_and(|i| {
        matches!(
            i.name.as_str(),
            "newlexenv" | "newlexenvwithname" | "wide.newlexenv" | "wide.newlexenvwithname"
        )
    }) {
        let mut p = 1;
        while let Some(copy) = raw.get(p)
            && copy.name == "mov"
            && (0..i64::from(code.num_vregs)).contains(&copy.operand(0)?)
            && (target - 1..=target).contains(&copy.operand(1)?)
        {
            p += 1;
        }
        for register in [target, receiver] {
            if let [load, store, ..] = &raw[p..]
                && load.name == "lda"
                && load.operand(0)? == register
                && matches!(store.name.as_str(), "stlexvar" | "wide.stlexvar")
                && store.operand(0)? == 0
            {
                let op = &mut ins.to_mut()[p];
                op.name = "ldundefined".into();
                op.operands.clear();
                p += 2;
                end = p;
            }
        }
    }
    if end > 0 {
        // A back edge into the prologue could supply an overwritten this
        // register or bypass the environment allocation.
        let last = raw[end - 1].offset;
        for branch in raw.iter().filter(|i| crate::cfg::is_jump(&i.name)) {
            ensure!(
                crate::cfg::jump_target(branch)? > last,
                "branch into module captures"
            );
        }
        ensure!(
            code.tries
                .iter()
                .flat_map(|t| &t.catches)
                .all(|c| c.handler_pc > last),
            "handler enters module captures"
        );
    }
    let receiver_reused = raw.iter().any(|i| writes_register(i, receiver));
    super::check_hidden(code, &ins, super::Hidden::Module { receiver_reused })?;
    Ok(ins)
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{abc::Abc, isa::Isa};

    #[test]
    fn only_entry_captures_can_read_the_implicit_new_target() {
        let abc =
            Abc::parse(include_bytes!("../../tests/fixtures/module-receiver/o2.abc").to_vec())
                .unwrap();
        let code = abc
            .module_entry("&module_receiver&1")
            .unwrap()
            .code
            .as_ref()
            .unwrap();
        let mut ins = code.decode(&Isa::load().unwrap()).unwrap();
        assert_eq!(ins[1].name, "lda");
        ins[1].operands[0].value = i64::from(code.num_vregs) + 1;
        let normalized = module_entry(code, &ins).unwrap();
        assert_eq!(normalized[1].name, "ldundefined");
        assert_eq!(normalized[1].offset, ins[1].offset);
        assert!(super::super::check_arrow(code, &ins).is_err());
        ins[1].operands[0].value = i64::from(code.num_vregs);
        assert!(module_entry(code, &ins).is_err());
        ins[1].operands[0].value = i64::from(code.num_vregs) + 2;
        let target = ins[1].offset;
        let branch = &mut ins[3];
        branch.name = "jmp".into();
        branch.operands.last_mut().unwrap().value = i64::from(target) - i64::from(branch.offset);
        assert!(
            format!("{:#}", module_entry(code, &ins).unwrap_err())
                .contains("branch into module captures")
        );
    }
}
