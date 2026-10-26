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
}
impl Names {
    fn binding(&mut self, name: &str, nested: bool, value: Option<&Expr>) {
        self.occupied.insert(name.into());
        if nested {
            self.shadowed.insert(name.into());
        }
        if value.is_some_and(|v| matches!(v, Expr::Closure { .. } | Expr::Class { .. })) {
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
                Stmt::Assign { target, value } => {
                    if let Expr::Name(n) = target
                        && matches!(value, Expr::Closure { .. } | Expr::Class { .. })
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
            Expr::Name(n) => {
                self.occupied.insert(n.clone());
            }
            Expr::LazyImportRead { binding } => {
                self.occupied.insert(binding.local.clone());
            }
            Expr::Await(v)
            | Expr::DynamicImport(v)
            | Expr::Unary { value: v, .. }
            | Expr::Update { value: v, .. } => self.expr(v),
            Expr::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Property { object, key } => {
                self.expr(object);
                self.expr(key);
            }
            Expr::Call { callee, args } | Expr::New { callee, args } => {
                self.expr(callee);
                for v in args {
                    self.expr(v);
                }
            }
            Expr::Closure { params, body, .. } | Expr::Method { params, body, .. } => {
                self.function(params, body)
            }
            Expr::Class {
                heritage,
                constructor,
                methods,
            } => {
                if let Some(v) = heritage {
                    self.expr(v);
                }
                self.function(&constructor.params, &constructor.body);
                for m in methods {
                    self.function(&m.function.params, &m.function.body);
                }
            }
            Expr::Array(values) => {
                for v in values {
                    self.expr(v);
                }
            }
            Expr::Object(values) => {
                for (_, v) in values {
                    self.expr(v);
                }
            }
            _ => {}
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
    names
        .occupied
        .extend(imports.iter().map(|i| i.local.clone()));
    names.occupied.extend(
        metadata
            .local_exports
            .iter()
            .map(|e| crate::module::slot_name(e.slot)),
    );
    for import in imports {
        if let Some(candidate) = &import.imported {
            names.choose(&mut map, &import.local, candidate);
        }
    }
    for export in &metadata.local_exports {
        names.choose(
            &mut map,
            &crate::module::slot_name(export.slot),
            &export.export_name,
        );
    }
    map
}
