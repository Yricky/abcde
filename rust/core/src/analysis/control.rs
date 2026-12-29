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
    /// A handler observes the pre-statement value of a written binding.
    /// An empty catch can resume at a multi-way iterator step. A return can
    /// also encounter distinct handlers while closing nested iterators.
    pub exceptional: Vec<StatementId>,
}

#[derive(Debug, Serialize)]
pub struct ControlFlow {
    /// One entry for each function in Index, including nested functions.
    pub entries: Vec<Option<StatementId>>,
    pub edges: Vec<Edges>,
    pub reachable: Vec<bool>,
}

#[derive(Clone, Copy, Default)]
struct Targets<'a> {
    next: &'a [StatementId],
    handler: &'a [StatementId],
    // A valid break can leave the function, whereas a misplaced break is invalid.
    break_to: Option<&'a [StatementId]>,
    continue_to: Option<&'a [StatementId]>,
    break_close: &'a [StatementId],
    return_close: &'a [StatementId],
}

struct Builder {
    // Used only while borrowing the unchanged tree, never serialized.
    ids: HashMap<*const Statement, StatementId>,
    edges: Vec<Edges>,
    remaining_edges: usize,
}

fn union(a: &[StatementId], b: &[StatementId]) -> Vec<StatementId> {
    let mut result = Vec::with_capacity(a.len() + b.len());
    result.extend_from_slice(a);
    result.extend_from_slice(b);
    result.sort_unstable();
    result.dedup();
    result
}

impl Builder {
    /// Return the possible entries to the block. Empty blocks inherit their
    /// continuation, including all outcomes of an implicit iterator step.
    fn body(&mut self, body: &[Statement], outer: Targets<'_>) -> Result<Vec<StatementId>> {
        let mut next = outer.next.to_vec();
        for stmt in body.iter().rev() {
            let targets = Targets {
                next: &next,
                ..outer
            };
            let id = self.ids[&ptr::from_ref(stmt)];
            let mut edges = Edges::default();
            if may_throw(&stmt.kind) {
                edges.exceptional.extend_from_slice(targets.handler);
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
                Stmt::While { body, .. } => {
                    let head = [id];
                    let inner = Targets {
                        next: &head,
                        break_to: Some(targets.next),
                        break_close: &[],
                        continue_to: Some(&head),
                        ..targets
                    };
                    edges.normal.extend(self.body(body, inner)?);
                    edges.normal.extend_from_slice(targets.next);
                }
                Stmt::ForOf { body, .. } | Stmt::ForIn { body, .. } => {
                    // Acquisition runs once. The implicit step can enter the
                    // body, finish, or throw after a completed body write.
                    if let Some(first) = body.first() {
                        edges.normal.push(self.ids[&ptr::from_ref(first)]);
                    }
                    edges.normal.extend_from_slice(targets.next);
                    let step = union(&edges.normal, targets.handler);
                    // Property enumeration has no IteratorClose. A return
                    // still unwinds any enclosing value iterators.
                    let on_close = if matches!(stmt.kind, Stmt::ForOf { .. }) {
                        targets.handler
                    } else {
                        &[]
                    };
                    let close = union(targets.return_close, on_close);
                    self.body(
                        body,
                        Targets {
                            next: &step,
                            continue_to: Some(&step),
                            break_to: Some(targets.next),
                            break_close: on_close,
                            return_close: &close,
                            ..targets
                        },
                    )?;
                }
                Stmt::Switch { cases, .. } => {
                    // Case bodies share one lexical scope and can fall through.
                    let mut fallthrough = targets.next.to_vec();
                    for (_, body) in cases.iter().rev() {
                        fallthrough = self.body(
                            body,
                            Targets {
                                next: &fallthrough,
                                break_to: Some(targets.next),
                                break_close: &[],
                                ..targets
                            },
                        )?;
                        // Empty cases share their successor with the next
                        // non-empty case or the no-match edge.
                        if !body.is_empty() {
                            edges.normal.extend_from_slice(&fallthrough);
                        }
                    }
                    edges.normal.extend_from_slice(targets.next);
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
                    edges.normal.extend(self.body(
                        body,
                        Targets {
                            handler: &handler,
                            ..targets
                        },
                    )?);
                }
                Stmt::Break => {
                    edges
                        .normal
                        .extend_from_slice(targets.break_to.context("misplaced break")?);
                    edges.exceptional.extend_from_slice(targets.break_close);
                }
                Stmt::Continue => edges
                    .normal
                    .extend_from_slice(targets.continue_to.context("misplaced continue")?),
                Stmt::Return(_) => edges.exceptional.extend_from_slice(targets.return_close),
                Stmt::Throw(_) => {}
                Stmt::Assign { .. }
                | Stmt::Destructure { .. }
                | Stmt::Let { .. }
                | Stmt::Expr(_) => edges.normal.extend_from_slice(targets.next),
            }
            for destinations in [&mut edges.normal, &mut edges.exceptional] {
                destinations.sort_unstable();
                destinations.dedup();
                self.remaining_edges = self
                    .remaining_edges
                    .checked_sub(destinations.len())
                    .context("ir_dataflow_limit: edge budget")?;
            }
            self.edges[id.0] = edges;
            next.clear();
            next.push(id);
        }
        Ok(next)
    }
}
// Unknown reads can be TDZ/global lookups. Even a simple assignment target
// can be an uninitialized binding. Extra exceptional edges are conservative.
fn may_throw(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Throw(_)
        | Stmt::Assign { .. }
        | Stmt::Destructure { .. }
        | Stmt::ForOf { .. }
        | Stmt::ForIn { .. } => true,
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
                | Expr::BigInt(_)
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
            remaining_edges: 1_000_000,
        };
        let mut entries = Vec::with_capacity(index.functions.len());
        let mut reachable = vec![false; n];
        for (f, function) in index.functions.iter().enumerate() {
            let mut work = builder.body(function.body, Targets::default())?;
            entries.push(work.first().copied());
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
                work.extend_from_slice(&edges.exceptional);
            }
        }
        Ok(Self {
            entries,
            edges: builder.edges,
            reachable,
        })
    }
}
