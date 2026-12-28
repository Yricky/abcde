//! Definite integer immediates reaching a register at a bytecode PC.
//! Track only ACC and one queried register. Each can lose precision
//! once at a join. Unreachable states never contribute to a meet.
use super::{
    Dispatch, Effect, ExceptionLayout, Instruction, WorkList, effect, is_exit, is_jump, jump_target,
};
use crate::isa::AccEffect;
use anyhow::{Context, Result};

#[derive(Clone, Copy, Default, PartialEq)]
struct State {
    acc: Option<i64>,
    register: Option<i64>,
}

impl State {
    fn meet(self, other: Self) -> Self {
        Self {
            acc: self.acc.filter(|&v| other.acc == Some(v)),
            register: self.register.filter(|&v| other.register == Some(v)),
        }
    }
}

pub(crate) fn integer_at(
    instructions: &[Instruction],
    layout: &ExceptionLayout,
    query: u32,
    register: i64,
) -> Result<Option<i64>> {
    let pos = |pc| {
        instructions
            .binary_search_by_key(&pc, |i| i.offset)
            .ok()
            .context("invalid integer-proof boundary")
    };
    let target = pos(query)?;
    let mut entries = vec![None; instructions.len()];
    entries[0] = Some(State::default());
    let mut pending = WorkList::new(
        instructions.len(),
        instructions.len().saturating_mul(3),
        "integer_analysis_limit",
    );
    pending.push(0);
    while let Some(index) = pending.pop()? {
        let i = &instructions[index];
        let mut state = entries[index].unwrap();
        let mut send = |next: usize, incoming: State| {
            let joined = entries[next].map_or(incoming, |old| old.meet(incoming));
            if entries[next] != Some(joined) {
                entries[next] = Some(joined);
                pending.push(next);
            }
        };
        if effect(i) != Effect::Pure
            && let Dispatch::Handler(handler) = layout.dispatch(i.offset)
        {
            send(pos(handler)?, State { acc: None, ..state });
        }
        match i.name.as_str() {
            "ldai" => state.acc = Some(i.operand(0)?),
            "lda" => {
                state.acc = state
                    .register
                    .filter(|_| i.operand(0).ok() == Some(register))
            }
            "sta" if i.operand(0)? == register => state.register = state.acc,
            "mov" if i.operand(0)? == register && i.operand(1)? != register => {
                state.register = None
            }
            _ if matches!(i.acc, AccEffect::Write | AccEffect::ReadWrite) => state.acc = None,
            _ => {}
        }
        if is_jump(&i.name) {
            send(pos(jump_target(i)?)?, state);
        }
        if !is_exit(&i.name) && i.name != "jmp" && index + 1 < instructions.len() {
            send(index + 1, state);
        }
    }
    Ok(entries[target].and_then(|state| state.register))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isa::{Operand, OperandKind};

    fn instructions(ops: &[(&str, &[i64], AccEffect)]) -> Vec<Instruction> {
        ops.iter()
            .enumerate()
            .map(|(pc, (name, args, acc))| Instruction {
                offset: pc as u32,
                size: 1,
                name: (*name).into(),
                acc: *acc,
                operands: args
                    .iter()
                    .map(|&value| Operand {
                        name: "test".into(),
                        kind: OperandKind::Register,
                        value,
                    })
                    .collect(),
            })
            .collect()
    }

    #[test]
    fn later_clobber_is_safe_only_if_it_cannot_flow_back_to_the_query() {
        use AccEffect::*;
        let mut ops = instructions(&[
            ("ldai", &[1], Write),
            ("sta", &[3], Read),
            ("lda", &[3], Write),
            ("ldundefined", &[], Write),
            ("sta", &[3], Read),
            ("return", &[], Read),
        ]);
        let layout = ExceptionLayout::default();
        assert_eq!(integer_at(&ops, &layout, 2, 3).unwrap(), Some(1));
        ops[5].name = "jmp".into();
        ops[5].acc = None;
        ops[5].operands = vec![Operand {
            name: "target".into(),
            kind: OperandKind::Signed,
            value: -3,
        }];
        assert_eq!(integer_at(&ops, &layout, 2, 3).unwrap(), Option::None);
    }

    #[test]
    fn exceptional_edges_use_the_prestate_and_cannot_hide_a_clobber() {
        use AccEffect::*;
        let mut ops = instructions(&[
            ("ldai", &[1], Write),
            ("sta", &[3], Read),
            ("ldundefined", &[], Write),
            ("callarg0", &[], ReadWrite),
            ("sta", &[3], Read),
            ("return", &[], Read),
            ("lda", &[3], Write),
            ("return", &[], Read),
        ]);
        let layout = ExceptionLayout {
            regions: vec![crate::exception::Region {
                start: 3,
                end: 5,
                handler: 6,
                handler_end: 8,
            }],
        };
        // A thrown call cannot commit the following store; the handler keeps 1.
        assert_eq!(integer_at(&ops, &layout, 6, 3).unwrap(), Some(1));
        // Move the clobber before the throwing call: the same catch now sees unknown.
        ops[3].name = "sta".into();
        ops[3].acc = Read;
        ops[3].operands = vec![Operand {
            name: "register".into(),
            kind: OperandKind::Register,
            value: 3,
        }];
        ops[4].name = "callarg0".into();
        ops[4].acc = ReadWrite;
        ops[4].operands.clear();
        assert_eq!(integer_at(&ops, &layout, 6, 3).unwrap(), Option::None);
    }

    #[test]
    fn a_forward_path_bypassing_reinitialization_invalidates_the_join() {
        use AccEffect::*;
        let mut ops = instructions(&[
            ("ldai", &[1], Write),
            ("sta", &[3], Read),
            ("ldundefined", &[], Write),
            ("sta", &[3], Read),
            ("lda", &[9], Write),
            ("jeqz", &[3], Read),
            ("ldai", &[1], Write),
            ("sta", &[3], Read),
            ("lda", &[3], Write),
            ("return", &[], Read),
        ]);
        let layout = ExceptionLayout::default();
        assert_eq!(integer_at(&ops, &layout, 8, 3).unwrap(), Option::None);
        ops[5].name = "nop".into();
        ops[5].acc = None;
        ops[5].operands.clear();
        assert_eq!(integer_at(&ops, &layout, 8, 3).unwrap(), Some(1));
    }
}
