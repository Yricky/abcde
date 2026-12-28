//! Plan on a borrowed scope snapshot, then consume the plan in the same
//! structural order. No analysis IDs survive a mutation or escape the pass.
use super::{Names, atom, bodies, discardable, expressions, fold, has_update, rewrite};
use crate::{
    analysis::{
        Access, Index,
        dataflow::{DefinitionKind, Tracking},
    },
    ir::{Expr, Statement, Stmt},
};
use anyhow::Result;
use std::collections::BTreeMap;

#[derive(Default)]
struct Plan {
    replacements: BTreeMap<String, Expr>,
    dead: bool,
    fold: bool,
    initialize: bool,
}

fn plan(
    body: &[Statement],
    params: &[String],
    eligible: &Names,
    atoms: &Names,
) -> Result<Vec<Plan>> {
    let index = Index::scope(body, params)?;
    let flow = index.dataflow()?;
    let mut plans: Vec<_> = (0..index.statements.len())
        .map(|_| Plan::default())
        .collect();
    // A parameter copy can be propagated across a branch only if it is
    // never reassigned, updated, captured or shadowed anywhere in this scope.
    let mut stable: Names = params
        .iter()
        .filter(|p| atoms.contains(*p))
        .cloned()
        .collect();
    for r in &index.references {
        if r.access != Access::Read {
            stable.remove(r.name);
        }
    }
    for definition in &flow.definitions {
        let Some(s) = definition.statement else {
            continue;
        };
        if definition.kind != DefinitionKind::Assignment || !flow.control.reachable[s.0] {
            continue;
        }
        let info = &index.bindings[definition.binding.0];
        if !eligible.contains(info.name) {
            continue;
        }
        plans[s.0].dead = definition.uses.is_empty();
        if let Some(use_id) = definition.uses.first() {
            let user = index.expressions[use_id.0].statement;
            // Multiple indexed reads may consume one private dense array.
            // The fold rechecks the exact ordered prefix and rejects any
            // additional references or a changed evaluation position.
            if definition.uses.len() > 1
                && !(matches!(
                    index.statements[user.0].node.kind,
                    Stmt::Assign {
                        target: Expr::Name(_),
                        value: Expr::ArrayWithSpread { .. } | Expr::AppendSpread { .. }
                    } | Stmt::Return(Some(
                        Expr::ArrayWithSpread { .. } | Expr::AppendSpread { .. }
                    ))
                ) && definition
                    .value
                    .is_some_and(|e| matches!(index.expressions[e.0].node, Expr::Array(_)))
                    && definition
                        .uses
                        .iter()
                        .all(|e| index.expressions[e.0].statement == user))
            {
                continue;
            }
            // A catch reading the previous value makes this an additional use.
            // Physical adjacency in the same body is checked again on rewrite.
            plans[s.0].fold = flow.control.edges[s.0].normal.as_slice() == [user]
                && !flow.liveness[user.0]
                    .exceptional_out
                    .contains(&definition.binding);
        }
    }
    for r in &index.references {
        let Some(b) = r.binding else {
            continue;
        };
        if r.access != Access::Read
            || !eligible.contains(r.name)
            || flow.tracking[b.0] != Tracking::Local
        {
            continue;
        }
        let s = index.expressions[r.expression.0].statement;
        if super::aggregate::candidate(&index.statements[s.0].node.kind) == Some(r.name)
            && flow.control.reachable[s.0]
            && !flow.liveness[s.0].exceptional_out.contains(&b)
        {
            plans[s.0].initialize = true;
        }
        let defs = &flow.reaching[r.expression.0];
        let Some(first) = defs.first() else {
            continue;
        };
        let Some(rhs) = flow.definitions[first.0].value else {
            continue;
        };
        let value = index.expressions[rhs.0].node;
        if !atom(value, &stable) {
            continue;
        }
        // Equality for floating-point constants must distinguish +0 and -0.
        if defs.iter().skip(1).all(|d| {
            flow.definitions[d.0].value.is_some_and(|id| {
                let other = index.expressions[id.0].node;
                match (value, other) {
                    (Expr::Number(a), Expr::Number(b)) => a.to_bits() == b.to_bits(),
                    _ => value == other,
                }
            })
        }) {
            plans[s.0]
                .replacements
                .entry(r.name.into())
                .or_insert_with(|| value.clone());
        }
    }
    Ok(plans)
}

pub(super) fn optimize(
    body: &mut Vec<Statement>,
    params: &[String],
    eligible: &Names,
    atoms: &Names,
) {
    let Ok(plans) = plan(body, params, eligible, atoms) else {
        return;
    };
    let mut it = plans.into_iter();
    apply(body, &mut it, eligible, atoms);
    debug_assert!(it.next().is_none());
}

fn apply(
    body: &mut Vec<Statement>,
    plans: &mut impl Iterator<Item = Plan>,
    eligible: &Names,
    atoms: &Names,
) {
    let mut local = Vec::with_capacity(body.len());
    for s in body.iter_mut() {
        let plan = plans.next().expect("one plan per original statement");
        if !plan.replacements.is_empty() {
            let mut update = false;
            expressions(&mut s.kind, &mut |e| update |= has_update(e));
            if !update {
                let bools = Names::new();
                let mut replace = |e: &mut Expr| rewrite(e, &plan.replacements, &bools);
                if let Stmt::Assign {
                    target: Expr::Name(_),
                    value,
                } = &mut s.kind
                {
                    replace(value);
                } else {
                    expressions(&mut s.kind, &mut replace);
                }
            }
        }
        if let Stmt::ForOf { binding, body, .. } | Stmt::ForIn { binding, body, .. } = &mut s.kind {
            let scoped = super::loop_atoms(binding, body, atoms);
            apply(body, plans, eligible, &scoped);
        } else {
            bodies(&mut s.kind, &mut |b| apply(b, plans, eligible, atoms));
        }
        local.push((plan.dead, plan.fold, plan.initialize));
    }
    let mut out = Vec::with_capacity(body.len());
    let mut offsets = Vec::new();
    let mut init = Vec::with_capacity(body.len());
    while let Some(mut s) = body.pop() {
        let (dead, _, initialize) = local.pop().unwrap();
        for _ in 0..64 {
            if !local.last().is_some_and(|(_, fold, _)| *fold)
                || !body
                    .last()
                    .is_some_and(|p| fold(p, &mut s, &Names::new(), eligible, atoms))
            {
                break;
            }
            body.pop();
            local.pop();
        }
        match &mut s.kind {
            Stmt::Assign {
                target: Expr::Name(name),
                value,
            } if eligible.contains(name) => {
                if matches!(value,Expr::Name(n) if n==name) || (dead && discardable(value, atoms)) {
                    offsets.extend(s.offsets);
                    continue;
                }
                if dead {
                    s.kind = Stmt::Expr(std::mem::replace(value, Expr::Undefined));
                }
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } if then_body.is_empty() => {
                if else_body.is_empty() {
                    if discardable(condition, atoms) {
                        offsets.extend(s.offsets);
                        continue;
                    }
                    s.kind = Stmt::Expr(condition.clone());
                } else {
                    *condition = Expr::unary("!", condition.clone());
                    std::mem::swap(then_body, else_body);
                }
            }
            _ => {}
        }
        s.offsets.append(&mut offsets);
        super::branches::combine(&mut s);
        super::branches::conditional_assignment(&mut s, eligible);
        out.push(s);
        init.push(initialize);
    }
    if let Some(last) = out.last_mut() {
        last.offsets.append(&mut offsets);
    }
    out.reverse();
    *body = super::aggregate::combine(out, init.into_iter().rev(), eligible);
}
