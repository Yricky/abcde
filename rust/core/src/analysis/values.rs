//! Intraprocedural value origins. Follow copy definitions and property
//! bases in the original IR. Stop at calls, captures and computed values.
//! This describes where a reference was read, never a resolved runtime target.
use super::{
    Access, BindingId, BindingKind, ExprId, Index, PropertyAccess, Reference,
    dataflow::{DataFlow, DefinitionId, DefinitionKind, Tracking},
};
use crate::ir::Expr;
use anyhow::{Context, Result, ensure};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Root {
    Import,
    Parameter,
    This,
    GlobalObject,
    /// A name not bound by this IR, including runtime intrinsics.
    ExternalName,
    Function,
    Class,
    CallResult,
    Constructed,
    Literal,
    /// An expression whose result is not a copy of its operand.
    Computed,
    /// The tracking policy records why we cannot follow this binding.
    Untracked(Tracking),
    /// Uninitialized, update-only or otherwise unresolved source.
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct Selector<'ir> {
    pub property: ExprId,
    pub key: ExprId,
    /// None means computed, never a wildcard match for a known property.
    pub name: Option<&'ir str>,
}

#[derive(Debug, Serialize)]
pub struct Origin<'ir> {
    pub root: Root,
    pub expression: ExprId,
    pub binding: Option<BindingId>,
    /// Intervening declarations and assignments, from origin to use.
    pub definitions: Vec<DefinitionId>,
    /// Property path from origin to use. Dynamic keys keep their expression IDs.
    pub path: Vec<Selector<'ir>>,
}

#[derive(Debug, Default, Serialize)]
pub struct Trace<'ir> {
    pub origins: Vec<Origin<'ir>>,
    pub cycle: bool,
    pub truncated: bool,
}

#[derive(Debug, Serialize)]
pub struct CallOrigins<'ir> {
    pub expression: ExprId,
    pub callee: Trace<'ir>,
    pub receiver: Option<Trace<'ir>>,
}

/// Analysis belongs to one borrowed snapshot. The data-flow indices cannot
/// accidentally be paired with a newly simplified tree.
pub struct Values<'a, 'ir> {
    index: &'a Index<'ir>,
    flow: DataFlow,
    references: Vec<Option<&'a Reference<'ir>>>,
    properties: Vec<Option<&'a PropertyAccess>>,
}

impl<'ir> Index<'ir> {
    pub fn values(&self) -> Result<Values<'_, 'ir>> {
        let flow = self.dataflow()?;
        let mut references = vec![None; self.expressions.len()];
        for r in &self.references {
            references[r.expression.0] = Some(r);
        }
        let mut properties = vec![None; self.expressions.len()];
        for p in &self.properties {
            properties[p.expression.0] = Some(p);
        }
        Ok(Values {
            index: self,
            flow,
            references,
            properties,
        })
    }
}

impl<'ir> Values<'_, 'ir> {
    pub fn dataflow(&self) -> &DataFlow {
        &self.flow
    }

    /// Trace one expression, including arguments and property keys. The
    /// per-query limits prevent unbounded path enumeration through joins.
    pub fn trace(&self, expression: ExprId) -> Result<Trace<'ir>> {
        ensure!(
            expression.0 < self.index.expressions.len(),
            "expression outside analysis index"
        );
        self.follow(expression, &mut 4096)
    }

    /// Aligned with Index::calls. Failure to materialize all results does not
    /// prevent a consumer from querying individual expressions.
    pub fn call_origins(&self) -> Result<Vec<CallOrigins<'ir>>> {
        let mut remaining = 2_000_000;
        self.index
            .calls
            .iter()
            .map(|call| {
                Ok(CallOrigins {
                    expression: call.expression,
                    callee: self.follow(call.callee, &mut remaining)?,
                    receiver: call
                        .receiver
                        .map(|r| self.follow(r, &mut remaining))
                        .transpose()?,
                })
            })
            .collect()
    }

    fn follow(&self, id: ExprId, remaining: &mut usize) -> Result<Trace<'ir>> {
        let mut query = Query {
            values: self,
            result: Trace::default(),
            active: Vec::new(),
            definitions: Vec::new(),
            path: Vec::new(),
            fuel: 512,
            remaining,
        };
        query.visit(id)?;
        Ok(query.result)
    }
}

struct Query<'q, 'a, 'ir> {
    values: &'q Values<'a, 'ir>,
    result: Trace<'ir>,
    active: Vec<ExprId>,
    definitions: Vec<DefinitionId>,
    path: Vec<&'a PropertyAccess>,
    fuel: usize,
    remaining: &'q mut usize,
}

