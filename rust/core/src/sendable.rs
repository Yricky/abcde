//! Structural metadata for Ark shared classes, independent of source recovery.
//! A valid field layout does not certify environment, initialization or inheritance.
pub(crate) mod initializer;
use crate::{
    abc::{Abc, Method},
    classes::{self, Member},
    isa::{Instruction, OperandKind},
    metadata::Literal,
};
use anyhow::{Context, Result, ensure};
pub use initializer::{StaticInitializer, StaticValue};
use oxc::syntax::{identifier::is_identifier_name, keyword::is_reserved_keyword};
use serde::Serialize;

pub const DEFINE: &str = "callruntime.definesendableclass";
pub(crate) const SELF: &str = "callruntime.ldsendableclass";
const NEW_ENV: &str = "callruntime.newsendableenv";
const WIDE_NEW_ENV: &str = "callruntime.widenewsendableenv";
const STORE: &str = "callruntime.stsendablevar";
const WIDE_STORE: &str = "callruntime.widestsendablevar";

/// A single class-name initialization in a verified module environment.
/// The ordinary lexical stack and the module's sendable slots are distinct.
#[derive(Clone, Debug, Serialize)]
pub struct ClassBinding {
    pub environment_offset: u32,
    pub slots: u32,
    pub slot: u32,
    pub store_offset: u32,
}

/// Only a straight-line module prologue can introduce these private slots.
/// A dynamic environment read is never substituted with a class name. The
/// only permitted reads use the member's own SFunctionEnv constructor.
pub(crate) fn module_bindings(
    code: &crate::abc::Code,
    ins: &mut std::borrow::Cow<'_, [Instruction]>,
) -> Result<std::collections::BTreeMap<u32, ClassBinding>> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut bindings = BTreeMap::new();
    if !ins
        .iter()
        .any(|i| matches!(i.name.as_str(), NEW_ENV | WIDE_NEW_ENV | STORE | WIDE_STORE))
    {
        return Ok(bindings);
    }
    let first = ins
        .iter()
        .position(|i| {
            !matches!(
                i.name.as_str(),
                "nop"
                    | "newlexenv"
                    | "wide.newlexenv"
                    | "newlexenvwithname"
                    | "wide.newlexenvwithname"
            )
        })
        .context("empty module")?;
    let env = &ins[first];
    ensure!(
        matches!(env.name.as_str(), NEW_ENV | WIDE_NEW_ENV) && code.tries.is_empty(),
        "shared environment requires an unprotected entry allocation"
    );
    let slots = u32::try_from(env.operand(0)?)?;
    ensure!(
        slots > 0 && slots as usize <= ins.len(),
        "invalid shared environment size"
    );
    let mut written = BTreeSet::new();
    let mut remove = vec![first];
    for (p, i) in ins.iter().enumerate().skip(first + 1) {
        match i.name.as_str() {
            STORE | WIDE_STORE => {
                let slot = u32::try_from(i.operand(1)?)?;
                ensure!(
                    i.operand(0)? == 0 && slot < slots && written.insert(slot),
                    "invalid or repeated shared class store"
                );
                let mut prev = p - 1;
                if ins[prev].name == "sta" {
                    ensure!(
                        prev > first && u32::try_from(ins[prev].operand(0)?)? < code.num_vregs,
                        "invalid shared class save"
                    );
                    prev -= 1;
                }
                let definition = &ins[prev];
                ensure!(
                    definition.name == DEFINE,
                    "shared slot must bind the newly defined class"
                );
                bindings.insert(
                    definition.offset,
                    ClassBinding {
                        environment_offset: env.offset,
                        slots,
                        slot,
                        store_offset: i.offset,
                    },
                );
                remove.push(p);
            }
            NEW_ENV
            | WIDE_NEW_ENV
            | "callruntime.ldsendablevar"
            | "callruntime.wideldsendablevar" => {
                anyhow::bail!("unverified shared environment access")
            }
            op if crate::cfg::is_jump(op) || crate::cfg::is_exit(op) && p + 1 != ins.len() => {
                anyhow::bail!("control transfer in shared environment initialization")
            }
            _ => {}
        }
    }
    ensure!(
        written.len() == slots as usize,
        "incomplete shared class stores"
    );
    for p in remove {
        let i = &mut ins.to_mut()[p];
        i.name = "nop".into();
        i.operands.clear();
        i.acc = crate::isa::AccEffect::None;
    }
    Ok(bindings)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Field {
    pub name: String,
    /// Preserve the serialized type bits. Interpretation depends on the Ark ABI.
    pub type_mask: u32,
    pub is_static: bool,
    /// Present only for a verified static definition. Explicit undefined
    /// is distinct from missing initialization evidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_value: Option<StaticValue>,
}

