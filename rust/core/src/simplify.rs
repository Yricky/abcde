//! Conservative readable-source transforms on a clone of the recovered IR.
//!
//! Only declared, uncaptured VM temporaries participate in propagation/DCE.
//! Control-flow joins reset forward facts; loops keep every temporary live at
//! their boundaries. Scopes containing try/catch/finally retain their dataflow
//! until exceptional liveness is implemented. Nested functions are independent.
use std::collections::{BTreeMap, BTreeSet};

use crate::ir::{Expr, Statement, Stmt};
type Names = BTreeSet<String>;

pub fn simplify(body: &[Statement]) -> Vec<Statement> {
    let mut body = body.to_vec();
    scope(&mut body, &[]);
    body
}

/// Simplify a standalone function with its parameter and capture scope intact.
pub fn function(function: &crate::ir::Function) -> crate::ir::Function {
    let mut function = function.clone();
    scope(&mut function.body, &function.params);
    function
}

fn temporary(name: &str) -> bool {
    name == "__abc_acc"
        || name
            .strip_prefix("__abc_v")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

// Visit only expressions evaluated in this scope, never deferred function bodies.
fn children(e: &mut Expr, visit: &mut impl FnMut(&mut Expr)) {
    match e {
        Expr::Await(v)
        | Expr::DynamicImport(v)
        | Expr::Unary { value: v, .. }
        | Expr::Update { value: v, .. } => visit(v),
        Expr::Binary { left, right, .. } => {
            visit(left);
            visit(right);
        }
        Expr::Property { object, key } => {
            visit(object);
            visit(key);
        }
        Expr::Call { callee, args } | Expr::New { callee, args } => {
            visit(callee);
            for v in args {
                visit(v);
            }
        }
        Expr::Class {
            heritage: Some(v), ..
        } => visit(v),
        Expr::Array(values) => {
            for v in values {
                visit(v);
            }
        }
        Expr::Object(values) => {
            for (_, v) in values {
                visit(v);
            }
        }
        _ => {}
    }
}
fn expressions(s: &mut Stmt, visit: &mut impl FnMut(&mut Expr)) {
    match s {
        Stmt::Let { value: Some(v), .. }
        | Stmt::Return(Some(v))
        | Stmt::Throw(v)
        | Stmt::Expr(v) => visit(v),
        Stmt::Assign { target, value } => {
            visit(target);
            visit(value);
        }
        Stmt::If { condition, .. } | Stmt::While { condition, .. } => visit(condition),
        Stmt::Switch { value, .. } => visit(value),
        _ => {}
    }
}
fn bodies(s: &mut Stmt, visit: &mut impl FnMut(&mut Vec<Statement>)) {
    match s {
        Stmt::If {
            then_body,
            else_body,
            ..
        } => {
            visit(then_body);
            visit(else_body);
        }
        Stmt::Try {
            body,
            catch,
            finally,
        } => {
            visit(body);
            if let Some(c) = catch {
                visit(&mut c.body);
            }
            visit(finally);
        }
        Stmt::While { body, .. } => visit(body),
        Stmt::Switch { cases, .. } => {
            for (_, body) in cases {
                visit(body);
            }
        }
        _ => {}
    }
}
fn declaration_counts(body: &[Statement], counts: &mut BTreeMap<String, usize>) {
    for s in body {
        if let Stmt::Let { name, .. } = &s.kind {
            *counts.entry(name.clone()).or_default() += 1;
        }
        match &s.kind {
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                declaration_counts(then_body, counts);
                declaration_counts(else_body, counts);
            }
            Stmt::Try {
                body,
                catch,
                finally,
            } => {
                declaration_counts(body, counts);
                if let Some(c) = catch {
                    *counts.entry(c.binding.clone()).or_default() += 1;
                    declaration_counts(&c.body, counts);
                }
                declaration_counts(finally, counts);
            }
            Stmt::While { body, .. } => declaration_counts(body, counts),
            Stmt::Switch { cases, .. } => {
                for (_, body) in cases {
                    declaration_counts(body, counts);
                }
            }
            _ => {}
        }
    }
}
fn free(body: &[Statement], params: &[String]) -> Names {
    let mut names = Names::new();
    read_body(body, &mut names);
    written(body, &mut names);
    let mut locals: Names = params.iter().cloned().collect();
    // Nested blocks may shadow an outer name only on some paths. Subtract
    // direct declarations only; overestimating captures is safe.
    for s in body {
        if let Stmt::Let { name, .. } = &s.kind {
            locals.insert(name.clone());
        }
    }
    names.retain(|n| !locals.contains(n));
    names
}
fn read(e: &Expr, names: &mut Names) {
    match e {
        Expr::Name(n) => {
            names.insert(n.clone());
        }
        Expr::LazyImportRead { binding } => {
            names.insert(binding.local.clone());
        }
        Expr::Closure { params, body, .. } | Expr::Method { params, body, .. } => {
            names.extend(free(body, params))
        }
        Expr::Class {
            heritage,
            constructor,
            methods,
        } => {
            if let Some(v) = heritage {
                read(v, names);
            }
            names.extend(free(&constructor.body, &constructor.params));
            for m in methods {
                names.extend(free(&m.function.body, &m.function.params));
            }
        }
        Expr::Await(v)
        | Expr::DynamicImport(v)
        | Expr::Unary { value: v, .. }
        | Expr::Update { value: v, .. } => read(v, names),
        Expr::Binary { left, right, .. } => {
            read(left, names);
            read(right, names);
        }
        Expr::Property { object, key } => {
            read(object, names);
            read(key, names);
        }
        Expr::Call { callee, args } | Expr::New { callee, args } => {
            read(callee, names);
            for v in args {
                read(v, names);
            }
        }
        Expr::Array(values) => {
            for v in values {
                read(v, names);
            }
        }
        Expr::Object(values) => {
            for (_, v) in values {
                read(v, names);
            }
        }
        _ => {}
    }
}
fn read_stmt(s: &Stmt, names: &mut Names) {
    match s {
        Stmt::Let { value: Some(v), .. }
        | Stmt::Return(Some(v))
        | Stmt::Throw(v)
        | Stmt::Expr(v) => read(v, names),
        Stmt::Assign { target, value } => {
            if !matches!(target, Expr::Name(_)) {
                read(target, names);
            }
            read(value, names);
        }
        Stmt::If {
            condition,
            then_body,
            else_body,
        } => {
            read(condition, names);
            read_body(then_body, names);
            read_body(else_body, names);
        }
        Stmt::While { condition, body } => {
            read(condition, names);
            read_body(body, names);
        }
        Stmt::Switch { value, cases } => {
            read(value, names);
            for (_, body) in cases {
                read_body(body, names);
            }
        }
        Stmt::Try {
            body,
            catch,
            finally,
        } => {
            read_body(body, names);
            if let Some(c) = catch {
                read_body(&c.body, names);
            }
            read_body(finally, names);
        }
        _ => {}
    }
}
fn read_body(body: &[Statement], names: &mut Names) {
    for s in body {
        read_stmt(&s.kind, names);
    }
}