impl Query<'_, '_, '_> {
    fn charge(&mut self, cost: usize) -> Result<()> {
        *self.remaining = self
            .remaining
            .checked_sub(cost)
            .context("ir_value_limit: query budget")?;
        Ok(())
    }

    fn add(&mut self, id: ExprId, root: Root, binding: Option<BindingId>) -> Result<()> {
        self.charge(self.path.len() + self.definitions.len())?;
        let mut path = Vec::with_capacity(self.path.len());
        for access in self.path.iter().rev() {
            let name = match self.values.index.expressions[access.key.0].node {
                Expr::String(name) => Some(name.as_str()),
                _ => None,
            };
            path.push(Selector {
                property: access.expression,
                key: access.key,
                name,
            });
        }
        self.result.origins.push(Origin {
            root,
            expression: id,
            binding,
            definitions: self.definitions.iter().rev().copied().collect(),
            path,
        });
        Ok(())
    }

    fn visit(&mut self, id: ExprId) -> Result<()> {
        if self.fuel == 0 || self.active.len() >= 48 || self.result.origins.len() >= 32 {
            self.result.truncated = true;
            return Ok(());
        }
        self.charge(1)?;
        self.fuel -= 1;
        if self.active.contains(&id) {
            self.result.cycle = true;
            return Ok(());
        }
        let info = &self.values.index.expressions[id.0];
        if !self.values.flow.control.reachable[info.statement.0] {
            return self.add(id, Root::Unknown, None);
        }
        self.active.push(id);
        if let Some(access) = self.values.properties[id.0] {
            if access.access == Access::Delete {
                self.add(id, Root::Computed, None)?;
            } else if access.defined_value.is_some() {
                // The operation produces its receiver, not the property's value.
                self.visit(access.object)?;
            } else {
                self.path.push(access);
                self.visit(access.object)?;
                self.path.pop();
            }
        } else if let Some(reference) = self.values.references[id.0] {
            self.read(id, reference)?;
        } else {
            let root = match info.node {
                Expr::This => Root::This,
                Expr::GlobalObject => Root::GlobalObject,
                Expr::FunctionObject { value, .. }
                    if matches!(value.as_ref(), Expr::Class { .. }) =>
                {
                    Root::Class
                }
                Expr::FunctionObject { .. } => Root::Function,
                Expr::Class { .. } => Root::Class,
                Expr::Closure { .. } | Expr::Method { .. } => Root::Function,
                Expr::Call { callee, .. } if matches!(callee.as_ref(), Expr::Super) => {
                    Root::Constructed
                }
                Expr::New { .. }
                | Expr::ConstructWithArray { .. }
                | Expr::SuperSpread(_)
                | Expr::SuperForwardAllArgs => Root::Constructed,
                Expr::Call { .. } | Expr::CallWithReceiver { .. } | Expr::Apply { .. } => {
                    Root::CallResult
                }
                Expr::String(_)
                | Expr::Number(_)
                | Expr::BigInt(_)
                | Expr::Bool(_)
                | Expr::Null
                | Expr::Undefined
                | Expr::Array(_)
                | Expr::Object(_) => Root::Literal,
                _ => Root::Computed,
            };
            self.add(id, root, None)?;
        }
        self.active.pop();
        Ok(())
    }

    fn read(&mut self, id: ExprId, r: &Reference<'_>) -> Result<()> {
        if r.access == Access::Write {
            return self.add(id, Root::Unknown, r.binding);
        }
        let Some(binding) = r.binding else {
            return self.add(id, Root::ExternalName, None);
        };
        let tracking = self.values.flow.tracking[binding.0];
        if self.values.index.bindings[binding.0].kind == BindingKind::ClassName {
            return self.add(id, Root::Class, Some(binding));
        }
        if self.values.index.bindings[binding.0].kind == BindingKind::Import
            && tracking == Tracking::External
        {
            return self.add(id, Root::Import, Some(binding));
        }
        if tracking != Tracking::Local {
            return self.add(id, Root::Untracked(tracking), Some(binding));
        }
        let defs = &self.values.flow.reaching[id.0];
        if defs.is_empty() {
            return self.add(id, Root::Unknown, Some(binding));
        }
        for &d in defs {
            if self.result.truncated || self.result.origins.len() >= 32 || self.fuel == 0 {
                self.result.truncated = true;
                break;
            }
            self.definitions.push(d);
            let definition = &self.values.flow.definitions[d.0];
            match (definition.kind, definition.value) {
                (DefinitionKind::Parameter, _) => self.add(id, Root::Parameter, Some(binding))?,
                (_, Some(rhs)) => self.visit(rhs)?,
                _ => self.add(id, Root::Unknown, Some(binding))?,
            }
            self.definitions.pop();
        }
        Ok(())
    }
}
