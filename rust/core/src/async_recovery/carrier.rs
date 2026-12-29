//! Definite and possible aliases of the private async function object.
//! A throwing instruction transfers its register prestate. A local reused
//! for ordinary values ceases to be an alias only after a committed write.
use crate::{
    cfg::{is_exit, is_jump, jump_target},
    effects::{Effect, effect},
    exception::{Dispatch, ExceptionLayout},
    flow::{WorkList, reads_register, writes_register},
    isa::Instruction,
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

#[derive(Clone)]
struct Aliases {
    definite: BTreeSet<i64>,
    possible: BTreeSet<i64>,
}
impl Aliases {
    fn join(&mut self, other: &Self) -> bool {
        let sizes = (self.definite.len(), self.possible.len());
        self.definite.retain(|r| other.definite.contains(r));
        self.possible.extend(&other.possible);
        sizes != (self.definite.len(), self.possible.len())
    }
    fn store(&mut self, dest: i64, alias: bool) {
        if alias {
            self.possible.insert(dest);
            self.definite.insert(dest);
        } else {
            self.possible.remove(&dest);
            self.definite.remove(&dest);
        }
    }
}

#[derive(Default)]
pub(super) struct Proof {
    pub removed: BTreeSet<u32>,
    // These operations have no input state. Do not report them as
    // verified copies or use them to prove a live reject carrier.
    pub dead: BTreeSet<u32>,
    pub ordinary: BTreeSet<u32>,
    pub resolves: BTreeSet<u32>,
    /// These private reads still need the complete await sequence proof.
    pub resume_reads: BTreeSet<u32>,
}

pub(super) fn copies(
    body: &[Instruction],
    layout: &ExceptionLayout,
    carrier: i64,
    reject: i64,
    handler: u32,
    locals: u32,
    limit: i64,
) -> Result<Proof> {
    let mut entries = vec![None; body.len()];
    entries[0] = Some(Aliases {
        definite: BTreeSet::from([carrier]),
        possible: BTreeSet::from([carrier]),
    });
    let mut work = WorkList::new(body.len(), 2_000_000, "async_analysis_limit");
    work.push(0);
    let mut proof = Proof::default();
    while let Some(at) = work.pop()? {
        let i = &body[at];
        let mut state = entries[at].as_ref().unwrap().clone();
        work.charge(state.possible.len())?;
        let mut send = |pc: u32, state: &Aliases| -> Result<()> {
            let to = body
                .binary_search_by_key(&pc, |i| i.offset)
                .ok()
                .context("async carrier edge outside body")?;
            let changed = if let Some(old) = &mut entries[to] {
                old.join(state)
            } else {
                entries[to] = Some(state.clone());
                true
            };
            if changed {
                work.push(to);
            }
            Ok(())
        };
        if effect(i) != Effect::Pure
            && let Dispatch::Handler(target) = layout.dispatch(i.offset)
        {
            if target == handler {
                ensure!(
                    state.definite.contains(&reject),
                    "pc 0x{:x}: reject carrier alias is not definitely initialized",
                    i.offset
                );
            } else {
                send(target, &state)?;
            }
        }
        if !state.possible.contains(&carrier) {
            proof.ordinary.insert(i.offset);
        } else {
            proof.ordinary.remove(&i.offset);
        }
        if i.name == "mov" {
            let (dest, source) = (i.operand(0)?, i.operand(1)?);
            let alias = state.definite.contains(&source);
            ensure!(
                alias == state.possible.contains(&source) && (alias || dest != reject),
                "pc 0x{:x}: ambiguous or clobbered async carrier copy",
                i.offset
            );
            if alias {
                ensure!(
                    (0..i64::from(locals)).contains(&dest),
                    "pc 0x{:x}: async carrier escapes to argument",
                    i.offset
                );
                proof.removed.insert(i.offset);
            }
            state.store(dest, alias);
        } else if i.name == "asyncfunctionresolve" {
            ensure!(
                state.definite.contains(&i.operand(0)?),
                "pc 0x{:x}: resolve uses an unproven carrier",
                i.offset
            );
            proof.resolves.insert(i.offset);
        } else {
            // The optimizer may resume via a local copy in a handler,
            // after the original carrier slot has been reused. Collect
            // exact private reads and require the protocol verifier to
            // consume all of them, including both reloads in every await.
            let mut private_read = false;
            for &r in &state.possible {
                if reads_register(i, r, limit)? {
                    ensure!(
                        matches!(
                            i.name.as_str(),
                            "asyncfunctionawaituncaught" | "suspendgenerator" | "lda"
                        ) && state.definite.contains(&r)
                            && i.operand(0)? == r,
                        "pc 0x{:x}: async carrier spill escapes",
                        i.offset
                    );
                    private_read = true;
                    proof.resume_reads.insert(i.offset);
                }
            }
            ensure!(
                (private_read || !reads_register(i, reject, limit)?) && !writes_register(i, reject),
                "pc 0x{:x}: async carrier clobber or exposure",
                i.offset
            );
            if i.name == "sta" {
                state.store(i.operand(0)?, false);
            }
        }
        if is_jump(&i.name) {
            send(jump_target(i)?, &state)?;
        }
        if !is_exit(&i.name) && i.name != "jmp" {
            send(
                body.get(at + 1)
                    .context("fallthrough to reject handler")?
                    .offset,
                &state,
            )?;
        }
    }
    // An IteratorClose footer can be dead when every throw in the
    // body reaches an inner catch, or when the body is pure. Only
    // local refreshes may be erased after the complete edge traversal.
    let mut dead_close = vec![false; body.len()];
    if body.iter().any(|i| i.name == "getiterator") {
        for region in &layout.regions {
            if let Some(range) = crate::iteration::close_range(body, region.handler)
                && entries[range.clone()].iter().all(Option::is_none)
            {
                dead_close[range].fill(true);
            }
        }
    }
    for (at, (i, state)) in body.iter().zip(entries).enumerate() {
        if state.is_none() {
            if i.name == "mov" && dead_close[at] {
                let (to, from) = (i.operand(0)?, i.operand(1)?);
                let local = 0..i64::from(locals);
                if local.contains(&to)
                    && local.contains(&from)
                    && (to == reject || to == carrier || from == carrier)
                    && from != reject
                {
                    proof.dead.insert(i.offset);
                    continue;
                }
            }
            ensure!(
                !reads_register(i, reject, limit)? && !writes_register(i, reject),
                "pc 0x{:x}: unreachable reject alias operation",
                i.offset
            );
        }
    }
    Ok(proof)
}

/// O2 refreshes a user handler's saved registers at every potentially
/// throwing opcode. A refresh within the removed await protocol must be
/// redundant even if native rejection jumps directly from the first PC.
#[allow(clippy::too_many_arguments)]
pub(super) fn verify_refreshes(
    instructions: &[Instruction],
    layout: &ExceptionLayout,
    index: usize,
    span: &[Instruction],
    private_copies: &BTreeSet<u32>,
    scratch: [i64; 3],
    code: &crate::abc::Code,
    equalities: &std::cell::OnceCell<Option<crate::flow::copies::Equalities>>,
) -> Result<()> {
    let locals = i64::from(code.num_vregs);
    let limit = locals + i64::from(code.num_args);
    let mut refreshes = BTreeSet::new();
    let mode = scratch[2];
    let mut mode_overwritten = false;
    for i in span {
        // O2 can refresh a handler snapshot from the old local up
        // to the mode store. Require the same entry equality below.
        mode_overwritten |= writes_register(i, mode);
        if i.name != "mov" || private_copies.contains(&i.offset) {
            continue;
        }
        let pair = (i.operand(0)?, i.operand(1)?);
        ensure!(
            (0..locals).contains(&pair.0)
                && ((0..locals).contains(&pair.1) || (locals + 2..limit).contains(&pair.1))
                && !scratch.contains(&pair.0)
                && (!scratch.contains(&pair.1) || (pair.1 == mode && !mode_overwritten)),
            "pc 0x{:x}: refresh aliases resume scratch",
            i.offset
        );
        refreshes.insert(pair);
    }
    if refreshes.is_empty() {
        return Ok(());
    }
    let mut begin = index;
    while begin > 0 && instructions[begin - 1].name == "mov" {
        begin -= 1;
    }
    let direct_entry = instructions[begin].offset..=instructions[index].offset;
    for i in instructions.iter().filter(|i| is_jump(&i.name)) {
        let pc = jump_target(i)?;
        ensure!(
            !direct_entry.contains(&pc) || pc == instructions[begin].offset,
            "branch bypasses await snapshots"
        );
    }
    ensure!(
        layout
            .regions
            .iter()
            .all(|r| !direct_entry.contains(&r.handler) || r.handler == instructions[begin].offset),
        "handler bypasses await snapshots"
    );
    let targets = refreshes.iter().map(|&(r, _)| r).collect::<BTreeSet<_>>();
    let sources = refreshes.iter().map(|&(_, r)| r).collect::<BTreeSet<_>>();
    ensure!(
        targets.len() == refreshes.len() && refreshes.iter().all(|&(_, r)| !targets.contains(&r)),
        "dependent await refreshes"
    );
    for i in &instructions[begin..index] {
        let pair = (i.operand(0)?, i.operand(1)?);
        if targets.contains(&pair.0) {
            ensure!(refreshes.remove(&pair), "conflicting await snapshot");
        } else {
            ensure!(
                !sources.contains(&pair.0),
                "await snapshot source overwritten"
            );
        }
    }
    // A snapshot can also precede argument evaluation or a branch.
    // Do not infer equality from a refresh after suspension: a rejection
    // can arrive directly at the catch with the original register values.
    if !refreshes.is_empty() {
        let proof = equalities.get_or_init(|| {
            crate::flow::copies::Equalities::before_await(instructions, layout, limit).ok()
        });
        ensure!(
            proof
                .as_ref()
                .is_some_and(|p| refreshes.iter().all(|&(a, b)| p.contains(index, a, b))),
            "missing dominating await snapshot"
        );
    }
    Ok(())
}
