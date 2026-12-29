//! Ordinary control-flow edges remain separate from instruction-origin exception edges.
use crate::isa::Instruction;
use anyhow::{Result, bail, ensure};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize)]
pub struct Block {
    pub offset: u32,
    pub instructions: std::ops::Range<usize>,
    pub successors: Vec<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Graph {
    pub blocks: Vec<Block>,
    pub throw_sites: Vec<ThrowSite>,
}
#[derive(Clone, Debug, Serialize)]
pub struct ThrowSite {
    pub origin_pc: u32,
    pub target: crate::exception::Dispatch,
}

pub fn is_jump(name: &str) -> bool {
    name.starts_with('j')
}
pub fn is_exit(name: &str) -> bool {
    matches!(name, "return" | "returnundefined" | "throw")
}

pub fn jump_target(i: &Instruction) -> Result<u32> {
    let relative = i
        .operands
        .last()
        .ok_or_else(|| anyhow::anyhow!("jump without operand"))?
        .value;
    u32::try_from(i64::from(i.offset) + relative).map_err(Into::into)
}

impl Graph {
    pub fn build(instructions: &[Instruction]) -> Result<Self> {
        Self::build_with_layout(instructions, &crate::exception::ExceptionLayout::default())
    }
    pub fn build_with_layout(
        instructions: &[Instruction],
        layout: &crate::exception::ExceptionLayout,
    ) -> Result<Self> {
        Self::build_with_effects(instructions, layout, crate::effects::effect, true)
    }
    pub(crate) fn build_for_discovery(
        instructions: &[Instruction],
        layout: &crate::exception::ExceptionLayout,
    ) -> Result<Self> {
        // Discovery can skip fallthrough splits for exceptions that leave
        // the frame. Preserve the throw PC, all handler edges and every
        // branch target without storing a lexical state for each such PC.
        Self::build_with_effects(
            instructions,
            layout,
            crate::effects::discovery_effect,
            false,
        )
    }
    fn build_with_effects(
        instructions: &[Instruction],
        layout: &crate::exception::ExceptionLayout,
        effects: fn(&Instruction) -> crate::effects::Effect,
        split_propagating: bool,
    ) -> Result<Self> {
        ensure!(!instructions.is_empty(), "empty code");
        let positions: BTreeMap<_, _> = instructions
            .iter()
            .enumerate()
            .map(|(n, i)| (i.offset, n))
            .collect();
        let mut starts = BTreeSet::from([0usize]);
        let mut throw_sites = Vec::new();
        for r in &layout.regions {
            for offset in [r.start, r.end, r.handler] {
                if let Some(&index) = positions.get(&offset) {
                    starts.insert(index);
                }
            }
        }
        for (n, i) in instructions.iter().enumerate() {
            if !layout.regions.is_empty() {
                let effect = effects(i);
                let target = layout.dispatch(i.offset);
                ensure!(
                    target == crate::exception::Dispatch::Propagate
                        || effect != crate::effects::Effect::Unproven,
                    "unsupported_exception_region: unproven protected opcode {} at 0x{:x}",
                    i.name,
                    i.offset
                );
                // Unknown effects outside a protected interval remain barriers:
                // a structural success epilogue must never pull them into try.
                if effect != crate::effects::Effect::Pure {
                    ensure!(
                        throw_sites.len() < 4096,
                        "unsupported_exception_region: throw-site budget"
                    );
                    throw_sites.push(ThrowSite {
                        origin_pc: i.offset,
                        target,
                    });
                    if (split_propagating || target != crate::exception::Dispatch::Propagate)
                        && n + 1 < instructions.len()
                    {
                        starts.insert(n + 1);
                    }
                }
            }
            if is_jump(&i.name) {
                let target = jump_target(i)?;
                let index = positions.get(&target).ok_or_else(|| {
                    anyhow::anyhow!(
                        "jump at 0x{:x} targets non-instruction 0x{target:x}",
                        i.offset
                    )
                })?;
                starts.insert(*index);
            }
            if (is_jump(&i.name) || is_exit(&i.name)) && n + 1 < instructions.len() {
                starts.insert(n + 1);
            }
            ensure!(starts.len() <= 4096, "method exceeds 4096 basic blocks");
        }
        let starts: Vec<_> = starts.into_iter().collect();
        ensure!(starts.len() <= 4096, "method exceeds 4096 basic blocks");
        let block_at: BTreeMap<_, _> = starts
            .iter()
            .enumerate()
            .map(|(n, &i)| (instructions[i].offset, n))
            .collect();
        let mut blocks = Vec::new();
        for (n, &start) in starts.iter().enumerate() {
            let end = starts.get(n + 1).copied().unwrap_or(instructions.len());
            let last = &instructions[end - 1];
            let mut successors = Vec::new();
            if is_jump(&last.name) {
                successors.push(block_at[&jump_target(last)?]);
            }
            if !is_exit(&last.name) && last.name != "jmp" {
                if n + 1 == starts.len() {
                    bail!("code falls off the end at 0x{:x}", last.offset);
                }
                successors.push(n + 1);
            }
            blocks.push(Block {
                offset: instructions[start].offset,
                instructions: start..end,
                successors,
            });
        }
        Ok(Self {
            blocks,
            throw_sites,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isa::Isa;
    #[test]
    fn rejects_jump_into_operand() {
        let instructions = Isa::load().unwrap().decode(&[0x4d, 1, 0x65]).unwrap();
        assert!(
            Graph::build(&instructions)
                .unwrap_err()
                .to_string()
                .contains("non-instruction")
        );
    }
    #[test]
    fn creates_loop_edge() {
        let ins = Isa::load()
            .unwrap()
            .decode(&[0x02, 0x51, 0xff, 0x65])
            .unwrap();
        let cfg = Graph::build(&ins).unwrap();
        assert_eq!(cfg.blocks[0].successors, vec![0, 1]);
    }
}
