//! Recover native finally only on the readable clone. The full IR keeps the
//! explicit pending exception and its two dispatch paths for precise queries.
use super::{Names, read_body, written};
use crate::ir::{Expr, Statement, Stmt, visit::Visitor};

/// Inlined early completions already contain their own cleanup. Wrapping
/// them again in finally would change the number and timing of effects.
#[derive(Default)]
struct Abrupt(bool);
impl<'ir> Visitor<'ir> for Abrupt {
    fn visit_statement(&mut self, s: &'ir Statement) {
        if matches!(s.kind, Stmt::Return(_) | Stmt::Break | Stmt::Continue) {
            self.0 = true;
        }
        crate::ir::visit::walk_statement(self, s);
    }
    fn visit_function(&mut self, _: &[String], _: &[Statement]) {}
}

fn assign(s: &Statement) -> Option<(&str, &Expr)> {
    if let Stmt::Assign {
        target: Expr::Name(name),
        value,
    } = &s.kind
    {
        Some((name, value))
    } else {
        None
    }
}

fn unused(body: &[Statement], names: &[&str]) -> bool {
    let mut used = Names::new();
    read_body(body, &mut used);
    written(body, &mut used);
    names.iter().all(|name| !used.contains(*name))
}

fn known_success(e: &Expr) -> bool {
    matches!(e, Expr::Bool(true))
        || matches!(e,
        Expr::Binary{op,left,right} if matches!(op.as_str(),"=="|"===")
            && **left==Expr::Undefined && **right==Expr::Undefined)
}

/// Match only the final, fully isolated producer, cleanup, test and
/// rethrow. No code outside this sequence can observe the removed locals.
fn collapse(stmts: &[Statement], eligible: &Names, flags: &Names) -> Option<Vec<Statement>> {
    let [outer, clean, rest @ ..] = stmts else {
        return None;
    };
    let Stmt::Try {
        body,
        catch: Some(handler),
        finally,
    } = &outer.kind
    else {
        return None;
    };
    if !finally.is_empty() {
        return None;
    }
    let [inner, normal, clear] = body.as_slice() else {
        return None;
    };
    let Stmt::Try {
        body: protected,
        catch,
        finally,
    } = &inner.kind
    else {
        return None;
    };
    if !finally.is_empty() || catch.is_none() {
        return None;
    }
    let (flag, Expr::Bool(false)) = assign(normal)? else {
        return None;
    };
    let (pending, Expr::Undefined) = assign(clear)? else {
        return None;
    };
    let [save, error, store] = handler.body.as_slice() else {
        return None;
    };
    let (acc, Expr::Name(caught)) = assign(save)? else {
        return None;
    };
    if acc != "__abc_acc"
        || caught != &handler.binding
        || !flags.contains(flag)
        || [pending, acc, flag].contains(&handler.binding.as_str())
        || assign(error) != Some((flag, &Expr::Bool(true)))
        || assign(store) != Some((pending, &Expr::name(acc)))
    {
        return None;
    }
    let Stmt::If {
        condition,
        then_body: cleanup,
        else_body,
    } = &clean.kind
    else {
        return None;
    };
    if !known_success(condition) || !else_body.is_empty() || cleanup.is_empty() {
        return None;
    }
    let (source, read, test) = match rest {
        [read, test] => (pending, read, test),
        [copy, read, test] => {
            let (name, Expr::Name(value)) = assign(copy)? else {
                return None;
            };
            if value != pending {
                return None;
            }
            (name, read, test)
        }
        _ => return None,
    };
    if ![source, pending, acc]
        .into_iter()
        .all(|name| eligible.contains(name))
        || acc == pending
        || acc == source
        || assign(read) != Some((acc, &Expr::name(flag)))
    {
        return None;
    }
    let Stmt::If {
        condition,
        then_body: continuation,
        else_body: rethrow,
    } = &test.kind
    else {
        return None;
    };
    let expected = Expr::binary(
        "||",
        Expr::binary("===", Expr::name(acc), Expr::Bool(false)),
        Expr::binary("===", Expr::name(acc), Expr::Number(0.)),
    );
    if condition != &expected
        || !matches!(rethrow.as_slice(),
        [Statement {kind:Stmt::Throw(Expr::Name(n)),..}] if n==source)
    {
        return None;
    }
    // Reintroducing a block must not move declarations across scopes.
    if !matches!(
        continuation.as_slice(),
        [Statement {
            kind: Stmt::Return(_),
            ..
        }]
    ) || !unused(continuation, &[flag, acc, pending, source])
        || !unused(cleanup, &[flag, acc, pending])
        || !unused(std::slice::from_ref(inner), &[flag])
    {
        return None;
    }
    let mut abrupt = Abrupt::default();
    abrupt.visit_statement(inner);
    if abrupt.0 {
        return None;
    }
    let mut result = inner.clone();
    let identity = catch.as_ref().is_some_and(identity_rethrow);
    result.kind = Stmt::Try {
        body: protected.clone(),
        catch: if identity { None } else { catch.clone() },
        finally: cleanup.clone(),
    };
    // Retain the protocol's provenance on the enclosing try. User effects
    // keep their own original instruction offsets.
    result
        .offsets
        .extend(outer.offsets.iter().chain(&clean.offsets));
    for s in [normal, clear, save, error, store]
        .into_iter()
        .chain(rest)
        .chain(rethrow)
    {
        result.offsets.extend(&s.offsets);
    }
    if identity {
        result.offsets.extend(&catch.as_ref()?.body[0].offsets);
    }
    result.offsets.sort_unstable();
    result.offsets.dedup();
    Some(vec![result, continuation[0].clone()])
}

pub(super) fn recover(body: &mut Vec<Statement>, eligible: &Names, flags: &Names) {
    let begin = body
        .iter()
        .take_while(|s| matches!(s.kind, Stmt::Let { value: None, .. }))
        .count();
    for length in [4, 5] {
        let Some(index) = body.len().checked_sub(length).filter(|i| *i >= begin) else {
            continue;
        };
        if let Some(tail) = collapse(&body[index..], eligible, flags) {
            body.truncate(index);
            body.extend(tail);
            break;
        }
    }
}

fn identity_rethrow(catch: &crate::ir::CatchClause) -> bool {
    matches!(catch.body.as_slice(),
        [Statement { kind: Stmt::Throw(Expr::Name(n)), .. }] if n == &catch.binding)
}

/// Run after recovering finally, so its own identity catch is available
/// for the completion proof. Never flatten a declaration into a new scope
/// or expose a leading string expression as a function directive.
pub(super) fn remove_identity_rethrows(stmts: &mut Vec<Statement>) {
    let mut out = Vec::with_capacity(stmts.len());
    for mut stmt in stmts.drain(..) {
        super::bodies(&mut stmt.kind, &mut remove_identity_rethrows);
        if let Stmt::Try {
            body,
            catch: Some(catch),
            finally,
        } = &mut stmt.kind
            && finally.is_empty()
            && identity_rethrow(catch)
            && catch.body[0].owner_method == stmt.owner_method
            && !body.is_empty()
            && body.iter().all(|s| {
                s.owner_method == stmt.owner_method
                    && !matches!(s.kind, Stmt::Let { .. } | Stmt::Expr(Expr::String(_)))
            })
        {
            let first = &mut body[0].offsets;
            first.append(&mut stmt.offsets);
            first.append(&mut catch.body[0].offsets);
            first.sort_unstable();
            first.dedup();
            out.append(body);
        } else {
            out.push(stmt);
        }
    }
    *stmts = out;
}
