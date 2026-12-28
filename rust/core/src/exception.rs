//! Serialized exception-table validation and runtime-order dispatch.
use crate::{
    abc::{Code, TryRegion},
    cfg::{is_jump, jump_target},
    isa::Instruction,
};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::{borrow::Cow, collections::BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Dispatch {
    Handler(u32),
    Propagate,
}
#[derive(Clone, Debug, Serialize)]
pub struct Region {
    pub start: u32,
    pub end: u32,
    pub handler: u32,
    pub handler_end: u32,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct ExceptionLayout {
    pub regions: Vec<Region>,
}
/// A PC-preserving view for compiler cleanup that is provably unreachable.
/// Require a validated empty interval or a copy-only protected prefix.
pub(crate) struct CheckedCode<'a> {
    pub layout: ExceptionLayout,
    pub instructions: Cow<'a, [Instruction]>,
    pub removed: Vec<u32>,
}

impl ExceptionLayout {
    pub fn new(code: &Code, instructions: &[Instruction]) -> Result<Self> {
        Ok(Self::validate(code, instructions)?.0)
    }

    pub(crate) fn checked<'a>(code: &Code, ins: &'a [Instruction]) -> Result<CheckedCode<'a>> {
        let (layout, cleanups) = Self::validate(code, ins)?;
        let mut instructions = Cow::Borrowed(ins);
        let mut removed = Vec::new();
        for range in cleanups {
            for i in &mut instructions.to_mut()[range] {
                removed.push(i.offset);
                i.name = "nop".into();
                i.operands.clear();
                i.acc = crate::isa::AccEffect::None;
            }
        }
        Ok(CheckedCode {
            layout,
            instructions,
            removed,
        })
    }

    fn validate(
        code: &Code,
        instructions: &[Instruction],
    ) -> Result<(Self, Vec<std::ops::Range<usize>>)> {
        let mut cleanups = Vec::new();
        ensure!(
            instructions.len().saturating_mul(code.tries.len()) <= 1_000_000,
            "unsupported_exception_region: table/instruction analysis budget"
        );
        let size = u32::try_from(code.bytes.len())?;
        let boundaries: BTreeSet<_> = instructions
            .iter()
            .map(|i| i.offset)
            .chain([size])
            .collect();
        ensure!(
            code.tries.len() <= 512,
            "unsupported_exception_region: region budget"
        );
        let mut regions: Vec<Region> = vec![];
        for t in &code.tries {
            let end = t.start.checked_add(t.length);
            ensure!(
                t.start < size
                    && end.is_some_and(|e| e <= size && boundaries.contains(&e))
                    && boundaries.contains(&t.start),
                "unsupported_exception_region: invalid protected boundary"
            );
            ensure!(
                t.catches.len() == 1,
                "unsupported_exception_region: multiple or missing catches"
            );
            let c = &t.catches[0];
            ensure!(
                c.type_index == 0,
                "unsupported_exception_region: typed catch"
            );
            let handler_end = c.handler_pc.checked_add(c.code_size);
            // Zero code_size is emitted by real compilers. It does not describe
            // an empty handler, and a nonzero size is not a control-flow exit.
            ensure!(
                c.handler_pc < size
                    && boundaries.contains(&c.handler_pc)
                    && handler_end.is_some_and(|e| e <= size && boundaries.contains(&e)),
                "unsupported_exception_region: invalid handler boundary"
            );
            if t.length == 0 {
                // The empty half-open interval can never participate in
                // dispatch. Require the compiler's isolated rethrow stub;
                // arbitrary zero-length metadata remains an input error.
                let stub = isolated_stub(code, instructions, t).ok_or_else(|| {
                    anyhow::anyhow!(
                        "unsupported_exception_region: invalid protected boundary (empty region)"
                    )
                })?;
                // Preserve the original minimal save/reload form for existing
                // iteration templates. Extended stubs can mention a stale
                // carrier alias or pop a frame that has no reachable entry.
                if stub.len() > 4 {
                    cleanups.push(stub);
                }
                continue;
            }
            let r = Region {
                start: t.start,
                end: end.unwrap(),
                handler: c.handler_pc,
                handler_end: handler_end.unwrap(),
            };
            ensure!(
                !(r.start <= r.handler && r.handler < r.end),
                "unsupported_exception_region: handler inside its own protected range"
            );
            for p in &regions {
                let overlap = r.start < p.end && p.start < r.end;
                let nested = (r.start <= p.start && p.end <= r.end)
                    || (p.start <= r.start && r.end <= p.end);
                ensure!(
                    !overlap || nested,
                    "unsupported_exception_region: crossing protected ranges"
                );
            }
            // O0 creates a temporary lexical frame around the iterable.
            // A register load cannot dispatch to its isolated pop/rethrow
            // stub. Retain the jump and table boundaries, and erase only
            // this unreachable handler, never the live pop at the target.
            if let Some(stub) = isolated_stub(code, instructions, t)
                && stub.len() == 5
                && instructions[stub.start + 2].name == "poplexenv"
            {
                cleanups.push(stub.start + 1..stub.end);
            }
            regions.push(r);
        }
        Ok((Self { regions }, cleanups))
    }
    /// Method::FindCatchBlock scans the serialized table, not interval depth.
    pub fn dispatch(&self, pc: u32) -> Dispatch {
        self.regions
            .iter()
            .find(|r| r.start <= pc && pc < r.end)
            .map_or(Dispatch::Propagate, |r| Dispatch::Handler(r.handler))
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ExceptionOrigin {
    pub owner_method: u32,
    pub start: u32,
    pub end: u32,
    pub handler: u32,
    pub throw_offsets: Vec<u32>,
    pub proof: String,
}

/// A jump skips the compiler's isolated catch-all, which only saves, reloads
/// and rethrows the caught value. Return the throw PC so the caller can
/// rule out outer dispatch before eliminating the handler.
pub(crate) fn isolated_rethrow(
    code: &Code,
    ins: &[Instruction],
    region: &TryRegion,
) -> Option<u32> {
    let range = isolated_stub(code, ins, region)?;
    Some(ins[range.end - 1].offset)
}

/// The skip must bypass the entire handler. Extended stubs must have no
/// exceptional or ordinary entry. For real dispatch even an otherwise
/// dead-looking register write can be visible to a caller.
fn isolated_stub(
    code: &Code,
    ins: &[Instruction],
    region: &TryRegion,
) -> Option<std::ops::Range<usize>> {
    let end = region.start.checked_add(region.length)?;
    let at = ins.binary_search_by_key(&end, |i| i.offset).ok()?;
    let skip = &ins[at];
    if skip.name != "jmp" {
        return None;
    }
    let target = jump_target(skip).ok()?;
    let next = ins.binary_search_by_key(&target, |i| i.offset).ok()?;
    let [save, cleanup @ .., reload, throw] = ins.get(at + 1..next)? else {
        return None;
    };
    let [handler] = region.catches.as_slice() else {
        return None;
    };
    if handler.type_index != 0
        || (region.length != 0
            && !cleanup.is_empty()
            && !(cleanup.len() == 1
                && cleanup[0].name == "poplexenv"
                && ins[ins.binary_search_by_key(&region.start, |i| i.offset).ok()?..at]
                    .iter()
                    .all(|i| matches!(i.name.as_str(), "lda" | "sta" | "mov" | "nop"))))
        || handler.handler_pc != save.offset
        || save.name != "sta"
        || reload.name != "lda"
        || throw.name != "throw"
        || save.operand(0).ok() != reload.operand(0).ok()
        || !save
            .operand(0)
            .is_ok_and(|r| (0..i64::from(code.num_vregs)).contains(&r))
        || (handler.code_size != 0
            && handler.handler_pc.checked_add(handler.code_size) != Some(target))
    {
        return None;
    }
    let locals = 0..i64::from(code.num_vregs);
    for i in cleanup {
        match i.name.as_str() {
            "poplexenv" => {}
            "mov"
                if locals.contains(&i.operand(0).ok()?)
                    && locals.contains(&i.operand(1).ok()?)
                    && i.operand(0).ok()? != save.operand(0).ok()? => {}
            _ => return None,
        }
    }
    let stub = save.offset..target;
    (!ins
        .iter()
        .filter(|i| is_jump(&i.name))
        .any(|i| jump_target(i).is_ok_and(|pc| stub.contains(&pc)))
        && !code
            .tries
            .iter()
            .filter(|other| !std::ptr::eq(*other, region))
            .any(|other| other.catches.iter().any(|c| stub.contains(&c.handler_pc))))
    .then_some(at..next)
}
