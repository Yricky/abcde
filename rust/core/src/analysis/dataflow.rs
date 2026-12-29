//! Intraprocedural, statement-level may analyses. Definitions are committed
//! along normal edges. Destructuring may commit a prefix before throwing.
//! Binding identities come from the lexical index.
use super::{Access, BindingId, BindingKind, ExprId, Index, StatementId, control::ControlFlow};
use crate::{
    flow::WorkList,
    ir::{Expr, Stmt},
};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::{
    collections::{BTreeSet, HashSet},
    ptr,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Tracking {
    Local,
    External,
    Captured,
    BlockScoped,
    DynamicScope,
    NestedUpdate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct DefinitionId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DefinitionKind {
    Parameter,
    /// The declaration is in scope but has not run (TDZ).
    Uninitialized,
    Declaration,
    Assignment,
    /// The iterable expression is not a copy of any individual element.
    Destructure,
    Update,
}

#[derive(Debug, Serialize)]
pub struct Definition {
    pub binding: BindingId,
    pub kind: DefinitionKind,
    pub statement: Option<StatementId>,
    /// RHS expression, when the defined value is an explicit IR expression.
    pub value: Option<ExprId>,
    pub uses: Vec<ExprId>,
}

#[derive(Debug, Default, Serialize)]
pub struct Liveness {
    pub live_in: BTreeSet<BindingId>,
    /// Reads after this statement completes successfully.
    pub normal_out: BTreeSet<BindingId>,
    /// Reads of the pre-statement value on a throw.
    pub exceptional_out: BTreeSet<BindingId>,
}

#[derive(Debug, Serialize)]
pub struct DataFlow {
    pub control: ControlFlow,
    /// Indexed by BindingId. Only Local bindings are tracked.
    pub tracking: Vec<Tracking>,
    /// Indexed by StatementId.
    pub liveness: Vec<Liveness>,
    pub definitions: Vec<Definition>,
    /// Indexed by ExprId. Nonempty only for tracked, reachable reads.
    pub reaching: Vec<Vec<DefinitionId>>,
}

#[derive(Default)]
struct Transfer {
    reads: Vec<(BindingId, ExprId)>,
    writes: Vec<DefinitionId>,
}

impl Index<'_> {
    pub fn dataflow(&self) -> Result<DataFlow> {
        DataFlow::build(self)
    }
}

impl DataFlow {
    fn build(index: &Index<'_>) -> Result<Self> {
        let control = ControlFlow::build(index)?;
        let mut tracking = tracked_bindings(index);
        let n = index.statements.len();
        ensure!(
            index.expressions.len() <= 1_000_000,
            "ir_dataflow_limit: expression budget"
        );
        let mut entries = vec![Vec::new(); n];
        let mut transfers: Vec<Transfer> = (0..n).map(|_| Transfer::default()).collect();
        let mut definitions = Vec::new();
        let mut rhs = vec![None; n];
        for (id, expr) in index.expressions.iter().enumerate() {
            if expr.parent.is_none() {
                // The last top-level expression of an assignment is its RHS.
                rhs[expr.statement.0] = Some(ExprId(id));
            }
        }

        for r in &index.references {
            let Some(binding) = r.binding else {
                continue;
            };
            let expr = &index.expressions[r.expression.0];
            if r.access == Access::ReadWrite && tracking[binding.0] == Tracking::Local {
                let standalone = expr
                    .parent
                    .is_some_and(|p| index.expressions[p.0].parent.is_none())
                    && matches!(
                        index.statements[expr.statement.0].node.kind,
                        Stmt::Expr(Expr::Update { .. })
                    );
                if !standalone {
                    tracking[binding.0] = Tracking::NestedUpdate;
                }
            }
        }
        for (id, b) in index.bindings.iter().enumerate() {
            if tracking[id] != Tracking::Local {
                continue;
            }
            let Some(entry) = control.entries[b.function.0] else {
                continue;
            };
            let binding = BindingId(id);
            entries[entry.0].push(DefinitionId(definitions.len()));
            definitions.push(Definition {
                binding,
                kind: if b.declaration.is_some() {
                    DefinitionKind::Uninitialized
                } else {
                    DefinitionKind::Parameter
                },
                statement: None,
                value: None,
                uses: vec![],
            });
            if let Some(s) = b.declaration {
                transfers[s.0].writes.push(DefinitionId(definitions.len()));
                definitions.push(Definition {
                    binding,
                    kind: DefinitionKind::Declaration,
                    statement: Some(s),
                    value: rhs[s.0],
                    uses: vec![],
                });
            }
        }
        for r in &index.references {
            let Some(binding) = r.binding else {
                continue;
            };
            if tracking[binding.0] != Tracking::Local {
                continue;
            }
            let s = index.expressions[r.expression.0].statement;
            if r.access != Access::Write {
                transfers[s.0].reads.push((binding, r.expression));
            }
            if r.access != Access::Read {
                let pattern = matches!(index.statements[s.0].node.kind, Stmt::Destructure { .. });
                ensure!(
                    transfers[s.0].writes.is_empty() || pattern,
                    "unsupported_ir_flow: multiple writes"
                );
                transfers[s.0].writes.push(DefinitionId(definitions.len()));
                let (kind, value) = if pattern {
                    (DefinitionKind::Destructure, None)
                } else if r.access == Access::Write {
                    (DefinitionKind::Assignment, rhs[s.0])
                } else {
                    (DefinitionKind::Update, None)
                };
                definitions.push(Definition {
                    binding,
                    kind,
                    statement: Some(s),
                    value,
                    uses: vec![],
                });
            }
        }
        let liveness = liveness(&control, &transfers, &definitions)?;
        let mut result = Self {
            control,
            tracking,
            liveness,
            definitions,
            reaching: vec![vec![]; index.expressions.len()],
        };
        result.link_uses(&transfers, entries)?;
        Ok(result)
    }

    /// Propagate up to 64 definitions of one binding per walk. This avoids
    /// cloning a set at every edge and re-walking a large switch separately
    /// for each incoming definition. Only newly arrived bits are forwarded.
    /// No bitmap is proportional to statements times definitions.
    fn link_uses(&mut self, transfers: &[Transfer], entries: Vec<Vec<DefinitionId>>) -> Result<()> {
        let mut entry_of = vec![None; self.definitions.len()];
        for (i, defs) in entries.into_iter().enumerate() {
            for d in defs {
                entry_of[d.0] = Some(StatementId(i));
            }
        }
        let mut grouped = vec![vec![]; self.tracking.len()];
        for (i, d) in self.definitions.iter().enumerate() {
            grouped[d.binding.0].push(DefinitionId(i));
        }
        let mut work = WorkList::new(
            transfers.len(),
            8_000_000,
            "ir_dataflow_limit: reaching definitions",
        );
        let mut incoming = vec![0u64; transfers.len()];
        let mut sent = vec![0u64; transfers.len()];
        let mut touched = vec![];
        for (b, defs) in grouped.into_iter().enumerate() {
            let binding = BindingId(b);
            for group in defs.chunks(u64::BITS as usize) {
                let mut send = |work: &mut WorkList,
                                incoming: &mut [u64],
                                to: StatementId,
                                bits: u64|
                 -> Result<()> {
                    work.charge(1)?;
                    if incoming[to.0] & bits != bits
                        && self.liveness[to.0].live_in.contains(&binding)
                    {
                        if incoming[to.0] == 0 {
                            touched.push(to.0);
                        }
                        incoming[to.0] |= bits;
                        // A loop dispatch can have thousands of successors.
                        // Let short paths converge before broadcasting the
                        // next delta. The same work and edge bounds apply.
                        let edges = &self.control.edges[to.0];
                        if edges.normal.len() + edges.exceptional.len() > 2 {
                            work.defer(to.0);
                        } else {
                            work.push(to.0);
                        }
                    }
                    Ok(())
                };
                for (bit, d) in group.iter().enumerate() {
                    if let Some(entry) = entry_of[d.0] {
                        send(&mut work, &mut incoming, entry, 1 << bit)?;
                    } else if let Some(i) = self.definitions[d.0].statement
                        && self.control.reachable[i.0]
                    {
                        let edges = &self.control.edges[i.0];
                        for &to in &edges.normal {
                            send(&mut work, &mut incoming, to, 1 << bit)?;
                        }
                        // A later step or IteratorClose can throw after
                        // writing this element. Keep the prestate as well.
                        if self.definitions[d.0].kind == DefinitionKind::Destructure {
                            for &to in &edges.exceptional {
                                send(&mut work, &mut incoming, to, 1 << bit)?;
                            }
                        }
                    }
                }
                while let Some(i) = work.pop()? {
                    let delta = incoming[i] & !sent[i];
                    sent[i] = incoming[i];
                    let edges = &self.control.edges[i];
                    // A throw observes the previous value of a written binding.
                    for &to in &edges.exceptional {
                        send(&mut work, &mut incoming, to, delta)?;
                    }
                    if transfers[i].writes.len() > 1 {
                        work.charge(transfers[i].writes.len())?;
                    }
                    if transfers[i]
                        .writes
                        .iter()
                        .all(|w| self.definitions[w.0].binding != binding)
                    {
                        for &to in &edges.normal {
                            send(&mut work, &mut incoming, to, delta)?;
                        }
                    }
                }
                for i in touched.drain(..) {
                    let bits = std::mem::take(&mut incoming[i]);
                    sent[i] = 0;
                    work.charge(transfers[i].reads.len())?;
                    for &(read, expr) in &transfers[i].reads {
                        if read != binding {
                            continue;
                        }
                        work.charge(bits.count_ones() as usize)?;
                        let mut mask = bits;
                        while mask != 0 {
                            let d = group[mask.trailing_zeros() as usize];
                            mask &= mask - 1;
                            self.reaching[expr.0].push(d);
                            self.definitions[d.0].uses.push(expr);
                        }
                    }
                }
            }
        }
        for d in &mut self.definitions {
            d.uses.sort_unstable();
        }
        Ok(())
    }
}

// Known-scope function locals only. A block-scoped binding needs a fresh TDZ
// on each entry, even across loop iterations and switch fallthrough.
fn tracked_bindings(index: &Index<'_>) -> Vec<Tracking> {
    let mut dynamic = vec![false; index.functions.len()];
    for e in &index.expressions {
        if matches!(e.node,Expr::Call {callee,..} if matches!(callee.as_ref(),Expr::Name(name) if name=="eval"))
        {
            let mut owner = Some(index.statements[e.statement.0].function);
            while let Some(f) = owner {
                if std::mem::replace(&mut dynamic[f.0], true) {
                    break;
                }
                owner = index.functions[f.0].parent;
            }
        }
    }
    let roots: HashSet<_> = index
        .functions
        .iter()
        .flat_map(|f| f.body.iter().map(ptr::from_ref))
        .collect();
    index
        .bindings
        .iter()
        .map(|b| {
            if dynamic[b.function.0] {
                Tracking::DynamicScope
            } else if matches!(
                b.kind,
                BindingKind::Import
                    | BindingKind::OuterLexical
                    | BindingKind::OuterReadiness
                    | BindingKind::OuterModule
            ) {
                Tracking::External
            } else if b.captured {
                Tracking::Captured
            } else if matches!(
                b.kind,
                BindingKind::Catch | BindingKind::Iteration | BindingKind::ClassName
            ) || b
                .declaration
                .is_some_and(|s| !roots.contains(&ptr::from_ref(index.statements[s.0].node)))
            {
                Tracking::BlockScoped
            } else {
                Tracking::Local
            }
        })
        .collect()
}

fn liveness(
    control: &ControlFlow,
    transfers: &[Transfer],
    definitions: &[Definition],
) -> Result<Vec<Liveness>> {
    let n = transfers.len();
    let mut predecessors = vec![Vec::new(); n];
    let mut work = WorkList::new(n, 8_000_000, "ir_dataflow_limit: liveness");
    for (i, edges) in control.edges.iter().enumerate().rev() {
        if !control.reachable[i] {
            continue;
        }
        work.push(i);
        for target in edges.normal.iter().chain(&edges.exceptional) {
            predecessors[target.0].push(i);
        }
    }
    let mut live: Vec<Liveness> = (0..n).map(|_| Liveness::default()).collect();
    while let Some(i) = work.pop()? {
        let mut fact = Liveness::default();
        for target in &control.edges[i].normal {
            let next = &live[target.0].live_in;
            work.charge(1 + next.len())?;
            fact.normal_out.extend(next);
        }
        for target in &control.edges[i].exceptional {
            let next = &live[target.0].live_in;
            work.charge(1 + next.len())?;
            fact.exceptional_out.extend(next);
        }
        fact.live_in.clone_from(&fact.normal_out);
        for d in &transfers[i].writes {
            fact.live_in.remove(&definitions[d.0].binding);
        }
        fact.live_in.extend(&fact.exceptional_out);
        fact.live_in
            .extend(transfers[i].reads.iter().map(|(b, _)| *b));
        if live[i].live_in != fact.live_in {
            for &pred in &predecessors[i] {
                work.push(pred);
            }
        }
        live[i] = fact;
    }
    Ok(live)
}
