//! COPYRESTARGS copies the actual frame suffix, without consulting
//! arguments, Array.prototype or the iterable protocol. A native rest
//! parameter has that behavior, provided the copy can occur at most once
//! and the raw first extra argument is never independently observed.
use crate::{
    abc::Code,
    cfg::{is_exit, is_jump, jump_target},
    classes::Role,
    effects::{Effect, effect},
    exception::{Dispatch, ExceptionLayout},
    flow::{dead_before_read, reads_register, writes_register},
    isa::Instruction,
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Rest {
    pub present: bool,
    pub elided: Vec<u32>,
}

pub(super) fn verify(
    code: &Code,
    ins: &[Instruction],
    layout: &ExceptionLayout,
    role: Role,
    module_entry: bool,
) -> Result<Rest> {
    let mut copies = ins
        .iter()
        .enumerate()
        .filter(|(_, i)| matches!(i.name.as_str(), "copyrestargs" | "wide.copyrestargs"));
    let Some((at, copy)) = copies.next() else {
        return Ok(Rest::default());
    };
    let limit = i64::from(code.num_vregs) + i64::from(code.num_args);
    let slot = limit - 1;
    ensure!(
        !module_entry
            && !role.sendable()
            && copies.next().is_none()
            && code.num_args >= 4
            && copy.operand(0)? == i64::from(code.num_args) - 4,
        "unsupported_rest_parameters: expected one final formal slot"
    );

    // Lowering moves allocation to entry. No execution can revisit the
    // copy and receive an alias to an array returned by a previous visit.
    let mut todo = vec![at + 1];
    let mut seen = BTreeSet::new();
    while let Some(p) = todo.pop() {
        ensure!(p != at, "unsupported_rest_parameters: repeated rest copy");
        if !seen.insert(p) {
            continue;
        }
        let i = ins
            .get(p)
            .context("unsupported_rest_parameters: invalid fallthrough")?;
        let pos = |pc| {
            ins.binary_search_by_key(&pc, |i| i.offset)
                .ok()
                .context("rest edge")
        };
        if effect(i) != Effect::Pure
            && let Dispatch::Handler(pc) = layout.dispatch(i.offset)
        {
            todo.push(pos(pc)?);
        }
        if is_jump(&i.name) {
            todo.push(pos(jump_target(i)?)?);
        }
        if i.name != "jmp" && !is_exit(&i.name) {
            todo.push(p + 1);
        }
    }

    let mut elided = Vec::new();
    for (p, i) in ins.iter().enumerate() {
        ensure!(
            !writes_register(i, slot),
            "unsupported_rest_parameters: modified raw argument"
        );
        if !reads_register(i, slot, limit)? {
            continue;
        }
        // O0 first copies all raw arguments. The compiler then replaces
        // the last copy with the rest array before any read.
        if p < at
            && i.name == "mov"
            && i.operand(1)? == slot
            && (0..i64::from(code.num_vregs)).contains(&i.operand(0)?)
            && elided.len() < 8
            && dead_before_read(ins, layout, ins[p + 1].offset, i.operand(0)?, None, limit)?
        {
            elided.push(i.offset);
            continue;
        }
        // A captured rest slot can have an analogous raw lexical
        // initialization. O0 passes the array through a scratch local.
        // The overwrite must be straight-line with no other entry.
        if p + 2 == at
            && i.name == "lda"
            && ins[p + 1].name == "stlexvar"
            && ins[p + 1].operand(0)? == 0
        {
            let end = if let [store, reload, ..] = &ins[at + 1..]
                && store.name == "sta"
                && reload.name == "lda"
                && (0..i64::from(code.num_vregs)).contains(&store.operand(0)?)
                && store.operand(0)? == reload.operand(0)?
            {
                at + 3
            } else {
                at + 1
            };
            let overwrite = ins.get(end).context("missing rest overwrite")?;
            let private = ins[p + 1].offset..=overwrite.offset;
            if overwrite.name == "stlexvar"
                && overwrite.operand(0)? == 0
                && overwrite.operand(1)? == ins[p + 1].operand(1)?
                && !ins
                    .iter()
                    .filter(|i| is_jump(&i.name))
                    .any(|i| jump_target(i).is_ok_and(|pc| private.contains(&pc)))
                && !layout.regions.iter().any(|r| private.contains(&r.handler))
            {
                elided.extend([i.offset, ins[p + 1].offset]);
                continue;
            }
        }
        anyhow::bail!(
            "unsupported_rest_parameters: observable raw argument at 0x{:x}",
            i.offset
        );
    }
    Ok(Rest {
        present: true,
        elided,
    })
}
