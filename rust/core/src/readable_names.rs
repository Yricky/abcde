//! Module binding names for the readable emitter. A module-wide collision scan
//! deliberately overestimates conflicts: no reference may become captured by a
//! new import/export name, and no shadowed original identifier is renamed.
use crate::{
    ir::{Expr, Import, Statement, Stmt},
    metadata::ModuleRecord,
};
use oxc::syntax::{identifier::is_identifier_name, keyword::is_reserved_keyword};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Names {
    occupied: BTreeSet<String>,
    shadowed: BTreeSet<String>,
    inferred: BTreeSet<String>,
    class_names: BTreeSet<String>,
    shared_depth: usize,
}
fn anonymous(value: &Expr) -> bool {
    matches!(
        value,
        Expr::Closure { .. }
            | Expr::Class {
                sendable_name: None,
                ..
            }
    )
}
impl Names {
    fn binding(&mut self, name: &str, nested: bool, value: Option<&Expr>) {
        self.occupied.insert(name.into());
        if nested {
            self.shadowed.insert(name.into());
        }
        if value.is_some_and(anonymous) {
            // Renaming a direct anonymous initializer/assignment changes .name.
            self.inferred.insert(name.into());
        }
    }
    fn body(&mut self, body: &[Statement], nested: bool) {
        for s in body {
            match &s.kind {
                Stmt::Let { name, value } => {
                    self.binding(name, nested, value.as_ref());
                    if let Some(v) = value {
                        self.expr(v);
                    }
                }
                Stmt::Destructure { targets, iterable } => {
                    for target in targets {
                        self.expr(target);
                    }
                    self.expr(iterable);
                }
                Stmt::Assign { target, value } => {
                    if let Expr::Name(n) = target
                        && anonymous(value)
                    {
                        self.inferred.insert(n.clone());
                    }
                    self.expr(target);
                    self.expr(value);
                }
                Stmt::Expr(v) | Stmt::Return(Some(v)) | Stmt::Throw(v) => self.expr(v),
                Stmt::If {
                    condition,
                    then_body,
                    else_body,
                } => {
                    self.expr(condition);
                    self.body(then_body, true);
                    self.body(else_body, true);
                }
                Stmt::Try {
                    body,
                    catch,
                    finally,
                } => {
                    self.body(body, true);
                    if let Some(c) = catch {
                        self.binding(&c.binding, true, None);
                        self.body(&c.body, true);
                    }
                    self.body(finally, true);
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
                    self.binding(binding, true, None);
                    self.expr(iterable);
                    self.body(body, true);
                }
                Stmt::While { condition, body } => {
                    self.expr(condition);
                    self.body(body, true);
                }
                Stmt::Switch { value, cases } => {
                    self.expr(value);
                    for (_, b) in cases {
                        self.body(b, true);
                    }
                }
                _ => {}
            }
        }
    }
    fn function(&mut self, params: &[String], body: &[Statement]) {
        for p in params {
            self.binding(p, true, None);
        }
        self.body(body, true);
    }
    fn expr(&mut self, e: &Expr) {
        match e {
            Expr::GlobalObject => {
                self.occupied.insert("globalThis".into());
            }
            Expr::Name(n) => {
                if self.shared_depth > 0 && n.starts_with("__abc_module_") {
                    // Keep an outer export read distinct from an inner class name.
                    self.shadowed.insert(n.clone());
                }
                self.occupied.insert(n.clone());
            }
            Expr::LazyImportRead { binding } => {
                self.occupied.insert(binding.local.clone());
            }
            Expr::Closure { params, body, .. } | Expr::Method { params, body, .. } => {
                self.function(params, body)
            }
            Expr::Class {
                sendable_name,
                heritage,
                constructor,
                methods,
                ..
            } => {
                self.class_names.extend(sendable_name.iter().cloned());
                self.shared_depth += usize::from(sendable_name.is_some());
                if let Some(v) = heritage {
                    self.expr(v);
                }
                self.function(&constructor.params, &constructor.body);
                for m in methods {
                    self.function(&m.function.params, &m.function.body);
                }
                self.shared_depth -= usize::from(sendable_name.is_some());
            }
            _ => crate::ir::visit::children(e, &mut |child| self.expr(child)),
        }
    }
    fn choose(&mut self, map: &mut BTreeMap<String, String>, old: &str, candidate: &str) {
        if map.contains_key(old) || self.shadowed.contains(old) || self.inferred.contains(old)
            || !is_identifier_name(candidate) || is_reserved_keyword(candidate)
            || candidate.starts_with("__abc_")
            // Include intrinsics/helper names introduced only during AST emission.
            || matches!(candidate,"eval"|"arguments"|"Object"|"Reflect"|"Symbol")
            || self.occupied.contains(candidate)
        {
            return;
        }
        self.occupied.insert(candidate.into());
        map.insert(old.into(), candidate.into());
    }
}

pub(crate) fn method_names(
    function: &crate::ir::Function,
    imports: &[Import],
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if imports.is_empty() || crate::simplify::direct_eval_body(&function.body) {
        return map;
    }
    let mut names = Names::default();
    names.binding(&function.name, true, None);
    names.function(&function.params, &function.body);
    names.import_names(imports, &mut map);
    map
}

impl Names {
    fn import_names(&mut self, imports: &[Import], map: &mut BTreeMap<String, String>) {
        self.occupied
            .extend(imports.iter().map(|i| i.local.clone()));
        for import in imports {
            if let Some(candidate) = &import.imported
                && !self.class_names.contains(candidate)
            {
                self.choose(map, &import.local, candidate);
            }
        }
    }
}

pub(crate) fn module_names(
    body: &[Statement],
    imports: &[Import],
    metadata: &ModuleRecord,
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    // Eval strings can reference old names or previously unbound proposed names.
    if crate::simplify::direct_eval_body(body) {
        return map;
    }
    let mut names = Names::default();
    names.body(body, false);
    names.occupied.extend(
        metadata
            .local_exports
            .iter()
            .map(|e| crate::module::slot_name(e.slot)),
    );
    names.import_names(imports, &mut map);
    for export in &metadata.local_exports {
        names.choose(
            &mut map,
            &crate::module::slot_name(export.slot),
            &export.export_name,
        );
    }
    map
}
