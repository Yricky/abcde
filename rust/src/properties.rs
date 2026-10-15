//! Verified own-data-property definitions. The emitted Object.defineProperty
//! references assume the standard intrinsics have not been replaced.
use crate::{
    abc::{Abc, Code, Method},
    cfg::Graph,
    ir::{Expr, Statement, Stmt},
    isa::{Instruction, Isa, OperandKind},
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Recovery {
    pub overrides: BTreeMap<u32, Vec<Statement>>,
    pub definitions: usize,
}

#[derive(Clone, Copy)]
enum Fresh {
    Object,
    Array,
}

/// Track only unescaped allocations in the current basic block. Ark's STOWN
/// fast path can call an existing own setter and preserves existing attributes;
/// its slow path also treats class constructors/prototypes as non-enumerable.
/// Neither behavior can be approximated by ordinary JavaScript assignment.
pub fn recover(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    graph: &Graph,
) -> Result<Recovery> {
    let code = method.code.as_ref().context("method has no code")?;
    let mut result = Recovery::default();
    for block in &graph.blocks {
        let mut registers = BTreeMap::<i64, Fresh>::new();
        let mut accumulator = None;
        for i in &instructions[block.instructions.clone()] {
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            if is_definition(name) {
                if name.starts_with("stownby") {
                    let receiver = receiver_operand(i)?;
                    let fresh = registers.get(&receiver).copied();
                    ensure!(
                        matches!(fresh, Some(Fresh::Object))
                            || (name == "stownbyindex" && matches!(fresh, Some(Fresh::Array))),
                        "unproven_own_property_receiver: {} at 0x{:x} requires an unescaped fresh object (or an array for index stores) in the same basic block; class and existing descriptor semantics are not recovered",
                        i.name,
                        i.offset
                    );
                }
                result
                    .overrides
                    .insert(i.offset, definition(abc, method, code, i)?);
                result.definitions += 1;
                // DefineField can expose a tracked object through an arbitrary
                // receiver/Proxy. Computed keys can execute application code.
                if !matches!(name, "stownbyname" | "stownbyindex") {
                    registers.clear();
                    accumulator = None;
                }
                continue;
            }
            match name {
                "createemptyobject" | "createobjectwithbuffer" => accumulator = Some(Fresh::Object),
                "createemptyarray" | "createarraywithbuffer" => accumulator = Some(Fresh::Array),
                "sta" => {
                    let register = i.operand(0)?;
                    if let Some(fresh) = accumulator {
                        registers.insert(register, fresh);
                    } else {
                        registers.remove(&register);
                    }
                }
                "mov" => {
                    let target = i.operand(0)?;
                    if let Some(fresh) = registers.get(&i.operand(1)?).copied() {
                        registers.insert(target, fresh);
                    } else {
                        registers.remove(&target);
                    }
                }
                "lda" => accumulator = registers.get(&i.operand(0)?).copied(),
                "nop" => {}
                // These cannot expose or mutate an allocation held in a register.
                "ldundefined"
                | "ldnull"
                | "ldtrue"
                | "ldfalse"
                | "ldai"
                | "fldai"
                | "lda.str"
                | "ldthis"
                | "getunmappedargs"
                | "typeof"
                | "istrue"
                | "isfalse"
                | "callruntime.istrue"
                | "callruntime.isfalse" => accumulator = None,
                _ => {
                    registers.clear();
                    accumulator = None;
                }
            }
        }
    }
    Ok(result)
}

/// Convenience entry point; the pipeline uses recover to share its decoded CFG.
pub fn lower(
    abc: &Abc,
    method: &Method,
    code: &Code,
    i: &Instruction,
) -> Result<Option<Vec<Statement>>> {
    let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
    if !is_definition(name) {
        return Ok(None);
    }
    if !name.starts_with("stownby") {
        return Ok(Some(definition(abc, method, code, i)?));
    }
    let instructions = Isa::load()?.decode(&code.bytes)?;
    let graph = Graph::build(&instructions)?;
    Ok(recover(abc, method, &instructions, &graph)?
        .overrides
        .remove(&i.offset))
}

fn is_definition(name: &str) -> bool {
    matches!(
        name,
        "definepropertybyname"
            | "definefieldbyname"
            | "callruntime.definefieldbyvalue"
            | "callruntime.definefieldbyindex"
            | "stownbyname"
            | "stownbyvalue"
            | "stownbyindex"
    )
}

fn receiver_operand(i: &Instruction) -> Result<i64> {
    let registers: Vec<_> = i
        .operands
        .iter()
        .filter(|o| o.kind == OperandKind::Register)
        .collect();
    let index = usize::from(i.name == "callruntime.definefieldbyvalue");
    Ok(registers
        .get(index)
        .context("property receiver register")?
        .value)
}

fn register(code: &Code, number: i64) -> Result<Expr> {
    let number = u32::try_from(number)?;
    ensure!(
        number < code.num_vregs + code.num_args,
        "register {number} out of bounds"
    );
    Ok(if number < code.num_vregs {
        Expr::name(format!("__abc_v{number}"))
    } else {
        match number - code.num_vregs {
            0 | 1 => bail!("implicit FunctionObject/NewTarget requires function-kind recovery"),
            2 => Expr::This,
            n => Expr::name(format!("arg{}", n - 3)),
        }
    })
}

fn definition(abc: &Abc, method: &Method, code: &Code, i: &Instruction) -> Result<Vec<Statement>> {
    let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
    let target = register(code, receiver_operand(i)?)?;
    let key = if name.ends_with("byname") {
        let id = i
            .operands
            .iter()
            .find(|o| o.kind == OperandKind::StringId)
            .context("property string ID")?;
        Expr::String(abc.string(abc.resolve_id(method, u32::try_from(id.value)?)?)?)
    } else if name.ends_with("byindex") {
        let index = i
            .operands
            .iter()
            .rfind(|o| o.kind == OperandKind::Unsigned)
            .context("property index")?;
        Expr::Number(u32::try_from(index.value)? as f64)
    } else {
        let key_index = usize::from(name == "stownbyvalue");
        let key = i
            .operands
            .iter()
            .filter(|o| o.kind == OperandKind::Register)
            .nth(key_index)
            .context("property key register")?;
        register(code, key.value)?
    };
    // interpreter-inl.cpp preserves ACC for all these instructions. In particular,
    // the Object.defineProperty return value must never replace the stored value.
    // RuntimeDefineField (runtime_stubs-inl.h) uses CreateDataPropertyOrThrow:
    // no inferred function name, home object, or owner-function-kind check.
    let descriptor = Expr::Object(vec![
        ("value".into(), Expr::name("__abc_acc")),
        ("writable".into(), Expr::Bool(true)),
        ("enumerable".into(), Expr::Bool(true)),
        ("configurable".into(), Expr::Bool(true)),
    ]);
    Ok(vec![Statement::at(
        i.offset,
        Stmt::Expr(Expr::call(
            Expr::property(Expr::name("Object"), Expr::String("defineProperty".into())),
            vec![
                target,
                key,
                // Runtime descriptors have no inherited get/set fields.
                Expr::call(
                    Expr::property(Expr::name("Object"), Expr::String("setPrototypeOf".into())),
                    vec![descriptor, Expr::Null],
                ),
            ],
        )),
    )])
}
