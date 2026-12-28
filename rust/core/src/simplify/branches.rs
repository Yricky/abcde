//! Short-circuit tests whose paths share a branch body. Lowering may copy a
//! branch-free tail to preserve a forward CFG. Recombine it only when its IR,
//! lexical scope and bytecode origins still agree after local simplification.
use super::expression_size;
use crate::ir::{Expr, Statement, Stmt, visit::Visitor};

fn same_tail(left: &[Statement], right: &[Statement]) -> bool {
    if left != right {
        return false;
    }
    // Derived PartialEq for f64 equates +0 with -0. Keep distinct arms when
    // either sign could be observable, including in nested functions.
    #[derive(Default)]
    struct SignedZero(bool);
    impl<'ir> Visitor<'ir> for SignedZero {
        fn visit_expr(&mut self, e: &'ir Expr) {
            if matches!(e, Expr::Number(n) if n.to_bits() == (-0.0_f64).to_bits()) {
                self.0 = true;
            }
            crate::ir::visit::walk_expr(self, e);
        }
    }
    let mut check = SignedZero::default();
    check.visit_body(left);
    check.visit_body(right);
    !check.0
}

fn negate(e: Expr) -> Expr {
    match e {
        Expr::Unary { op, value } if op == "!" => *value,
        Expr::Binary { op, left, right } if matches!(op.as_str(), "==" | "!=" | "===" | "!==") => {
            Expr::Binary {
                op: match op.as_str() {
                    "==" => "!=",
                    "!=" => "==",
                    "===" => "!==",
                    _ => "===",
                }
                .into(),
                left,
                right,
            }
        }
        other => Expr::unary("!", other),
    }
}

/// Only called in a condition context, where removing a double negation or
/// replacing an empty nested block does not change the value of an expression.
pub(super) fn combine(s: &mut Statement) {
    let Stmt::If {
        condition,
        then_body,
        else_body,
    } = &mut s.kind
    else {
        return;
    };
    if matches!(condition,Expr::Unary {op,..} if op=="!") {
        let Expr::Unary { value, .. } = std::mem::replace(condition, Expr::Undefined) else {
            unreachable!()
        };
        *condition = negate(*value);
    }
    // Either arm may be the nested test. No declarations or effects may occur
    // before it; only the condition itself can move to the short-circuit RHS.
    for nested_then in [false, true] {
        let (nested, other) = if nested_then {
            (&mut *then_body, &mut *else_body)
        } else {
            (&mut *else_body, &mut *then_body)
        };
        let [inner] = nested.as_mut_slice() else {
            continue;
        };
        let Stmt::If {
            condition: rhs,
            then_body: yes,
            else_body: no,
        } = &mut inner.kind
        else {
            continue;
        };
        if s.owner_method != inner.owner_method
            || expression_size(condition) + expression_size(rhs) > 64
        {
            continue;
        }
        let shared_yes = same_tail(yes, other);
        if !shared_yes && !same_tail(no, other) {
            continue;
        }
        // X ? (Y ? A : B) : B  ->  X && Y ? A : B
        // X ? A : (Y ? A : B)  ->  X || Y ? A : B
        let mut right = std::mem::replace(rhs, Expr::Undefined);
        if nested_then == shared_yes {
            right = negate(right);
        }
        *condition = Expr::binary(
            if nested_then { "&&" } else { "||" },
            std::mem::replace(condition, Expr::Undefined),
            right,
        );
        let remaining = if shared_yes {
            std::mem::take(no)
        } else {
            std::mem::take(yes)
        };
        s.offsets.append(&mut inner.offsets);
        *nested = remaining;
        return;
    }
}

