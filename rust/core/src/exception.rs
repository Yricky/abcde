//! Serialized exception-table validation and runtime-order dispatch.
use crate::{
    abc::{Code, TryRegion},
    cfg::{is_jump, jump_target},
    isa::Instruction,
};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::collections::BTreeSet;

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
impl ExceptionLayout {
    pub fn new(code: &Code, instructions: &[Instruction]) -> Result<Self> {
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
                ensure!(
                    isolated_rethrow(code, instructions, t).is_some(),
                    "unsupported_exception_region: invalid protected boundary (empty region)"
                );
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
            regions.push(r);
        }
        Ok(Self { regions })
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
    let end = region.start.checked_add(region.length)?;
    let at = ins.binary_search_by_key(&end, |i| i.offset).ok()?;
    let [skip, save, reload, throw, after, ..] = &ins[at..] else {
        return None;
    };
    let [handler] = region.catches.as_slice() else {
        return None;
    };
    if handler.type_index != 0
        || skip.name != "jmp"
        || jump_target(skip).ok() != Some(after.offset)
        || handler.handler_pc != save.offset
        || save.name != "sta"
        || reload.name != "lda"
        || throw.name != "throw"
        || save.operand(0).ok() != reload.operand(0).ok()
        || !save
            .operand(0)
            .is_ok_and(|r| (0..i64::from(code.num_vregs)).contains(&r))
        || (handler.code_size != 0
            && handler.handler_pc.checked_add(handler.code_size) != Some(after.offset))
    {
        return None;
    }
    let stub = save.offset..after.offset;
    (!ins
        .iter()
        .filter(|i| is_jump(&i.name))
        .any(|i| jump_target(i).is_ok_and(|pc| stub.contains(&pc)))
        && !code
            .tries
            .iter()
            .filter(|other| !std::ptr::eq(*other, region))
            .any(|other| other.catches.iter().any(|c| stub.contains(&c.handler_pc))))
    .then_some(throw.offset)
}
