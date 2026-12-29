//! es2panda ClassDefinition::StaticInitialize emits a private method followed
//! by an immediate call on the class. Only fold a verified, closed sequence of
//! primitive definitions. General static blocks still require their own IR.
use super::{DEFINE, Field, SendableClass};
use crate::{
    abc::{Abc, Code, Method},
    classes::reference,
    exception::ExceptionLayout,
    flow::dead_before_read,
    isa::{AccEffect, Instruction, Isa, OperandKind},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum StaticValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct StaticInitializer {
    pub method: u32,
    pub definition_offset: u32,
    pub call_offset: u32,
    pub writes: Vec<u32>,
}

#[derive(Clone)]
enum Value {
    This,
    Literal(std::rc::Rc<StaticValue>),
}

fn constants(
    abc: &Abc,
    child: &Method,
    code: &Code,
    ins: &[Instruction],
    fields: &mut [Field],
) -> Result<Vec<u32>> {
    ensure!(
        child.function_kind() == 0
            && code.num_args == 3
            && code.num_vregs <= 65533
            && code.tries.is_empty(),
        "unexpected static initializer frame"
    );
    abc.check_default_call_type(child)?;
    let locals = i64::from(code.num_vregs);
    let mut state = BTreeMap::new();
    state.insert(locals + 2, Value::This);
    let mut acc = None;
    let mut writes = Vec::new();
    let mut fields = fields.iter_mut().filter(|f| f.is_static);
    let mut bytes = 0usize;
    let Some((last, body)) = ins.split_last() else {
        bail!("empty static initializer")
    };
    ensure!(
        last.name == "returnundefined",
        "invalid static initializer completion"
    );
    for (p, i) in body.iter().enumerate() {
        let key = || abc.string(reference(abc, child, i, OperandKind::StringId)?);
        let local = || -> Result<i64> {
            let dest = i.operand(0)?;
            ensure!((0..locals).contains(&dest), "invalid static temporary");
            Ok(dest)
        };
        let literal = match i.name.as_str() {
            "nop" => continue,
            "mov" => {
                let dest = local()?;
                let src = i.operand(1)?;
                // O0 saves unused function and new.target arguments. Neither
                // may subsequently be read, even through an alias.
                if p < 2 && src == locals + p as i64 && dest == p as i64 {
                    state.remove(&dest);
                } else {
                    let value = state.get(&src).context("unknown static copy")?.clone();
                    state.insert(dest, value);
                }
                continue;
            }
            "lda" => {
                acc = Some(
                    state
                        .get(&i.operand(0)?)
                        .context("unknown static register")?
                        .clone(),
                );
                continue;
            }
            "sta" => {
                state.insert(
                    local()?,
                    acc.as_ref().context("missing static value")?.clone(),
                );
                continue;
            }
            "ldundefined" => StaticValue::Undefined,
            "ldnull" => StaticValue::Null,
            "ldtrue" | "ldfalse" => StaticValue::Bool(i.name == "ldtrue"),
            "ldai" => StaticValue::Number(i.operand(0)? as f64),
            "fldai" => {
                let n = f64::from_bits(i.operand(0)? as u64);
                ensure!(n.is_finite(), "nonfinite shared initializer");
                StaticValue::Number(n)
            }
            "neg" => {
                let Some(Value::Literal(value)) = &acc else {
                    bail!("missing static operand")
                };
                let StaticValue::Number(n) = value.as_ref() else {
                    bail!("non-numeric static negation")
                };
                StaticValue::Number(-n)
            }
            "lda.str" => StaticValue::String(key()?),
            "definepropertybyname" => {
                let field = fields.next().context("extra static definition")?;
                ensure!(
                    matches!(state.get(&i.operand(2)?), Some(Value::This)) && key()? == field.name,
                    "static receiver or key mismatch"
                );
                let Some(Value::Literal(value)) = &acc else {
                    bail!("expected a static literal")
                };
                if let StaticValue::String(s) = value.as_ref() {
                    bytes = bytes.saturating_add(s.len());
                }
                ensure!(bytes <= 4 * 1024 * 1024, "shared initializer string budget");
                field.initial_value = Some(value.as_ref().clone());
                writes.push(i.offset);
                continue;
            }
            _ => bail!("unverified static initializer operation {}", i.name),
        };
        if let StaticValue::String(s) = &literal {
            bytes = bytes.saturating_add(s.len());
        }
        ensure!(bytes <= 4 * 1024 * 1024, "shared initializer string budget");
        acc = Some(Value::Literal(std::rc::Rc::new(literal)));
    }
    ensure!(
        fields.next().is_none() && !writes.is_empty(),
        "missing static definitions"
    );
    Ok(writes)
}

struct Site {
    define: usize,
    call: usize,
}

/// The accumulator remains the class across a save or a verified shared
/// store. O0 keeps the private method in a second register and copies the
/// receiver. Neither temporary may escape the immediate call.
fn site(code: &Code, ins: &[Instruction], at: usize, layout: &ExceptionLayout) -> Result<Site> {
    let get = |p: usize| ins.get(p).context("incomplete shared initializer");
    let save = get(at + 1)?;
    let class = save.operand(0)?;
    let local = |r| (0..i64::from(code.num_vregs)).contains(&r);
    ensure!(
        save.name == "sta" && local(class),
        "missing static receiver save"
    );
    let mut define = at + 2;
    if get(define)?.name == "nop" {
        define += 1;
    }
    if get(define)?.name == "sta" && local(get(define)?.operand(0)?) {
        define += 1;
    }
    if get(define)?.name == "lda" && get(define)?.operand(0)? == class {
        define += 1;
    }
    let d = get(define)?;
    ensure!(
        d.name == "definemethod" && d.operand(2)? == 0,
        "expected zero-arity static initializer"
    );
    let mut call = define + 1;
    let mut receiver = class;
    let mut scratch = vec![];
    if get(call)?.name == "sta" {
        let func = get(call)?.operand(0)?;
        let copy = get(call + 1)?;
        let load = get(call + 2)?;
        receiver = copy.operand(0)?;
        ensure!(
            local(func)
                && local(receiver)
                && class != func
                && class != receiver
                && func != receiver
                && copy.name == "mov"
                && copy.operand(1)? == class
                && load.name == "lda"
                && load.operand(0)? == func,
            "invalid static receiver alias"
        );
        scratch.extend([func, receiver]);
        call += 3;
    }
    let invoke = get(call)?;
    ensure!(
        invoke.name == "callthis0" && invoke.operand(1)? == receiver,
        "invalid static call receiver"
    );
    let reload = get(call + 1)?;
    ensure!(
        reload.name == "lda" && reload.operand(0)? == class,
        "observable static call result"
    );
    for reg in scratch {
        ensure!(
            dead_before_read(
                ins,
                layout,
                reload.offset,
                reg,
                None,
                i64::from(code.num_vregs) + 3
            )?,
            "escaping static call temporary"
        );
    }
    Ok(Site { define, call })
}

/// Match before ordinary method-home recovery. Keep PCs and all visible
/// copies intact. The class expression now owns the verified initializers.
pub(crate) fn recover(
    abc: &Abc,
    owner: &Method,
    isa: &Isa,
    layout: &ExceptionLayout,
    ins: &mut Cow<'_, [Instruction]>,
) -> Result<BTreeMap<u32, SendableClass>> {
    let mut result = BTreeMap::new();
    if !ins.iter().any(|i| i.name == DEFINE) || !ins.iter().any(|i| i.name == "definemethod") {
        return Ok(result);
    }
    let code = owner.code.as_ref().context("missing owner code")?;
    let straight = code.tries.is_empty()
        && ins.iter().enumerate().all(|(p, op)| {
            !crate::cfg::is_jump(&op.name) && (!crate::cfg::is_exit(&op.name) || p + 1 == ins.len())
        });
    let mut remove = Vec::new();
    let mut seen = BTreeSet::new();
    let mut budget = 100_000usize;
    for (at, i) in ins.iter().enumerate().filter(|(_, i)| i.name == DEFINE) {
        let mut class = super::decode(abc, owner, i)?;
        budget = budget
            .checked_sub(class.structural_cost())
            .context("shared layout budget")?;
        if !class.fields.iter().any(|f| f.is_static) {
            continue;
        }
        ensure!(
            straight,
            "static initialization requires a straight-line owner"
        );
        let Site { define, call } = site(code, ins, at, layout)?;
        let d = &ins[define];
        let id = reference(abc, owner, d, OperandKind::MethodId)?;
        let child = abc
            .method(id)
            .filter(|m| m.class_name == owner.class_name)
            .context("foreign static initializer")?;
        ensure!(
            seen.insert(id)
                && id != class.constructor
                && class.members.iter().all(|m| m.method != id),
            "shared initializer target reused"
        );
        let body = child.code.as_ref().context("missing static initializer")?;
        budget = budget
            .checked_sub(body.bytes.len())
            .context("shared initializer budget")?;
        let ops = body.decode(isa)?;
        let writes = constants(abc, child, body, &ops, &mut class.fields)?;
        class.static_initializer = Some(StaticInitializer {
            method: id,
            definition_offset: d.offset,
            call_offset: ins[call].offset,
            writes,
        });
        remove.push(define..=call);
        result.insert(i.offset, class);
    }
    for range in remove {
        for i in &mut ins.to_mut()[range] {
            i.name = "nop".into();
            i.operands.clear();
            i.acc = AccEffect::None;
        }
    }
    Ok(result)
}