/// Turn an if/else assigning one local into a conditional value. Resolve only
/// initialized, unshadowed VM locals: assignment resolves the LHS before the
/// test, and a failed test or arm must leave the previous value untouched.
pub(super) fn conditional_assignment(s: &mut Statement, eligible: &super::Names) {
    let Stmt::If {
        condition,
        then_body,
        else_body,
    } = &mut s.kind
    else {
        return;
    };
    let ([yes], [no]) = (then_body.as_mut_slice(), else_body.as_mut_slice()) else {
        return;
    };
    let (
        Stmt::Assign {
            target: Expr::Name(a),
            value: left,
        },
        Stmt::Assign {
            target: Expr::Name(b),
            value: right,
        },
    ) = (&mut yes.kind, &mut no.kind)
    else {
        return;
    };
    if a != b
        || !eligible.contains(a)
        || yes.owner_method != s.owner_method
        || no.owner_method != s.owner_method
        || super::named_definition(left)
        || super::named_definition(right)
        || super::has_update(condition)
        || super::has_update(left)
        || super::has_update(right)
        || expression_size(condition) + expression_size(left) + expression_size(right) >= 64
    {
        return;
    }
    // Preserve the binding chosen for anonymous functions and classes.
    // FunctionObject carries its own descriptor and is safe in either arm.
    let mut test = std::mem::replace(condition, Expr::Undefined);
    let mut consequent = std::mem::replace(left, Expr::Undefined);
    let mut alternate = std::mem::replace(right, Expr::Undefined);
    if matches!(&test, Expr::Unary {op,..} if op == "!") {
        test = negate(test);
        std::mem::swap(&mut consequent, &mut alternate);
    }
    s.offsets.append(&mut yes.offsets);
    s.offsets.append(&mut no.offsets);
    s.kind = Stmt::Assign {
        target: Expr::name(std::mem::take(a)),
        value: Expr::Conditional {
            condition: Box::new(test),
            consequent: Box::new(consequent),
            alternate: Box::new(alternate),
        },
    };
}

/// A crossing join can become an ordinary if after short-circuit folding.
/// Remove a marker only when the adjacent producer and consumer account
/// for every reference, including reads in nested functions. Direct eval
/// has already been excluded by the enclosing scope pass.
pub(super) fn remove_join_markers(body: &mut Vec<Statement>) {
    use std::collections::{BTreeMap, BTreeSet};

    #[derive(Default)]
    struct Counts(BTreeMap<String, usize>);
    impl<'ir> Visitor<'ir> for Counts {
        fn visit_expr(&mut self, e: &'ir Expr) {
            if let Expr::Name(n) = e
                && n.starts_with("__abc_join_")
            {
                *self.0.entry(n.clone()).or_default() += 1;
            }
            crate::ir::visit::walk_expr(self, e);
        }
    }
    fn simplify(body: &mut Vec<Statement>, counts: &Counts) {
        let mut out: Vec<Statement> = Vec::with_capacity(body.len());
        let mut declarations = BTreeMap::new();
        let mut removed = BTreeSet::new();
        for mut s in body.drain(..) {
            super::bodies(&mut s.kind, &mut |inner| simplify(inner, counts));
            if let Stmt::Let {
                name,
                value: Some(Expr::Bool(false)),
            } = &s.kind
                && counts.0.get(name) == Some(&2)
            {
                declarations.insert(name.clone(), out.len());
            }
            if let Stmt::If {
                condition: Expr::Name(name),
                ..
            } = &s.kind
                && let Some(&decl) = declarations.get(name)
                && let Some(prev) = out.last()
                && let Stmt::If {
                    then_body,
                    else_body,
                    ..
                } = &prev.kind
                && else_body.is_empty()
                && let [set] = then_body.as_slice()
                && matches!(&set.kind, Stmt::Assign {target: Expr::Name(n), value: Expr::Bool(true)} if n == name)
                && [out[decl].owner_method, prev.owner_method, set.owner_method]
                    .into_iter()
                    .all(|owner| owner == s.owner_method)
            {
                removed.insert(decl);
                let mut prev = out.pop().unwrap();
                let Stmt::If {
                    condition,
                    mut then_body,
                    ..
                } = prev.kind
                else {
                    unreachable!()
                };
                let Stmt::If {
                    condition: test, ..
                } = &mut s.kind
                else {
                    unreachable!()
                };
                *test = condition;
                let mut offsets = std::mem::take(&mut out[decl].offsets);
                offsets.append(&mut prev.offsets);
                offsets.append(&mut then_body[0].offsets);
                offsets.append(&mut s.offsets);
                s.offsets = offsets;
                combine(&mut s);
            }
            out.push(s);
        }
        *body = out
            .into_iter()
            .enumerate()
            .filter_map(|(i, s)| (!removed.contains(&i)).then_some(s))
            .collect();
    }
    let mut counts = Counts::default();
    counts.visit_body(body);
    if !counts.0.is_empty() {
        simplify(body, &counts);
    }
}
