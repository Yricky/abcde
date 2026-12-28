//! Decode ABC instructions directly from the repository's ISA schema.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Pinned schema shared by the decoder and the metadata browser.
pub(crate) const SCHEMA: &str = include_str!("../resources/isa-24.json");

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum OperandKind {
    Register,
    Signed,
    Unsigned,
    Float,
    StringId,
    MethodId,
    LiteralId,
}
#[derive(Debug, Clone, Serialize)]
pub struct Operand {
    pub name: String,
    pub kind: OperandKind,
    pub value: i64,
}
#[derive(Debug, Clone, Serialize)]
pub struct Instruction {
    pub offset: u32,
    pub size: u32,
    pub name: String,
    pub operands: Vec<Operand>,
    pub acc: AccEffect,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum AccEffect {
    None,
    Read,
    Write,
    ReadWrite,
}
impl Instruction {
    pub fn operand(&self, index: usize) -> Result<i64> {
        self.operands
            .get(index)
            .map(|o| o.value)
            .with_context(|| format!("{} lacks operand {index}", self.name))
    }
}
#[derive(Debug)]
pub struct Isa {
    pub version: String,
    prefixes: HashSet<u8>,
    formats: HashMap<u16, Format>,
}
#[derive(Debug)]
struct Format {
    name: String,
    size: usize,
    operands: Vec<Field>,
    acc: AccEffect,
}
#[derive(Debug)]
struct Field {
    name: String,
    kind: OperandKind,
    bit_offset: usize,
    bits: usize,
}
#[derive(Deserialize)]
struct Schema {
    version: String,
    prefixes: Vec<Prefix>,
    groups: Vec<Group>,
}
#[derive(Deserialize)]
struct Prefix {
    name: String,
    opcode_idx: u8,
}
#[derive(Deserialize)]
struct Group {
    instructions: Vec<SchemaInstruction>,
}
#[derive(Deserialize)]
struct SchemaInstruction {
    sig: String,
    prefix: Option<String>,
    opcode_idx: Vec<u8>,
    format: Vec<String>,
    acc: String,
}

impl Isa {
    pub fn load() -> Result<Self> {
        let schema: Schema = serde_json::from_str(SCHEMA)?;
        let prefix_codes: HashMap<_, _> = schema
            .prefixes
            .iter()
            .map(|p| (p.name.as_str(), p.opcode_idx))
            .collect();
        let prefixes = prefix_codes.values().copied().collect();
        let mut formats = HashMap::new();
        for group in &schema.groups {
            for instruction in &group.instructions {
                let mut sig = instruction.sig.split_whitespace();
                let name = sig.next().context("missing instruction name")?;
                let args: Vec<_> = sig.map(|s| s.trim_end_matches(',')).collect();
                ensure!(
                    instruction.opcode_idx.len() == instruction.format.len(),
                    "opcode/format mismatch in {name}"
                );
                for (&opcode, format) in instruction.opcode_idx.iter().zip(&instruction.format) {
                    let prefix = instruction
                        .prefix
                        .as_ref()
                        .map(|s| {
                            prefix_codes
                                .get(s.as_str())
                                .copied()
                                .context("unknown prefix")
                        })
                        .transpose()?;
                    let key =
                        prefix.map_or(opcode as u16, |p| (u16::from(p) << 8) | u16::from(opcode));
                    let mut bit_offset = 0;
                    let mut operands = Vec::new();
                    let mut parts = format.split('_');
                    while let Some(part) = parts.next() {
                        match part {
                            "pref" | "op" => bit_offset += 8,
                            "none" => {}
                            _ => {
                                let bits: usize =
                                    parts.next().context("missing operand width")?.parse()?;
                                ensure!(
                                    matches!(bits, 4 | 8 | 16 | 32 | 64),
                                    "unsupported operand width {bits}"
                                );
                                let sig = args
                                    .get(operands.len())
                                    .context("missing operand signature")?;
                                let kind = if part.starts_with('v') {
                                    OperandKind::Register
                                } else if part.starts_with("id") {
                                    match *sig {
                                        "string_id" => OperandKind::StringId,
                                        "method_id" => OperandKind::MethodId,
                                        "literalarray_id" => OperandKind::LiteralId,
                                        _ => bail!("unknown ID kind {sig}"),
                                    }
                                } else if part.starts_with("imm") {
                                    match sig.split(':').nth(1).and_then(|s| s.chars().next()) {
                                        Some('i') => OperandKind::Signed,
                                        Some('u') => OperandKind::Unsigned,
                                        Some('f') => OperandKind::Float,
                                        _ => bail!("unknown immediate kind {sig}"),
                                    }
                                } else {
                                    bail!("unknown format component {part}")
                                };
                                operands.push(Field {
                                    name: sig.split(':').next().unwrap().to_owned(),
                                    kind,
                                    bit_offset,
                                    bits,
                                });
                                bit_offset += bits;
                            }
                        }
                    }
                    ensure!(
                        operands.len() == args.len() && bit_offset % 8 == 0 && bit_offset > 0,
                        "invalid format {format}"
                    );
                    ensure!(
                        formats
                            .insert(
                                key,
                                Format {
                                    name: name.to_owned(),
                                    size: bit_offset / 8,
                                    operands,
                                    acc: match instruction.acc.split(':').next().unwrap() {
                                        "none" => AccEffect::None,
                                        "in" => AccEffect::Read,
                                        "out" => AccEffect::Write,
                                        "inout" => AccEffect::ReadWrite,
                                        other => bail!("unknown accumulator effect {other}"),
                                    },
                                }
                            )
                            .is_none(),
                        "duplicate opcode {key:#x}"
                    );
                }
            }
        }
        Ok(Self {
            version: schema.version,
            prefixes,
            formats,
        })
    }
    pub fn decode(&self, bytes: &[u8]) -> Result<Vec<Instruction>> {
        ensure!(
            bytes.len() <= u32::MAX as usize,
            "method code exceeds u32 offsets"
        );
        let mut instructions = Vec::new();
        let mut offset = 0;
        while offset < bytes.len() {
            ensure!(
                instructions.len() < 1_000_000,
                "method exceeds 1,000,000 decoded instructions"
            );
            let first = bytes[offset];
            let key = if self.prefixes.contains(&first) {
                (u16::from(first) << 8)
                    | u16::from(
                        *bytes
                            .get(offset + 1)
                            .with_context(|| format!("truncated prefix at {offset:#x}"))?,
                    )
            } else {
                u16::from(first)
            };
            let format = self
                .formats
                .get(&key)
                .with_context(|| format!("unknown opcode {key:#x} at {offset:#x}"))?;
            let code = bytes
                .get(offset..offset + format.size)
                .with_context(|| format!("truncated {} at {offset:#x}", format.name))?;
            let mut operands = Vec::with_capacity(format.operands.len());
            for field in &format.operands {
                let mut raw = 0u64;
                for bit in 0..field.bits {
                    let source = field.bit_offset + bit;
                    raw |= u64::from((code[source / 8] >> (source % 8)) & 1) << bit;
                }
                let value = if field.kind == OperandKind::Signed && field.bits < 64 {
                    ((raw << (64 - field.bits)) as i64) >> (64 - field.bits)
                } else {
                    raw as i64
                };
                operands.push(Operand {
                    name: field.name.clone(),
                    kind: field.kind,
                    value,
                });
            }
            instructions.push(Instruction {
                offset: offset as u32,
                size: format.size as u32,
                name: format.name.clone(),
                operands,
                acc: format.acc,
            });
            offset += format.size;
        }
        Ok(instructions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decodes_nibbles_signed_branches_prefixes_and_float_bits() {
        let isa = Isa::load().unwrap();
        let mut bytes = vec![68, 0xa3, 77, 0xfe, 254, 0, 99];
        bytes.extend_from_slice(&(-1.5f64).to_bits().to_le_bytes());
        let instructions = isa.decode(&bytes).unwrap();
        assert_eq!(instructions[0].name, "mov");
        assert_eq!(instructions[0].operand(0).unwrap(), 3);
        assert_eq!(instructions[0].operand(1).unwrap(), 10);
        assert_eq!(instructions[1].operand(0).unwrap(), -2);
        assert_eq!(instructions[2].name, "throw");
        assert!(instructions[2].operands.is_empty());
        assert_eq!(instructions[3].operands[0].kind, OperandKind::Float);
        assert_eq!(
            f64::from_bits(instructions[3].operand(0).unwrap() as u64),
            -1.5
        );
        assert_eq!(instructions[3].offset, 6);
    }
    #[test]
    fn rejects_unknown_and_truncated_instructions() {
        let isa = Isa::load().unwrap();
        assert!(isa.decode(&[254]).is_err());
        assert!(isa.decode(&[254, 255]).is_err());
        assert!(isa.decode(&[99, 0]).is_err());
        assert!(isa.decode(&[77]).is_err());
    }
    #[test]
    fn every_schema_encoding_decodes_to_exactly_one_instruction() {
        let isa = Isa::load().unwrap();
        for (&key, format) in &isa.formats {
            let mut bytes = vec![0; format.size];
            if key > 255 {
                bytes[0] = (key >> 8) as u8;
                bytes[1] = key as u8;
            } else {
                bytes[0] = key as u8;
            }
            let decoded = isa.decode(&bytes).unwrap();
            assert_eq!(decoded.len(), 1);
            assert_eq!(decoded[0].name, format.name);
            assert_eq!(decoded[0].size as usize, bytes.len());
        }
    }
}
