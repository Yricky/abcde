//! Ark queues specifier conversion in DynamicImportJob. Native import converts
//! before returning its Promise, so only proven primitive strings are currently
//! interchangeable. Keep facts local to a basic block and effect-free copies.
use std::collections::BTreeSet;

use anyhow::{Result, ensure};

use crate::{cfg::Graph, isa::Instruction};

pub(crate) fn verify(instructions: &[Instruction], graph: &Graph) -> Result<()> {
    for block in &graph.blocks {
        let mut string_acc = false;
        let mut string_regs = BTreeSet::new();
        for ins in &instructions[block.instructions.clone()] {
            match ins.name.strip_prefix("wide.").unwrap_or(&ins.name) {
                "lda.str" => string_acc = true,
                "lda" => string_acc = string_regs.contains(&ins.operand(0)?),
                "sta" => {
                    let reg = ins.operand(0)?;
                    string_regs.remove(&reg);
                    if string_acc {
                        string_regs.insert(reg);
                    }
                }
                "mov" => {
                    let dest = ins.operand(0)?;
                    let is_string = string_regs.contains(&ins.operand(1)?);
                    string_regs.remove(&dest);
                    if is_string {
                        string_regs.insert(dest);
                    }
                }
                "nop" => {}
                "dynamicimport" => {
                    ensure!(
                        string_acc,
                        "unsupported_dynamic_import_specifier: pc 0x{:x}: requires a proven string; Ark defers observable specifier coercion to its import job",
                        ins.offset
                    );
                    string_acc = false;
                    string_regs.clear();
                }
                _ => {
                    string_acc = false;
                    string_regs.clear();
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isa::{AccEffect, Operand, OperandKind};

    fn verify_ops(ops: &[(&str, &[i64])]) -> Result<()> {
        let instructions: Vec<_> = ops
            .iter()
            .enumerate()
            .map(|(pc, (name, args))| Instruction {
                offset: pc as u32,
                size: 1,
                name: (*name).into(),
                acc: AccEffect::None,
                operands: args
                    .iter()
                    .map(|&value| Operand {
                        name: "test".into(),
                        kind: OperandKind::Register,
                        value,
                    })
                    .collect(),
            })
            .collect();
        let graph = Graph::build(&instructions)?;
        verify(&instructions, &graph)
    }

    #[test]
    fn copies_are_proven_but_clobbers_joins_and_effects_invalidate_facts() {
        assert!(
            verify_ops(&[
                ("lda.str", &[]),
                ("sta", &[0]),
                ("mov", &[1, 0]),
                ("lda", &[1]),
                ("dynamicimport", &[]),
                ("return", &[])
            ])
            .is_ok()
        );
        for ops in [
            vec![
                ("lda.str", &[][..]),
                ("sta", &[0]),
                ("ldundefined", &[]),
                ("sta", &[0]),
                ("lda", &[0]),
                ("dynamicimport", &[]),
                ("return", &[]),
            ],
            vec![
                ("lda.str", &[][..]),
                ("sta", &[0]),
                ("mov", &[0, 1]),
                ("lda", &[0]),
                ("dynamicimport", &[]),
                ("return", &[]),
            ],
            vec![
                ("lda.str", &[][..]),
                ("jmp", &[1]),
                ("dynamicimport", &[]),
                ("return", &[]),
            ],
            vec![
                ("lda.str", &[][..]),
                ("dynamicimport", &[]),
                ("dynamicimport", &[]),
                ("return", &[]),
            ],
            vec![
                ("lda.str", &[][..]),
                ("sta", &[0]),
                ("callarg0", &[]),
                ("lda", &[0]),
                ("dynamicimport", &[]),
                ("return", &[]),
            ],
        ] {
            assert!(
                verify_ops(&ops)
                    .unwrap_err()
                    .to_string()
                    .contains("unsupported_dynamic_import_specifier")
            );
        }
    }
}