// es2panda/ir/base/classDefinition.h and the runtime SharedFieldType
// agree on these mask bits. A generic type parameter keeps the generic
// category when recompiled. The original type name is absent from ABC.
pub(crate) const GENERIC: u32 = 32;
pub(crate) const GENERIC_NAME: &str = "__abc_SharedType";
pub(crate) const SUPPORTED_TYPES: u32 = 1 | 2 | 4 | 16 | GENERIC | 64 | 128;

pub(crate) fn validate_fields(fields: &[Field]) -> Result<()> {
    let mut names = std::collections::BTreeSet::new();
    for field in fields {
        ensure!(
            field.is_static == field.initial_value.is_some()
                && !matches!(field.initial_value, Some(StaticValue::Number(n)) if !n.is_finite()),
            "shared static field requires verified initialization"
        );
        ensure!(
            field.type_mask != 0 && field.type_mask & !SUPPORTED_TYPES == 0,
            "unsupported shared field type mask {:#x}",
            field.type_mask
        );
        ensure!(
            is_identifier_name(&field.name)
                && field.name != "constructor"
                && !(field.is_static
                    && matches!(field.name.as_str(), "name" | "length" | "prototype"))
                && names.insert((field.is_static, &field.name)),
            "duplicate or unsupported shared field key"
        );
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
pub struct SendableClass {
    pub owner_method: u32,
    pub instruction_offset: u32,
    pub constructor: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<ClassBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub static_initializer: Option<StaticInitializer>,
    pub name: String,
    pub length: u32,
    pub base_register: u32,
    /// PC of the guarded binding that supplies the base of a derived class.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_read_offset: Option<u32>,
    pub literal_offset: u32,
    pub field_literal_offset: u32,
    pub fields: Vec<Field>,
    pub members: Vec<Member>,
}

fn decode_fields(values: &[Literal]) -> Result<Vec<Field>> {
    let Some((Literal::Integer(count), fields)) = values.split_last() else {
        anyhow::bail!("missing instance field count");
    };
    let count = usize::try_from(*count).context("negative instance field count")?;
    let (pairs, remainder) = fields.as_chunks::<2>();
    ensure!(
        remainder.is_empty() && count <= pairs.len(),
        "invalid shared field count"
    );
    pairs
        .iter()
        .enumerate()
        .map(|(index, pair)| {
            let [Literal::String(name), Literal::Integer(mask)] = pair else {
                anyhow::bail!("expected field name and type mask");
            };
            Ok(Field {
                name: name.clone(),
                type_mask: *mask as u32,
                is_static: index >= count,
                initial_value: None,
            })
        })
        .collect()
}

/// Read a single class definition, including its trailing field-type literal.
/// Only local, same-record constructor and member targets are accepted.
pub fn decode(abc: &Abc, owner: &Method, i: &Instruction) -> Result<SendableClass> {
    ensure!(i.name == DEFINE, "expected {DEFINE}");
    let literal_offset = classes::reference(abc, owner, i, OperandKind::LiteralId)?;
    let literals = abc.literals(literal_offset)?;
    let Some((Literal::LiteralArray(field_literal_offset), members)) = literals.split_last() else {
        anyhow::bail!("missing shared field-type literal");
    };
    let members = classes::decode_members(members)?;
    let fields = decode_fields(&abc.literals(*field_literal_offset)?)?;
    let constructor = classes::reference(abc, owner, i, OperandKind::MethodId)?;
    let local = |offset| {
        abc.method(offset)
            .filter(|m| m.class_name == owner.class_name)
            .with_context(|| format!("invalid shared class target 0x{offset:x}"))
    };
    let name = crate::lower::runtime_function_name(&local(constructor)?.name);
    for member in &members {
        local(member.method)?;
    }
    let base_register = u32::try_from(i.operand(4)?)?;
    let code = owner
        .code
        .as_ref()
        .context("class definition without code")?;
    ensure!(
        base_register < code.num_vregs.saturating_add(code.num_args),
        "invalid shared base register"
    );
    Ok(SendableClass {
        owner_method: owner.offset,
        instruction_offset: i.offset,
        constructor,
        binding: None,
        static_initializer: None,
        name,
        length: u32::try_from(i.operand(3)?)?,
        base_register,
        base_read_offset: None,
        literal_offset,
        field_literal_offset: *field_literal_offset,
        fields,
        members,
    })
}

impl SendableClass {
    /// Bound total decoded records even when an input repeatedly references
    /// the same literal buffer. Account for member and field names as well.
    pub fn structural_cost(&self) -> usize {
        1 + self.name.len().div_ceil(32)
            + self
                .fields
                .iter()
                .map(|f| 1 + f.name.len().div_ceil(32))
                .sum::<usize>()
            + self
                .members
                .iter()
                .map(|m| 1 + m.key.len().div_ceil(32))
                .sum::<usize>()
    }

    /// Verify a load, guard and save in one basic block. The bindings
    /// and module passes independently validate the request phase, TDZ and
    /// timing. No arbitrary public value is accepted as shared heritage.
    pub(crate) fn prove_base(&mut self, prefix: &[Instruction]) -> Result<()> {
        let [.., load, a, b] = prefix else {
            anyhow::bail!("shared-class heritage requires a guarded binding")
        };
        let (guard, save) = if a.name == "sta" { (b, a) } else { (a, b) };
        let op = load.name.strip_prefix("wide.").unwrap_or(&load.name);
        ensure!(
            matches!(
                op,
                "ldexternalmodulevar"
                    | "ldlocalmodulevar"
                    | "callruntime.ldlazymodulevar"
                    | "callruntime.wideldlazymodulevar"
            ) && save.name == "sta"
                && save.operand(0)? == i64::from(self.base_register)
                && guard.name == "throw.undefinedifholewithname",
            "shared-class heritage requires a guarded binding"
        );
        self.base_read_offset = Some(load.offset);
        Ok(())
    }

    pub(crate) fn source_definition(&self) -> Result<classes::Definition> {
        validate_fields(&self.fields)?;
        let name = &self.name;
        ensure!(
            is_identifier_name(name)
                && !is_reserved_keyword(name)
                && !name.starts_with("__abc_")
                && !matches!(
                    name.as_str(),
                    "eval"
                        | "arguments"
                        | "Object"
                        | "Reflect"
                        | "Symbol"
                        | "undefined"
                        | "NaN"
                        | "Infinity"
                ),
            "shared class name cannot be represented safely"
        );
        classes::validate_members(&self.members)?;
        let static_keys = self
            .fields
            .iter()
            .filter(|f| f.is_static)
            .map(|f| &f.name)
            .collect::<std::collections::BTreeSet<_>>();
        ensure!(
            self.members
                .iter()
                .all(|m| !m.is_static || !static_keys.contains(&m.key)),
            "conflicting shared static field and method"
        );
        ensure!(
            self.members
                .iter()
                .all(|member| is_identifier_name(&member.key)),
            "shared class requires static identifier keys"
        );
        Ok(classes::Definition {
            constructor: self.constructor,
            length: self.length,
            members: self.members.clone(),
        })
    }

    /// A verified shared method may read external values via the shared import
    /// opcodes. No ordinary captures, shared environment or nested functions
    /// are admitted until their own scopes can be represented faithfully.
    pub(crate) fn validate_body(
        &self,
        abc: &Abc,
        child: &Method,
        instructions: &[Instruction],
        member: Option<&Member>,
    ) -> Result<()> {
        let (name, length) = member.map_or((&self.name, self.length), |m| (&m.key, m.length));
        ensure!(
            (child.function_kind() == 0 || member.is_some() && child.function_kind() == 4)
                && crate::lower::runtime_function_name(&child.name) == *name
                && child.code.as_ref().is_some_and(|c| c
                    .num_args
                    .checked_sub(3)
                    .is_some_and(|arity| length <= arity)),
            "unrepresentable shared method name, kind or length"
        );
        for i in instructions {
            let op = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            ensure!(
                op != "ldglobal" || self.name != "globalThis",
                "conflicting shared class global"
            );
            if op == SELF {
                // RuntimeLdSendableClass(env, 0) reads the constructor, even
                // in an instance method or a detached static method. Shared
                // bodies below disallow allocating a nested lexical frame.
                ensure!(
                    self.binding.is_some() && i.operand(0)? == 0,
                    "unverified shared class reference"
                );
                if let Some(index) = self
                    .name
                    .strip_prefix("arg")
                    .and_then(|n| n.parse::<u32>().ok())
                {
                    ensure!(
                        child
                            .code
                            .as_ref()
                            .is_some_and(|code| index >= code.num_args - 3),
                        "shared class reference shadowed by a parameter"
                    );
                }
                continue;
            }
            if matches!(op, "tryldglobalbyname" | "ldglobalvar") {
                let id = classes::reference(abc, child, i, OperandKind::StringId)?;
                let global = abc.string(id)?;
                ensure!(
                    global != self.name && global != "eval",
                    "conflicting shared class global"
                );
            }
            ensure!(
                !matches!(
                    op,
                    "definefunc"
                        | "definemethod"
                        | "defineclasswithbuffer"
                        | "newlexenv"
                        | "newlexenvwithname"
                        | "poplexenv"
                        | "ldlexvar"
                        | "stlexvar"
                        | "ldexternalmodulevar"
                        | "getmodulenamespace"
                        | "ldlocalmodulevar"
                        | "stmodulevar"
                        | "callruntime.ldlazymodulevar"
                        | "callruntime.wideldlazymodulevar"
                ) && (!op.contains("sendable") || shared_import(op).is_some()),
                "unverified shared member operation {op}"
            );
        }
        Ok(())
    }
}

/// Return the corresponding request phase only for a shared external read.
pub(crate) fn shared_import(op: &str) -> Option<crate::metadata::RequestPhase> {
    use crate::metadata::RequestPhase::*;
    match op {
        "callruntime.ldsendableexternalmodulevar"
        | "callruntime.wideldsendableexternalmodulevar" => Some(Eager),
        "callruntime.ldlazysendablemodulevar" | "callruntime.wideldlazysendablemodulevar" => {
            Some(Lazy)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Literal::{Integer as I, String as S};

    #[test]
    fn field_layout_checks_pairs_counts_and_preserves_mask_bits() {
        let fields = decode_fields(&[S("v".into()), I(2), S("flag".into()), I(-1), I(1)]).unwrap();
        assert_eq!(fields[0].type_mask, 2);
        assert!(!fields[0].is_static);
        assert_eq!(fields[1].type_mask, u32::MAX);
        assert!(fields[1].is_static);
        for invalid in [
            vec![],
            vec![I(-1)],
            vec![I(1)],
            vec![I(1), I(0)],
            vec![I(1), I(1), I(0)],
        ] {
            assert!(decode_fields(&invalid).is_err());
        }
    }

    #[test]
    fn source_requires_proven_field_masks_and_unambiguous_keys() {
        let field = |name: &str, type_mask| Field {
            name: name.into(),
            type_mask,
            is_static: false,
            initial_value: None,
        };
        assert!(validate_fields(&[field("a", 1), field("b", 160)]).is_ok());
        for invalid in [
            field("x", 0),
            field("x", 256),
            field("x", 8),
            field("constructor", 2),
            field("a.b", 4),
            field("bad;name", 16),
        ] {
            assert!(validate_fields(&[invalid]).is_err());
        }
        assert!(validate_fields(&[field("a", 1), field("a", 2)]).is_err());
    }
}
