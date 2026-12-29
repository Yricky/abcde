//! Merge contiguous initialization of an uncaptured temporary. A normal Set
//! may call a prototype setter, so only a pre-existing own data slot can
//! absorb it. DefineOwnProperty can also append a new slot. Never move an
//! initializer past another effect or over an observable partial allocation.
use super::{Names, expression_size, has_update, named_definition, occurrences};
use crate::ir::{Expr, Statement, Stmt};

/// Reassemble the already-proven dense prefix when its only uses are
/// consecutive own reads by the very next array spread. Neither a second
/// iteration nor a duplicated getter can be introduced by this fold.
pub(super) fn spread_prefix(name: &str, value: &Expr, next: &mut Expr) -> bool {
    let mut next = next;
    while let Expr::AppendSpread { array, iterable } = next {
        if occurrences(iterable, name) != 0 {
            return false;
        }
        next = array;
    }
    let (Expr::Array(items), Expr::ArrayWithSpread { prefix, iterable }) = (value, next) else {
        return false;
    };
    if items.is_empty()
        || items.len() != prefix.len()
        || occurrences(iterable, name) != 0
        || has_update(value)
        || expression_size(value) + expression_size(iterable) > 128
        || !prefix.iter().enumerate().all(|(i, item)| {
            matches!(item,Expr::Property{object,key}
            if matches!(&**object,Expr::Name(n) if n==name) && **key==Expr::Number(i as f64))
        })
    {
        return false;
    }
    prefix.clone_from(items);
    true
}

pub(super) fn candidate(stmt: &Stmt) -> Option<&str> {
    let object = match stmt {
        Stmt::Return(Some(Expr::Name(name))) => return Some(name),
        Stmt::Expr(Expr::DefineDataProperty {
            object,
            enumerable: true,
            ..
        })
        | Stmt::Assign {
            target: Expr::Property { object, .. },
            ..
        } => object,
        _ => return None,
    };
    match object.as_ref() {
        Expr::Name(n) => Some(n),
        _ => None,
    }
}

fn scalar(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Null
            | Expr::Undefined
            | Expr::Number(_)
            | Expr::BigInt(_)
            | Expr::String(_)
            | Expr::Bool(_)
    )
}

fn absorb(previous: &mut Statement, store: &mut Statement, eligible: &Names) -> bool {
    let Stmt::Assign {
        target: Expr::Name(target),
        value: literal,
    } = &mut previous.kind
    else {
        return false;
    };
    if previous.owner_method != store.owner_method
        || candidate(&store.kind) != Some(target)
        || !eligible.contains(target)
        || !matches!(literal, Expr::Object(_) | Expr::Array(_))
    {
        return false;
    }
    let (key, value, define) = match &mut store.kind {
        Stmt::Expr(Expr::DefineDataProperty { key, value, .. }) => (&**key, value.as_mut(), true),
        Stmt::Assign {
            target: Expr::Property { key, .. },
            value,
        } => (&**key, value, false),
        _ => return false,
    };
    if named_definition(value)
        || has_update(value)
        || occurrences(value, target) != 0
        || expression_size(literal) + expression_size(value) > 128
    {
        return false;
    }
    match (literal, key) {
        (Expr::Array(items), Expr::Number(n)) if define && *n == items.len() as f64 => {
            // Array holes and the exotic length property need separate proofs.
            items.push(std::mem::replace(value, Expr::Undefined));
        }
        (Expr::Object(items), Expr::String(k)) => {
            if let Some(i) = items.iter().rposition(|(name, _)| name == k) {
                // Preserve key insertion order. Replacing the last definition
                // makes the RHS run earlier than any later literal entries.
                if !items[i..].iter().all(|(_, v)| scalar(v)) {
                    return false;
                }
                items[i].1 = std::mem::replace(value, Expr::Undefined);
            } else if define {
                items.push((k.clone(), std::mem::replace(value, Expr::Undefined)));
            } else {
                return false;
            }
        }
        _ => return false,
    }
    previous.offsets.append(&mut store.offsets);
    true
}

pub(super) fn combine(
    body: Vec<Statement>,
    mut allowed: impl Iterator<Item = bool>,
    eligible: &Names,
) -> Vec<Statement> {
    let mut out: Vec<Statement> = Vec::with_capacity(body.len());
    for mut stmt in body {
        let initialize = allowed.next().unwrap_or(false);
        // This may only become adjacent after the last pass has absorbed
        // a whole sequence. IteratorClose can still throw on return, so
        // apply the same exceptional liveness guard as for a store.
        if initialize
            && let Stmt::Return(Some(Expr::Name(result))) = &stmt.kind
            && let Some(previous) = out.last_mut()
            && previous.owner_method == stmt.owner_method
            && let Stmt::Assign {
                target: Expr::Name(name),
                value,
            } = &mut previous.kind
            && name == result
            && eligible.contains(name)
            && matches!(value, Expr::Array(_) | Expr::Object(_))
        {
            previous.kind = Stmt::Return(Some(std::mem::replace(value, Expr::Undefined)));
            previous.offsets.append(&mut stmt.offsets);
            continue;
        }
        if initialize
            && let Some(previous) = out.last_mut()
            && absorb(previous, &mut stmt, eligible)
        {
            continue;
        }
        out.push(stmt);
    }
    out
}