fn nested(e: &mut Expr, captured: &mut Names) {
    match e {
        Expr::Closure { params, body, .. } | Expr::Method { params, body, .. } => {
            captured.extend(free(body, params));
            scope(body, params);
        }
        Expr::Class {
            constructor,
            methods,
            ..
        } => {
            captured.extend(free(&constructor.body, &constructor.params));
            scope(&mut constructor.body, &constructor.params);
            for m in methods {
                captured.extend(free(&m.function.body, &m.function.params));
                scope(&mut m.function.body, &m.function.params);
            }
        }
        _ => {}
    }
    children(e, &mut |v| nested(v, captured));
}
fn prepare(body: &mut Vec<Statement>, captured: &mut Names) -> bool {
    let mut protected = false;
    for s in body {
        protected |= matches!(s.kind, Stmt::Try { .. });
        expressions(&mut s.kind, &mut |e| {
            protected |= direct_eval(e);
            nested(e, captured);
        });
        bodies(&mut s.kind, &mut |b| protected |= prepare(b, captured));
    }
    protected
}
fn scope(body: &mut Vec<Statement>, params: &[String]) {
    let mut captured = Names::new();
    let protected = prepare(body, &mut captured);
    if protected {
        return;
    }
    // Only the hoisted, already initialized declaration prefix is eligible.
    // A block-local or later declaration may still be in its TDZ.
    let locals: Names = body
        .iter()
        .take_while(|s| matches!(s.kind, Stmt::Let { value: None, .. }))
        .filter_map(|s| match &s.kind {
            Stmt::Let { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    let mut counts = BTreeMap::new();
    declaration_counts(body, &mut counts);
    let eligible: Names = locals
        .into_iter()
        .filter(|n| {
            temporary(n)
                && !captured.contains(n)
                && counts.get(n) == Some(&1)
                && !params.contains(n)
        })
        .collect();
    let mut atoms = eligible.clone();
    atoms.extend(
        params
            .iter()
            .filter(|n| !captured.contains(*n) && !counts.contains_key(*n))
            .cloned(),
    );
    // Two bounded rounds expose chains after copy propagation and adjacent folds.
    // Individual passes are linear in statement count (apart from small name sets).
    for _ in 0..2 {
        save_acc_to_register(body, &eligible);
        forward(body, &eligible, &atoms);
        backward(body, Names::new(), &eligible, &atoms);
    }
    let mut used = Names::new();
    read_body(body, &mut used);
    written(body, &mut used);
    retain_declarations(body, &eligible, &used);
}
fn written(body: &[Statement], names: &mut Names) {
    for s in body {
        if let Stmt::Assign {
            target: Expr::Name(n),
            ..
        } = &s.kind
        {
            names.insert(n.clone());
        }
        match &s.kind {
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                written(then_body, names);
                written(else_body, names);
            }
            Stmt::While { body, .. } => written(body, names),
            Stmt::Switch { cases, .. } => {
                for (_, b) in cases {
                    written(b, names);
                }
            }
            Stmt::Try {
                body,
                catch,
                finally,
            } => {
                written(body, names);
                if let Some(c) = catch {
                    written(&c.body, names);
                }
                written(finally, names);
            }
            _ => {}
        }
    }
}
fn retain_declarations(body: &mut Vec<Statement>, eligible: &Names, used: &Names) {
    // Writes retained solely for their effect were converted to expression statements.
    body.retain(|s| !matches!(&s.kind, Stmt::Let { name, value: None } if eligible.contains(name) && !used.contains(name)));
    for s in body {
        bodies(&mut s.kind, &mut |b| retain_declarations(b, eligible, used));
    }
}
fn atom(e: &Expr, locals: &Names) -> bool {
    matches!(
        e,
        Expr::Undefined | Expr::Null | Expr::Bool(_) | Expr::Number(_) | Expr::String(_)
    ) || matches!(e, Expr::Name(n) if locals.contains(n))
}
fn boolean(e: &Expr, known: &Names) -> bool {
    matches!(e, Expr::Bool(_))
        || matches!(e, Expr::Unary { op, .. } if op == "!")
        || matches!(e, Expr::Name(n) if known.contains(n))
        || matches!(e, Expr::Binary { op, .. } if matches!(op.as_str(), "==" | "!=" | "===" | "!==" | "<" | "<=" | ">" | ">=" | "in" | "instanceof"))
}
fn rewrite(e: &mut Expr, aliases: &BTreeMap<String, Expr>, bools: &Names) {
    if let Expr::Name(n) = e {
        if let Some(value) = aliases.get(n) {
            *e = value.clone();
        }
        return;
    }
    match e {
        // delete consumes a Reference, not its value. Do not alter that context.
        Expr::Unary { op, .. } if op == "delete" => return,
        Expr::Unary { op, value } if op == "typeof" => rewrite_value_context(value, aliases, bools),
        Expr::Call { callee, args } => {
            rewrite_value_context(callee, aliases, bools);
            for arg in args {
                rewrite(arg, aliases, bools);
            }
        }
        _ => children(e, &mut |v| rewrite(v, aliases, bools)),
    }
    if let Expr::Binary { op, left, right } = e {
        let replacement = match (op.as_str(), left.as_ref(), right.as_ref()) {
            ("===" | "!==", l, Expr::Bool(b)) if boolean(l, bools) => {
                Some(if *b == (op == "===") {
                    l.clone()
                } else {
                    Expr::unary("!", l.clone())
                })
            }
            ("===" | "!==", l, Expr::Number(_))
                if matches!(l, Expr::Name(_) | Expr::Bool(_)) && boolean(l, bools) =>
            {
                Some(Expr::Bool(op == "!=="))
            }
            ("===" | "!==", Expr::Unary { op: u, value }, Expr::String(s))
                if u == "typeof"
                    && matches!(value.as_ref(), Expr::Name(_) | Expr::Bool(_))
                    && boolean(value, bools) =>
            {
                Some(Expr::Bool((s == "boolean") == (op == "===")))
            }
            ("&&", Expr::Bool(true), r) | ("||", Expr::Bool(false), r) => Some(r.clone()),
            ("&&", Expr::Bool(false), _) => Some(Expr::Bool(false)),
            ("||", Expr::Bool(true), _) => Some(Expr::Bool(true)),
            ("||", l, Expr::Bool(false)) | ("&&", l, Expr::Bool(true)) if boolean(l, bools) => {
                Some(l.clone())
            }
            _ => None,
        };
        if let Some(v) = replacement {
            *e = v;
        }
    }
}
fn reference(e: &Expr) -> bool {
    matches!(e, Expr::Name(_) | Expr::Property { .. } | Expr::Super)
}
fn rewrite_value_context(e: &mut Expr, aliases: &BTreeMap<String, Expr>, bools: &Names) {
    let was_reference = reference(e);
    let original = (!was_reference).then(|| e.clone());
    rewrite(e, aliases, bools);
    if reference(e)
        && let Some(original) = original
    {
        *e = original;
    }
}
fn children_ref(e: &Expr, visit: &mut impl FnMut(&Expr)) {
    match e {
        Expr::Await(v)
        | Expr::DynamicImport(v)
        | Expr::Unary { value: v, .. }
        | Expr::Update { value: v, .. } => visit(v),
        Expr::Binary { left, right, .. } => {
            visit(left);
            visit(right);
        }
        Expr::Property { object, key } => {
            visit(object);
            visit(key);
        }
        Expr::Call { callee, args } | Expr::New { callee, args } => {
            visit(callee);
            for v in args {
                visit(v);
            }
        }
        Expr::Class {
            heritage: Some(v), ..
        } => visit(v),
        Expr::Array(values) => {
            for v in values {
                visit(v);
            }
        }
        Expr::Object(values) => {
            for (_, v) in values {
                visit(v);
            }
        }
        _ => {}
    }
}
// A direct eval in a deferred child can observe every enclosing lexical scope.
// Preserve ancestor temporaries too, even when the eval string names no IR name.
pub(crate) fn direct_eval_body(body: &[Statement]) -> bool {
    body.iter().any(|s| match &s.kind {
        Stmt::Let { value: Some(v), .. }
        | Stmt::Return(Some(v))
        | Stmt::Throw(v)
        | Stmt::Expr(v) => direct_eval(v),
        Stmt::Assign { target, value } => direct_eval(target) || direct_eval(value),
        Stmt::If {
            condition,
            then_body,
            else_body,
        } => direct_eval(condition) || direct_eval_body(then_body) || direct_eval_body(else_body),
        Stmt::While { condition, body } => direct_eval(condition) || direct_eval_body(body),
        Stmt::Switch { value, cases } => {
            direct_eval(value) || cases.iter().any(|(_, b)| direct_eval_body(b))
        }
        Stmt::Try {
            body,
            catch,
            finally,
        } => {
            direct_eval_body(body)
                || catch.as_ref().is_some_and(|c| direct_eval_body(&c.body))
                || direct_eval_body(finally)
        }
        _ => false,
    })
}
fn direct_eval(e: &Expr) -> bool {
    let mut found = match e {
        Expr::Call { callee, .. } => matches!(callee.as_ref(), Expr::Name(n) if n == "eval"),
        Expr::Closure { body, .. } | Expr::Method { body, .. } => direct_eval_body(body),
        Expr::Class {
            constructor,
            methods,
            ..
        } => {
            direct_eval_body(&constructor.body)
                || methods.iter().any(|m| direct_eval_body(&m.function.body))
        }
        _ => false,
    };
    children_ref(e, &mut |v| found |= direct_eval(v));
    found
}
fn has_update(e: &Expr) -> bool {
    let mut found = matches!(e, Expr::Update { .. });
    children_ref(e, &mut |v| found |= has_update(v));
    found
}
fn expression_size(e: &Expr) -> usize {
    let mut count = 1;
    children_ref(e, &mut |v| count += expression_size(v));
    count
}
fn invalidate(n: &str, aliases: &mut BTreeMap<String, Expr>, bools: &mut Names) {
    aliases.retain(|k, v| k != n && !matches!(v, Expr::Name(name) if name == n));
    bools.remove(n);
}
fn save_acc_to_register(body: &mut [Statement], eligible: &Names) {
    for index in 1..body.len() {
        let (before, after) = body.split_at_mut(index);
        let (
            Stmt::Assign {
                target: Expr::Name(acc),
                value,
            },
            Stmt::Assign {
                target: Expr::Name(register),
                value: Expr::Name(source),
            },
        ) = (&mut before[index - 1].kind, &mut after[0].kind)
        else {
            continue;
        };
        if acc == "__abc_acc"
            && source == acc
            && register != acc
            && eligible.contains(acc)
            && eligible.contains(register)
            && !named_definition(value)
        {
            // acc = E; v = acc -> v = E; acc = v. Evaluate E once at
            // the same position; uncaptured locals make the write swap invisible.
            // Keep acc's value until propagation/liveness proves it unnecessary.
            // Anonymous definitions retain their assignment target/inferred name.
            std::mem::swap(acc, register);
            source.clone_from(acc);
        }
    }
    for s in body {
        bodies(&mut s.kind, &mut |b| save_acc_to_register(b, eligible));
    }
}
fn forward(body: &mut [Statement], eligible: &Names, atoms: &Names) {
    let mut aliases = BTreeMap::new();
    let mut bools = Names::new();
    for s in body {
        // A loop condition runs again after body writes; entry facts are not invariants.
        if matches!(s.kind, Stmt::While { .. }) {
            aliases.clear();
            bools.clear();
        }
        let mut update = false;
        expressions(&mut s.kind, &mut |e| update |= has_update(e));
        if update {
            aliases.clear();
            bools.clear();
        }
        if !update {
            match &mut s.kind {
                Stmt::Assign { target, value } => {
                    if !matches!(target, Expr::Name(_)) {
                        rewrite(target, &aliases, &bools);
                    }
                    rewrite(value, &aliases, &bools);
                }
                _ => expressions(&mut s.kind, &mut |e| rewrite(e, &aliases, &bools)),
            }
        }
        match &s.kind {
            Stmt::Assign {
                target: Expr::Name(n),
                value,
            }
            | Stmt::Let {
                name: n,
                value: Some(value),
            } => {
                let is_bool = boolean(value, &bools);
                invalidate(n, &mut aliases, &mut bools);
                if !update && eligible.contains(n) {
                    if atom(value, atoms) && !matches!(value, Expr::Name(v) if v == n) {
                        aliases.insert(n.clone(), value.clone());
                    }
                    if is_bool {
                        bools.insert(n.clone());
                    }
                }
            }
            Stmt::If { .. }
            | Stmt::While { .. }
            | Stmt::Switch { .. }
            | Stmt::Try { .. }
            | Stmt::Return(_)
            | Stmt::Throw(_)
            | Stmt::Break
            | Stmt::Continue => {
                aliases.clear();
                bools.clear();
            }
            _ => {}
        }
        bodies(&mut s.kind, &mut |b| forward(b, eligible, atoms));
    }
}
fn discardable(e: &Expr, atoms: &Names) -> bool {
    if atom(e, atoms) {
        return true;
    }
    match e {
        Expr::Unary { op, value } if op == "!" || op == "typeof" || op == "void" => {
            discardable(value, atoms)
        }
        Expr::Binary { op, left, right } if op == "===" || op == "!==" => {
            discardable(left, atoms) && discardable(right, atoms)
        }
        Expr::Array(values) => values.iter().all(|v| discardable(v, atoms)),
        Expr::Object(values) => values.iter().all(|(_, v)| discardable(v, atoms)),
        _ => false,
    }
}
fn named_definition(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Closure { .. } | Expr::Class { .. } | Expr::Method { .. }
    )
}

// Substitute a single use at the very first evaluation position. Never turn a
// detached property call into a receiver call, nor introduce direct eval.
fn first_use(e: &mut Expr, name: &str, value: &Expr) -> bool {
    if matches!(e, Expr::Name(n) if n == name) {
        *e = value.clone();
        return true;
    }
    match e {
        Expr::Unary { value: v, op } if op != "delete" && op != "typeof" => {
            first_use(v, name, value)
        }
        Expr::Binary { left, .. } => first_use(left, name, value),
        Expr::Property { object, .. } => first_use(object, name, value),
        Expr::Call { callee, .. }
            if !matches!(value, Expr::Property { .. } | Expr::Super)
                && !matches!(value, Expr::Name(n) if n == "eval") =>
        {
            first_use(callee, name, value)
        }
        Expr::New { callee, .. } => first_use(callee, name, value),
        // Await's operand is evaluated first, but the assignment before suspension
        // can be observable. Leave await chains for a dedicated proof.
        _ => false,
    }
}
fn occurrences(e: &Expr, name: &str) -> usize {
    let mut count = usize::from(matches!(e, Expr::Name(n) if n == name));
    // Deferred captures are excluded from eligibility by scope().
    children_ref(e, &mut |v| count += occurrences(v, name));
    count
}
fn fold(previous: &Statement, next: &mut Statement, live_after: &Names, eligible: &Names) -> bool {
    let Stmt::Assign {
        target: Expr::Name(n),
        value,
    } = &previous.kind
    else {
        return false;
    };
    let overwrites = matches!(&next.kind, Stmt::Assign { target: Expr::Name(t), .. } if t == n);
    let exits = matches!(next.kind, Stmt::Return(_) | Stmt::Throw(_));
    if !eligible.contains(n)
        || (live_after.contains(n) && !overwrites && !exits)
        || named_definition(value)
    {
        return false;
    }
    let next_value = match &mut next.kind {
        Stmt::Assign {
            target: Expr::Name(_),
            value,
        }
        | Stmt::Let {
            value: Some(value), ..
        }
        | Stmt::Return(Some(value))
        | Stmt::Throw(value)
        | Stmt::Expr(value) => value,
        _ => return false,
    };
    if has_update(next_value)
        || occurrences(next_value, n) != 1
        || expression_size(value) + expression_size(next_value) > 64
    {
        return false;
    }
    if first_use(next_value, n, value) {
        next.offsets.splice(0..0, previous.offsets.iter().copied());
        true
    } else {
        false
    }
}
fn backward(body: &mut Vec<Statement>, mut live: Names, eligible: &Names, atoms: &Names) -> Names {
    let mut out: Vec<Statement> = Vec::with_capacity(body.len());
    let mut pending_offsets = vec![];
    while let Some(mut s) = body.pop() {
        // Consuming a predecessor in this reverse walk avoids repeated vector removal.
        for _ in 0..64 {
            if !body
                .last()
                .is_some_and(|p| fold(p, &mut s, &live, eligible))
            {
                break;
            }
            body.pop();
        }
        match &mut s.kind {
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                let a = backward(then_body, live.clone(), eligible, atoms);
                let b = backward(else_body, live, eligible, atoms);
                live = a.union(&b).cloned().collect();
                read(condition, &mut live);
                if then_body.is_empty() && else_body.is_empty() {
                    if discardable(condition, atoms) {
                        pending_offsets.extend(s.offsets);
                        continue;
                    }
                    s.kind = Stmt::Expr(condition.clone());
                } else if then_body.is_empty() && !else_body.is_empty() {
                    *condition = Expr::unary("!", condition.clone());
                    std::mem::swap(then_body, else_body);
                }
            }
            Stmt::While { body, condition } => {
                backward(body, eligible.clone(), eligible, atoms);
                live.extend(eligible.iter().cloned());
                read(condition, &mut live);
            }
            Stmt::Switch { value, cases } => {
                for (_, body) in cases {
                    backward(body, eligible.clone(), eligible, atoms);
                }
                live.extend(eligible.iter().cloned());
                read(value, &mut live);
            }
            Stmt::Return(_) | Stmt::Throw(_) => {
                live.clear();
                read_stmt(&s.kind, &mut live);
            }
            Stmt::Assign {
                target: Expr::Name(n),
                value,
            } if eligible.contains(n) => {
                if matches!(value, Expr::Name(v) if v == n) {
                    pending_offsets.extend(s.offsets);
                    continue;
                }
                if !live.remove(n) {
                    if discardable(value, atoms) {
                        pending_offsets.extend(s.offsets);
                        continue;
                    }
                    s.kind = Stmt::Expr(value.clone());
                }
                read_stmt(&s.kind, &mut live);
            }
            Stmt::Break | Stmt::Continue => {
                live.extend(eligible.iter().cloned());
            }
            _ => {
                read_stmt(&s.kind, &mut live);
            }
        }
        s.offsets.append(&mut pending_offsets);
        out.push(s);
    }
    if let Some(s) = out.last_mut() {
        s.offsets.append(&mut pending_offsets);
    }
    out.reverse();
    *body = out;
    live
}

#[cfg(test)]
#[path = "simplify_tests.rs"]
mod tests;
