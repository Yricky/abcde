//! Receiver facts flow along ordinary edges and serialized handler dispatch.
//! At a loop header discard the changing values before checking the body.
use super::Value;
use crate::{cfg::Graph, exception::Dispatch, isa::Instruction};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Entry {
    pub ordinary: Vec<usize>,
    pub throws: Vec<usize>,
    pub latch: Option<usize>,
}

pub(super) struct Flow {
    pub entries: Vec<Entry>,
    pub starts: BTreeSet<u32>,
}

impl Flow {
    pub fn new(ins: &[Instruction], graph: &Graph) -> Result<Self> {
        let blocks = &graph.blocks;
        let mut entries: Vec<_> = (0..blocks.len()).map(|_| Entry::default()).collect();
        let mut starts = BTreeSet::from([blocks[0].offset]);
        let protected = !graph.throw_sites.is_empty();
        for (n, block) in blocks.iter().enumerate() {
            let last = &ins[block.instructions.end - 1];
            if (!protected || crate::cfg::is_jump(&last.name) || crate::cfg::is_exit(&last.name))
                && let Some(next) = blocks.get(n + 1)
            {
                starts.insert(next.offset);
            }
            for &next in &block.successors {
                if next != n + 1 || crate::cfg::is_jump(&last.name) {
                    starts.insert(blocks[next].offset);
                }
                if next > n {
                    entries[next].ordinary.push(n);
                } else {
                    ensure!(
                        protected && next != 0,
                        "unsupported_derived_control_flow: receiver proof requires forward-only control flow before initialization or without a protected region"
                    );
                    entries[next].latch = Some(n);
                }
            }
        }
        for site in &graph.throw_sites {
            let Dispatch::Handler(pc) = site.target else {
                continue;
            };
            let from = blocks.partition_point(|b| b.offset <= site.origin_pc) - 1;
            let to = blocks
                .binary_search_by_key(&pc, |b| b.offset)
                .ok()
                .context("unsupported_derived_control_flow: missing handler")?;
            let i = &ins[blocks[from].instructions.end - 1];
            // Each throwing instruction ends its block. No protected
            // operation may itself change a receiver register or its slot.
            ensure!(
                from < to
                    && i.offset == site.origin_pc
                    && !i.name.contains("supercall")
                    && !matches!(
                        i.name.as_str(),
                        "mov" | "sta" | "stlexvar" | "wide.stlexvar"
                    ),
                "unsupported_derived_control_flow: unproven exceptional receiver state"
            );
            starts.insert(pc);
            starts.insert(i.offset);
            entries[to].throws.push(from);
        }
        // Real O0 IteratorClose leaves some result checks unreachable.
        // Their outgoing edges must not inject an uninitialized receiver
        // into a live catch block. Reject a loop with no forward entry.
        let mut live = vec![false; entries.len()];
        for (n, entry) in entries.iter_mut().enumerate() {
            entry.ordinary.retain(|&p| live[p]);
            entry.throws.retain(|&p| live[p]);
            live[n] = n == 0 || entry.predecessors().next().is_some();
            ensure!(
                live[n] || entry.latch.is_none(),
                "unsupported_derived_control_flow: loop without forward entry"
            );
        }
        // Only one entry at the loop head. In particular an edge from
        // after the latch must not carry an unexamined write back into
        // the middle of this interval.
        let mut budget = 1_000_000usize;
        for (head, entry) in entries.iter().enumerate() {
            if let Some(last) = entry.latch {
                for inner in &entries[head + 1..=last] {
                    budget = budget
                        .checked_sub(1 + inner.ordinary.len() + inner.throws.len())
                        .context("constructor_dataflow_loop_budget")?;
                    ensure!(
                        inner.predecessors().all(|(p, _)| p >= head)
                            && inner.latch.is_none_or(|p| p <= last),
                        "unsupported_derived_control_flow: multiple loop entries"
                    );
                }
            }
        }
        Ok(Self { entries, starts })
    }
}

impl Entry {
    pub fn predecessors(&self) -> impl Iterator<Item = (usize, bool)> + '_ {
        self.ordinary
            .iter()
            .map(|&n| (n, false))
            .chain(self.throws.iter().map(|&n| (n, true)))
    }

    /// No operation other than super can introduce a new uninitialized
    /// receiver. Reject a loop that can change the epoch or overwrite a
    /// private alias. A surviving register is invariant over every latch.
    pub fn restrict_loop(
        &self,
        ins: &[Instruction],
        graph: &Graph,
        first: usize,
        registers: &mut BTreeMap<i64, Value>,
        acc: &mut Value,
        budget: &mut usize,
    ) -> Result<()> {
        let Some(last) = self.latch else {
            return Ok(());
        };
        let body = &ins[first..graph.blocks[last].instructions.end];
        *budget = budget
            .checked_sub(body.len())
            .context("constructor_dataflow_loop_budget")?;
        let private = |v| matches!(v, Value::This(0) | Value::Function);
        ensure!(
            !private(*acc),
            "unsupported_derived_control_flow: loop before initialization"
        );
        *acc = Value::Unknown;
        for i in body {
            ensure!(
                !i.name.contains("supercall"),
                "unsupported_derived_control_flow: super in loop"
            );
            if matches!(i.name.as_str(), "mov" | "sta") {
                ensure!(
                    !registers.remove(&i.operand(0)?).is_some_and(private),
                    "unsupported_derived_control_flow: private receiver alias changes in loop"
                );
            }
        }
        Ok(())
    }
}
