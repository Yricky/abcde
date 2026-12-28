//! Edges between structured IR statements. Bytecode blocks have already been
//! split, merged or duplicated by lowering, so instruction PCs are not IDs.
use super::{FunctionId, Index, StatementId};
use crate::ir::{Expr, Statement, Stmt};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{collections::HashMap, ptr};

#[derive(Clone, Debug, Default, Serialize)]
pub struct Edges {
    /// Successors reached after the statement has committed. Includes a
    /// handler reached if the subsequent implicit iterator step throws.
    pub normal: Vec<StatementId>,
    /// A handler observes the state before the throwing statement's final write.
    /// None means no in-function handler.
    pub exceptional: Option<StatementId>,
}

#[derive(Debug, Serialize)]
pub struct ControlFlow {
    /// One entry for each function in Index, including nested functions.
    pub entries: Vec<Option<StatementId>>,
    pub edges: Vec<Edges>,
    pub reachable: Vec<bool>,
}

#[derive(Clone, Copy, Default)]
struct Targets {
    next: Option<StatementId>,
    handler: Option<StatementId>,
    // A valid break can leave the function, whereas a misplaced break is invalid.
    break_to: Option<Option<StatementId>>,
    continue_to: Option<StatementId>,
}

struct Builder {
    // Used only while borrowing the unchanged tree, never serialized.
    ids: HashMap<*const Statement, StatementId>,
    backedges: HashMap<StatementId, Vec<StatementId>>,
    edges: Vec<Edges>,
}

impl Builder {
    fn body(&mut self, body: &[Statement], mut targets: Targets) -> Result<Option<StatementId>> {
        for stmt in body.iter().rev() {
            let id = self.ids[&ptr::from_ref(stmt)];
            let mut edges = Edges::default();
            if may_throw(&stmt.kind) {
                edges.exceptional = targets.handler;
            }
            match &stmt.kind {
                Stmt::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    edges.normal.extend(self.body(then_body, targets)?);
                    edges.normal.extend(self.body(else_body, targets)?);
                }
                // ForOf evaluates the source only on entry. Its backedges
                // are redirected past acquisition once the body is built.
                Stmt::ForOf { body, .. } | Stmt::While { body, .. } => {
                    let inner = Targets {
                        next: Some(id),
                        break_to: Some(targets.next),
                        continue_to: Some(id),
                        ..targets
                    };
                    edges.normal.extend(self.body(body, inner)?);
                    edges.normal.extend(targets.next);
                    if matches!(stmt.kind, Stmt::ForOf { .. }) {
                        // Every edge back to this node originates in this
                        // lexical body. Replace it with the possible outcomes
                        // of the next iterator step, including a post-write
                        // transfer to the handler. Skip empty-loop self edges.
                        edges.normal.retain(|&to| to != id);
                        for back in self.backedges.remove(&id).unwrap_or_default() {
                            let pred = &mut self.edges[back.0];
                            pred.normal.retain(|&to| to != id);
                            pred.normal.extend(&edges.normal);
                            pred.normal.extend(targets.handler);
                            pred.normal.sort_unstable();
                            pred.normal.dedup();
                            for &to in &pred.normal {
                                if to < id {
                                    self.backedges.entry(to).or_default().push(back);
                                }
                            }
                        }
                    }
                }
                Stmt::Switch { cases, .. } => {
                    // Case bodies share one lexical scope and can fall through.
                    let mut inner = Targets {
                        break_to: Some(targets.next),
                        ..targets
                    };
                    for (_, body) in cases.iter().rev() {
                        inner.next = self.body(body, inner)?;
                        edges.normal.extend(inner.next);
                    }
                    // No default in this IR. A non-matching discriminant exits.
                    edges.normal.extend(targets.next);
                }
                Stmt::Try {
                    body,
                    catch,
                    finally,
                } => {
                    // Pending abrupt completions would need distinct continuation
                    // edges through finally. Refuse to use incomplete flow facts.
                    ensure!(finally.is_empty(), "unsupported_ir_flow: finally");
                    let catch = catch
                        .as_ref()
                        .context("unsupported_ir_flow: try without handler")?;
                    let handler = self.body(&catch.body, targets)?;
                    edges
                        .normal
                        .extend(self.body(body, Targets { handler, ..targets })?);
                }
                Stmt::Break => edges
                    .normal
                    .extend(targets.break_to.context("misplaced break")?),
                Stmt::Continue => edges
                    .normal
                    .push(targets.continue_to.context("misplaced continue")?),
                Stmt::Return(_) | Stmt::Throw(_) => {}
                Stmt::Assign { .. } | Stmt::Let { .. } | Stmt::Expr(_) => {
                    edges.normal.extend(targets.next)
                }
            }
            edges.normal.sort_unstable();
            edges.normal.dedup();
            for &target in &edges.normal {
                if target < id {
                    self.backedges.entry(target).or_default().push(id);
                }
            }
            self.edges[id.0] = edges;
            targets.next = Some(id);
        }
        Ok(targets.next)
    }
}

// Unknown reads can be TDZ/global lookups. Even a simple assignment target
// can be an uninitialized binding. Extra exceptional edges are conservative.
fn may_throw(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Throw(_) | Stmt::Assign { .. } | Stmt::ForOf { .. } => true,
        Stmt::If { condition: e, .. }
        | Stmt::While { condition: e, .. }
        | Stmt::Switch { value: e, .. }
        | Stmt::Return(Some(e))
        | Stmt::Let { value: Some(e), .. }
        | Stmt::Expr(e) => !matches!(
            e,
            Expr::Undefined
                | Expr::Null
                | Expr::Number(_)
                | Expr::String(_)
                | Expr::Bool(_)
                | Expr::Closure { .. }
                | Expr::Method { .. }
                | Expr::NewTarget
        ),
        Stmt::Let { value: None, .. }
        | Stmt::Return(None)
        | Stmt::Break
        | Stmt::Continue
        | Stmt::Try { .. } => false,
    }
}

impl ControlFlow {
    pub fn build(index: &Index<'_>) -> Result<Self> {
        let n = index.statements.len();
        ensure!(n <= 250_000, "ir_dataflow_limit: statement budget");
        let mut builder = Builder {
            ids: index
                .statements
                .iter()
                .enumerate()
                .map(|(i, s)| (ptr::from_ref(s.node), StatementId(i)))
                .collect(),
            edges: vec![Edges::default(); n],
            backedges: HashMap::new(),
        };
        let mut entries = Vec::with_capacity(index.functions.len());
        let mut reachable = vec![false; n];
        for (f, function) in index.functions.iter().enumerate() {
            let first = builder.body(function.body, Targets::default())?;
            entries.push(first);
            let mut work: Vec<_> = first.into_iter().collect();
            while let Some(id) = work.pop() {
                ensure!(
                    index.statements[id.0].function == FunctionId(f),
                    "IR edge crosses function boundary"
                );
                if std::mem::replace(&mut reachable[id.0], true) {
                    continue;
                }
                let edges = &builder.edges[id.0];
                work.extend(edges.normal.iter().copied());
                work.extend(edges.exceptional);
            }
        }
        Ok(Self {
            entries,
            edges: builder.edges,
            reachable,
        })
    }
}
