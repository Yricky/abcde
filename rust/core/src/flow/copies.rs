//! Definite register equality for compiler-generated exception snapshots.
//! Each pair is a must fact. Intersecting at joins retains e.g. a == b
//! even if a different third register represents the class on each path.
//! Do not infer equality from constants or repeated instruction PCs.
use super::{
    Dispatch, Effect, ExceptionLayout, Instruction, WorkList, effect, is_exit, is_jump, jump_target,
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

type Pairs = BTreeSet<(i64, i64)>;

fn pair(a: i64, b: i64) -> (i64, i64) {
    (a.min(b), a.max(b))
}

fn store(state: &mut Pairs, dst: i64, src: Option<i64>) {
    if src == Some(dst) {
        return;
    }
    state.retain(|&(a, b)| a != dst && b != dst);
    if let Some(src) = src {
        let aliases = state
            .iter()
            .filter_map(|&(a, b)| {
                if a == src {
                    Some(pair(dst, b))
                } else if b == src {
                    Some(pair(dst, a))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        state.extend(aliases);
        state.insert(pair(src, dst));
    }
}

/// An ordinary receiver is a register source, subject to the same
/// kill and join rules. Arrows, module entry and derived constructors
/// cannot acquire a receiver proof through snapshot handling.
pub(crate) fn ordinary_receiver(method: &crate::abc::Method, ins: &[Instruction]) -> bool {
    matches!(method.function_kind(), 0 | 1 | 4)
        && method.name != "func_main_0"
        && !ins.iter().any(|i| i.name.contains("super"))
}

/// Return redundant mov positions only after reaching a fixed point.
/// A throwing opcode delivers its register prestate to the first handler.
/// Unknown operations forget every equality, including on exceptional edges.
pub(crate) fn redundant(
    ins: &[Instruction],
    layout: &ExceptionLayout,
    locals: i64,
    limit: i64,
    allow_receiver: bool,
) -> Result<BTreeSet<usize>> {
    ensure!(
        !ins.is_empty() && ins.len() <= 16_384,
        "copy proof length budget"
    );
    let mut entries = vec![None; ins.len()];
    entries[0] = Some(Pairs::new());
    let mut work = WorkList::new(ins.len(), 500_000, "register equality");
    work.push(0);
    while let Some(at) = work.pop()? {
        let i = &ins[at];
        let mut state = entries[at].as_ref().unwrap().clone();
        work.charge(state.len())?;
        let mut send = |pc: u32, facts: &Pairs| -> Result<()> {
            let to = ins
                .binary_search_by_key(&pc, |i| i.offset)
                .ok()
                .context("copy proof edge")?;
            let changed = if let Some(old) = &mut entries[to] {
                work.charge(old.len())?;
                let n = old.len();
                old.retain(|p| facts.contains(p));
                n != old.len()
            } else {
                entries[to] = Some(facts.clone());
                true
            };
            if changed {
                work.push(to);
            }
            Ok(())
        };
        let effect = effect(i);
        if effect == Effect::Unproven {
            state.clear();
        }
        if effect != Effect::Pure
            && let Dispatch::Handler(pc) = layout.dispatch(i.offset)
        {
            send(pc, &state)?;
        }
        match i.name.strip_prefix("wide.").unwrap_or(&i.name) {
            "sta" => store(&mut state, i.operand(0)?, None),
            "mov" => {
                let (dst, src) = (i.operand(0)?, i.operand(1)?);
                ensure!(
                    (0..limit).contains(&dst) && (0..limit).contains(&src),
                    "copy register range"
                );
                store(&mut state, dst, Some(src));
                ensure!(state.len() <= 512, "copy proof class budget");
            }
            _ => {}
        }
        if is_jump(&i.name) {
            send(jump_target(i)?, &state)?;
        }
        if !is_exit(&i.name) && i.name != "jmp" {
            send(
                ins.get(at + 1).context("copy proof fallthrough")?.offset,
                &state,
            )?;
        }
    }
    let mut proven = BTreeSet::new();
    for (p, i) in ins.iter().enumerate().filter(|(_, i)| i.name == "mov") {
        let (dst, src) = (i.operand(0)?, i.operand(1)?);
        // Restoring a parameter or ordinary receiver from a local can
        // also be redundant. Require equality on every incoming edge.
        if ((0..locals).contains(&dst)
            || (((locals + 3..limit).contains(&dst) || allow_receiver && dst == locals + 2)
                && (0..locals).contains(&src)))
            && ((0..locals).contains(&src)
                || (locals + 3..limit).contains(&src)
                || (allow_receiver && src == locals + 2))
            && entries[p]
                .as_ref()
                .is_some_and(|e| e.contains(&pair(dst, src)))
        {
            proven.insert(p);
        }
    }
    Ok(proven)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        exception::Region,
        isa::{AccEffect, Operand, OperandKind},
    };

    fn redundant_at(ops: &[(&str, &[i64])], regions: Vec<Region>) -> Vec<usize> {
        let code = ops
            .iter()
            .enumerate()
            .map(|(n, &(op, values))| Instruction {
                name: op.into(),
                offset: n as u32,
                size: 1,
                acc: AccEffect::None,
                operands: values
                    .iter()
                    .map(|&value| Operand {
                        name: String::new(),
                        kind: OperandKind::Register,
                        value,
                    })
                    .collect(),
            })
            .collect::<Vec<_>>();
        redundant(&code, &ExceptionLayout { regions }, 5, 10, false)
            .unwrap()
            .into_iter()
            .collect()
    }

    #[test]
    fn intersection_survives_different_representatives_and_loses_killed_relations() {
        assert_eq!(
            redundant_at(
                &[
                    ("mov", &[0, 1]),
                    ("jnez", &[4]),
                    ("mov", &[2, 0]),
                    ("sta", &[0]),
                    ("jmp", &[2]),
                    ("mov", &[2, 1]),
                    ("mov", &[1, 2]),
                    ("mov", &[0, 2]),
                    ("return", &[])
                ],
                vec![]
            ),
            [6]
        );
        // The first visit to 1 sees equal values. The loop backedge destroys
        // that fact. An optimistic work-list result must never escape.
        assert!(
            redundant_at(
                &[
                    ("mov", &[0, 1]),
                    ("mov", &[0, 1]),
                    ("sta", &[1]),
                    ("jnez", &[-2]),
                    ("return", &[])
                ],
                vec![]
            )
            .is_empty()
        );
    }

    #[test]
    fn exceptional_entries_use_throw_prestates_and_first_matching_handler() {
        let region = |start, handler| Region {
            start,
            end: 4,
            handler,
            handler_end: handler + 2,
        };
        let ops: &[(&str, &[i64])] = &[
            ("mov", &[0, 1]),
            ("callarg0", &[]),
            ("sta", &[1]),
            ("callarg0", &[]),
            ("return", &[]),
            ("mov", &[0, 1]),
            ("return", &[]),
            ("mov", &[0, 1]),
            ("return", &[]),
        ];
        assert!(redundant_at(ops, vec![region(1, 5)]).is_empty());
        assert_eq!(redundant_at(ops, vec![region(3, 7), region(1, 5)]), [5]);
        assert!(redundant_at(ops, vec![region(1, 5), region(3, 7)]).is_empty());
    }
}
