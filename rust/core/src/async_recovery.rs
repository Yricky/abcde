//! Bounded proof of the compiler's async wrapper and await/resume protocol. Raw Code stays intact;
//! all later analyses receive the same PC-preserving normalized instruction view.
//!
//! Runtime proof: ets_runtime/ecmascript/interpreter/interpreter-inl.cpp
//! ASYNCFUNCTIONAWAITUNCAUGHT awaits the accumulator on its carrier;
//! RESUMEGENERATOR reads the resume value, GETRESUMEMODE reads its mode, and
//! js_generator_object.h defines THROW as 1. The compiler's tested comparison
//! throws that value only for rejection. Native await has the same suspension
//! and rejection behavior. Its earlier throw is safe only when catch dispatch
//! agrees and the skipped result/mode saves are unobservable to user handlers.
mod carrier;
use crate::{
    abc::Method,
    exception::ExceptionLayout,
    flow::{dead_before_read, reads_register, writes_register},
    isa::{AccEffect, Instruction, OperandKind},
};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, serde::Serialize)]
pub struct AsyncOrigin {
    pub owner_method: u32,
    pub enter_offset: u32,
    pub resolve_offsets: Vec<u32>,
    pub reject_handler: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reject_carrier_copies: Vec<u32>,
    pub removed_offsets: Vec<u32>,
    pub await_offsets: Vec<u32>,
    pub proof: String,
}

pub struct Recovery {
    pub instructions: Vec<Instruction>,
    pub origin: AsyncOrigin,
    pub layout: ExceptionLayout,
}

/// Both source recovery and independent context discovery must consume
/// the same checked instruction view and retained exception layout.
pub(crate) fn normalize(
    method: &Method,
    instructions: &[Instruction],
    root: u32,
) -> Result<Option<Recovery>> {
    Ok(if matches!(method.function_kind(), 4 | 6) {
        Some(recover(method, instructions).map_err(|error| {
            let category = if error.to_string().starts_with("async_analysis_limit:") {
                "async_analysis_limit"
            } else {
                "unsupported_async_protocol"
            };
            error.context(format!(
                "{category}: root 0x{:x}, method 0x{:x}, entry pc 0x{:x}",
                root,
                method.offset,
                instructions.first().map_or(0, |i| i.offset)
            ))
        })?)
    } else {
        None
    })
}

pub fn recover(method: &Method, instructions: &[Instruction]) -> Result<Recovery> {
    let code = method.code.as_ref().context("async method has no code")?;
    ensure!(
        matches!(method.function_kind(), 4 | 6),
        "requires a synchronous-entry async function or async arrow"
    );
    ensure!(
        instructions.len() <= 100_000,
        "async_analysis_limit: instruction budget exceeded"
    );
    let checked = ExceptionLayout::checked(code, instructions)?;
    let layout = checked.layout;
    let instructions = checked.instructions.as_ref();
    let positions: std::collections::BTreeMap<_, _> = instructions
        .iter()
        .enumerate()
        .map(|(n, i)| (i.offset, n))
        .collect();
    let await_count = instructions
        .iter()
        .filter(|i| i.name == "asyncfunctionawaituncaught")
        .count();
    ensure!(
        instructions.len().saturating_mul(await_count) <= 1_000_000,
        "async_analysis_limit: await proof budget exceeded"
    );
    let enters: Vec<_> = instructions
        .iter()
        .enumerate()
        .filter(|(_, i)| i.name == "asyncfunctionenter")
        .collect();
    ensure!(enters.len() == 1, "requires unique asyncfunctionenter");
    let (enter, enter_instruction) = enters[0];
    let save = instructions
        .get(enter + 1)
        .context("missing carrier save")?;
    ensure!(
        save.name == "sta",
        "pc 0x{:x}: carrier must be saved immediately",
        save.offset
    );
    let carrier = save.operand(0)?;
    let register_limit = i64::from(code.num_vregs) + i64::from(code.num_args);
    ensure!(
        carrier >= 0 && carrier < i64::from(code.num_vregs),
        "pc 0x{:x}: carrier must be local",
        save.offset
    );
    // The compiler's reject-only handler is the unique trailing wrapper.
    let wrappers: Vec<_> = layout
        .regions
        .iter()
        .filter(|r| {
            instructions
                .iter()
                .filter(|i| i.offset >= r.handler)
                .all(|i| {
                    matches!(
                        i.name.as_str(),
                        "sta" | "lda" | "asyncfunctionreject" | "return"
                    )
                })
                && instructions
                    .iter()
                    .any(|i| i.offset >= r.handler && i.name == "asyncfunctionreject")
        })
        .collect();
    ensure!(
        wrappers.len() == 1,
        "requires unique compiler catch-all wrapper"
    );
    let region = wrappers[0];
    ensure!(
        layout
            .regions
            .last()
            .is_some_and(|r| r.handler == region.handler),
        "compiler wrapper must follow user catches in serialized dispatch order"
    );
    let handler = instructions
        .iter()
        .position(|i| i.offset == region.handler)
        .context("missing reject handler")?;
    ensure!(enter + 2 < handler, "empty async body");
    // Preserve a fresh local environment and parameter snapshots at their
    // original PCs. No calls, outer writes or hidden function/newTarget reads
    // may move inside the native async rejection boundary. Lexical recovery
    // independently checks allocation size, metadata and capture semantics.
    let mut environment = None;
    let mut stored = std::collections::BTreeSet::new();
    let mut prelude = instructions[..enter].iter();
    while let Some(i) = prelude.next() {
        ensure!(
            !i.operands
                .iter()
                .any(|o| o.kind == OperandKind::Register && o.value == carrier),
            "pc 0x{:x}: carrier used before enter",
            i.offset
        );
        match i.name.strip_prefix("wide.").unwrap_or(&i.name) {
            "nop" => {}
            "mov" if i.operand(0)? >= 0 && i.operand(0)? < i64::from(code.num_vregs) => {}
            "newlexenv" | "newlexenvwithname" if environment.is_none() => {
                environment = Some(i.operand(0)?);
            }
            "ldai" | "ldundefined" => {
                // A compiler may hoist a constant above enter. Preserve both
                // the load and save. No observable operation is moved.
                let store = prelude
                    .next()
                    .context("missing constant save before enter")?;
                ensure!(
                    store.name == "sta"
                        && (0..i64::from(code.num_vregs)).contains(&store.operand(0)?)
                        && store.operand(0)? != carrier,
                    "pc 0x{:x}: invalid constant save before enter",
                    store.offset
                );
            }
            "lda" => {
                let size = environment.context("async prelude requires a local environment")?;
                let arg = i.operand(0)?;
                ensure!(
                    arg >= i64::from(code.num_vregs) + 2 && arg < register_limit,
                    "pc 0x{:x}: expected this or explicit argument before enter",
                    i.offset
                );
                let store = prelude.next().context("missing async prelude slot store")?;
                ensure!(
                    matches!(store.name.as_str(), "stlexvar" | "wide.stlexvar")
                        && store.operand(0)? == 0
                        && (0..size).contains(&store.operand(1)?)
                        && stored.insert(store.operand(1)?),
                    "pc 0x{:x}: expected a fresh local slot before enter",
                    store.offset
                );
            }
            _ => anyhow::bail!("pc 0x{:x}: unsupported prelude {}", i.offset, i.name),
        }
    }
    let handler_body = &instructions[handler..];
    let mut reject_index = if handler_body.first().is_some_and(|i| i.name == "sta") {
        let saved = handler_body[0].operand(0)?;
        ensure!(
            saved >= 0 && saved < i64::from(code.num_vregs) && saved != carrier,
            "pc 0x{:x}: reject exception save overwrites carrier",
            region.handler
        );
        1
    } else {
        0
    };
    if reject_index == 1 && handler_body.get(1).is_some_and(|i| i.name == "lda") {
        ensure!(
            handler_body[1].operand(0)? == handler_body[0].operand(0)?,
            "pc 0x{:x}: reject reload changes exception",
            handler_body[1].offset
        );
        reject_index += 1;
    }
    ensure!(
        handler_body.len() == reject_index + 2,
        "pc 0x{:x}: reject handler has extra effects",
        region.handler
    );
    let reject = &handler_body[reject_index];
    ensure!(
        reject.name == "asyncfunctionreject" && handler_body[reject_index + 1].name == "return",
        "pc 0x{:x}: malformed reject handler/carrier",
        region.handler
    );
    ensure!(
        region.handler_end == region.handler || region.handler_end == code.bytes.len() as u32,
        "pc 0x{:x}: reject handler size mismatch",
        region.handler
    );

    let body = &instructions[enter + 2..handler];
    let reject_carrier = reject.operand(0)?;
    let mut carrier_proof = carrier::Proof::default();
    if reject_carrier != carrier {
        ensure!(
            (0..i64::from(code.num_vregs)).contains(&reject_carrier)
                && !(handler_body[0].name == "sta"
                    && handler_body[0].operand(0)? == reject_carrier)
                && region.start >= body[0].offset,
            "pc 0x{:x}: invalid reject carrier alias",
            region.handler
        );
        carrier_proof = carrier::copies(
            body,
            &layout,
            carrier,
            reject_carrier,
            region.handler,
            code.num_vregs,
            register_limit,
        )?;
        ensure!(
            !carrier_proof.removed.is_empty(),
            "missing reject carrier copy"
        );
    }
    let copies = carrier_proof.removed;
    ensure!(
        layout
            .regions
            .iter()
            .filter(|r| r.handler != region.handler)
            .all(|r| r.start >= body[0].offset
                && r.end <= region.handler
                && r.handler >= body[0].offset
                && r.handler < region.handler),
        "user catch escapes the async body"
    );
    let mut normalized = instructions[..handler].to_vec();
    let mut protocol = std::collections::BTreeSet::new();
    let mut awaits = Vec::new();
    let mut resume_edges = Vec::new();
    for (index, i) in instructions[..handler].iter().enumerate() {
        if i.name != "asyncfunctionawaituncaught" {
            continue;
        }
        let mut cursor = index;
        let mut positions_in_tail = [0usize; 13];
        for pos in &mut positions_in_tail {
            while cursor < handler && instructions[cursor].name == "mov" {
                cursor += 1;
            }
            ensure!(cursor < handler, "truncated await protocol");
            *pos = cursor;
            cursor += 1;
        }
        let span = &instructions[index..cursor];
        let tail = positions_in_tail.map(|pos| &instructions[pos]);
        let names = [
            "asyncfunctionawaituncaught",
            "suspendgenerator",
            "lda",
            "resumegenerator",
            "sta",
            "lda",
            "getresumemode",
            "sta",
            "ldai",
            "eq",
            "jeqz",
            "lda",
            "throw",
        ];
        ensure!(
            tail.iter()
                .zip(names)
                .enumerate()
                .all(|(j, (i, n))| i.name == n || (j == 8 && i.name == "lda")),
            "pc 0x{:x}: unrecognized await/resume protocol",
            i.offset
        );
        let continuation = crate::cfg::jump_target(tail[10])?;
        let result = tail[4].operand(0)?;
        let mode = tail[7].operand(0)?;
        ensure!(
            [0, 1, 2, 5]
                .iter()
                .all(|&j| tail[j].operand(0).ok() == Some(carrier))
                && result != carrier
                && mode != carrier
                && result != mode
                && result >= 0
                && result < i64::from(code.num_vregs)
                && mode >= 0
                && mode < i64::from(code.num_vregs)
                && is_one(tail[8], instructions, &layout)?
                && tail[9].operand(1)? == mode
                && tail[11].operand(0)? == result
                && continuation >= body[0].offset
                && continuation < region.handler
                && positions
                    .get(&continuation)
                    .is_some_and(|&n| instructions[n].name != "return"),
            "pc 0x{:x}: malformed await carrier, result or resume mode",
            i.offset
        );
        // Extra local copies are admissible only if the very same
        // snapshots were already committed on every entry to the await.
        // Neither the source nor the destination can be a resume scratch.
        if span.len() != tail.len() {
            carrier::verify_refreshes(
                instructions,
                &layout,
                index,
                span,
                &copies,
                [carrier, result, mode],
                code.num_vregs,
            )?;
        }
        let dispatch = layout.dispatch(i.offset);
        ensure!(
            span.iter().all(|i| layout.dispatch(i.offset) == dispatch),
            "pc 0x{:x}: await and resume rejection have different catch dispatch",
            i.offset
        );
        // On rejection native await throws before the compiler's result/mode
        // saves. Those scratch values must be dead in every user catch path.
        if let crate::exception::Dispatch::Handler(target) = dispatch
            && target != region.handler
        {
            ensure!(
                dead_before_read(
                    instructions,
                    &layout,
                    target,
                    result,
                    Some(region.handler),
                    register_limit
                )? && dead_before_read(
                    instructions,
                    &layout,
                    target,
                    mode,
                    Some(region.handler),
                    register_limit
                )?,
                "pc 0x{:x}: catch observes await resume scratch registers",
                i.offset
            );
        }
        ensure!(
            dead_before_read(
                instructions,
                &layout,
                continuation,
                mode,
                Some(region.handler),
                register_limit
            )?,
            "pc 0x{:x}: continuation observes resume mode",
            i.offset
        );
        awaits.push(i.offset);
        for (j, raw) in span.iter().enumerate() {
            protocol.insert(raw.offset);
            normalized[index + j].name = "nop".into();
            normalized[index + j].operands.clear();
            normalized[index + j].acc = AccEffect::None;
        }
        normalized[index].name = "async.await".into();
        normalized[index].acc = AccEffect::ReadWrite;
        normalized[positions_in_tail[4]] = tail[4].clone(); // fulfilled resume result
        normalized[positions_in_tail[9]].name = "ldfalse".into(); // eq(mode, THROW) on fulfillment
        normalized[positions_in_tail[9]].acc = AccEffect::Write;
        if instructions
            .get(cursor)
            .is_none_or(|next| continuation != next.offset)
        {
            // O2 can share an epilogue or jump back to a loop test.
            // A successful native await unconditionally takes the original
            // fulfillment edge. A rejection still throws at the await PC.
            // Put the edge at the last protocol PC. Otherwise the
            // removed rejection arm leaves a dead fallthrough predecessor
            // of the next user block inside a protected region.
            let branch = tail[10];
            let last = tail[12];
            let mut displacement = branch.operands.last().context("resume branch")?.clone();
            displacement.value = i64::from(continuation) - i64::from(last.offset);
            normalized[positions_in_tail[12]] = Instruction {
                name: "jmp".into(),
                acc: AccEffect::None,
                operands: vec![displacement],
                ..last.clone()
            };
            resume_edges.push((branch.offset, continuation));
        }
    }
    let mut resolves = Vec::new();
    let mut paired_returns = std::collections::BTreeSet::new();
    for (index, i) in body
        .iter()
        .enumerate()
        .filter(|(_, i)| i.name == "asyncfunctionresolve")
    {
        let end = body[index + 1..]
            .iter()
            .position(|j| !copies.contains(&j.offset))
            .map(|delta| index + 1 + delta)
            .context("missing return after resolve")?;
        ensure!(
            body[end].name == "return"
                && if reject_carrier == carrier {
                    i.operand(0)? == carrier
                } else {
                    carrier_proof.resolves.contains(&i.offset)
                },
            "pc 0x{:x}: resolve must use carrier and immediately return",
            i.offset
        );
        protocol.extend(body[index + 1..end].iter().map(|i| i.offset));
        paired_returns.insert(body[end].offset);
        resolves.push(i.offset);
    }
    // Check targets after collecting both the await and resolve protocols.
    for (pc, target) in resume_edges {
        ensure!(
            !protocol.contains(&target) || awaits.contains(&target),
            "pc 0x{pc:x}: fulfillment enters removed protocol"
        );
    }
    for (index, i) in body.iter().enumerate() {
        let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
        ensure!(
            i.offset >= region.start
                && (i.offset < region.end || (index + 1 == body.len() && name == "return")),
            "pc 0x{:x}: body outside compiler wrapper",
            i.offset
        );
        if protocol.contains(&i.offset) || copies.contains(&i.offset) {
            continue;
        }
        if name == "asyncfunctionresolve" {
            continue;
        }
        ensure!(
            !name.contains("async")
                && !name.contains("await")
                && !name.contains("suspend")
                && !name.contains("resume")
                && !name.contains("generator")
                && !name.contains("concurrent")
                && !name.contains("sendable"),
            "pc 0x{:x}: unsupported protocol {}",
            i.offset,
            name
        );
        ensure!(
            carrier_proof.ordinary.contains(&i.offset)
                || (!reads_register(i, carrier, register_limit)?
                    && (!writes_register(i, carrier)
                        || (reject_carrier != carrier && matches!(name, "sta" | "mov")))),
            "pc 0x{:x}: carrier escapes or is overwritten",
            i.offset
        );
        if crate::cfg::is_jump(name) {
            let target = crate::cfg::jump_target(i)?;
            ensure!(
                target >= body[0].offset
                    && target < region.handler
                    && (!protocol.contains(&target) || awaits.contains(&target))
                    && positions
                        .get(&target)
                        .is_some_and(|&n| instructions[n].name != "return"),
                "pc 0x{:x}: branch enters removed protocol or return",
                i.offset
            );
        }
        if name == "return" {
            ensure!(
                paired_returns.contains(&i.offset),
                "pc 0x{:x}: unresolved return",
                i.offset
            );
        }
        ensure!(
            name != "returnundefined",
            "pc 0x{:x}: unresolved implicit return",
            i.offset
        );
    }
    ensure!(
        body.last().is_some_and(|i| crate::cfg::is_exit(&i.name)),
        "normal entry into reject handler"
    );
    ensure!(
        layout
            .regions
            .iter()
            .filter(|r| r.handler != region.handler)
            .all(|r| !protocol.contains(&r.handler)),
        "user handler enters await protocol"
    );
    let retained_layout = ExceptionLayout {
        regions: layout
            .regions
            .iter()
            .filter(|r| r.handler != region.handler)
            .cloned()
            .collect(),
    };
    // A removed enter leaves a private carrier in the accumulator. Prove on
    // every normal/exception edge that no source operation can observe it.
    let mut pending = vec![(enter + 2, true)];
    let mut seen = std::collections::BTreeSet::new();
    while let Some((index, mut tainted)) = pending.pop() {
        if !seen.insert((index, tainted)) {
            continue;
        }
        let i = normalized
            .get(index)
            .context("normal entry into reject handler")?;
        if matches!(i.acc, AccEffect::Read | AccEffect::ReadWrite) {
            ensure!(!tainted, "pc 0x{:x}: accumulator leaks carrier", i.offset);
        }
        if matches!(i.acc, AccEffect::Write | AccEffect::ReadWrite) {
            tainted = false;
        }
        if let crate::exception::Dispatch::Handler(target) = retained_layout.dispatch(i.offset) {
            pending.push((*positions.get(&target).context("catch target")?, false));
        }
        if crate::cfg::is_jump(&i.name) {
            let target = crate::cfg::jump_target(i)?;
            pending.push((*positions.get(&target).context("jump boundary")?, tainted));
        }
        if !crate::cfg::is_exit(&i.name) && i.name != "jmp" {
            pending.push((index + 1, tainted));
        }
    }
    let removed_offsets: Vec<_> = [enter_instruction.offset, save.offset]
        .into_iter()
        .chain(resolves.iter().copied())
        .chain(copies.iter().copied())
        .chain(protocol.iter().copied().filter(|pc| {
            !copies.contains(pc)
                && !awaits.contains(pc)
                && positions
                    .get(pc)
                    .is_some_and(|&n| normalized[n].name == "nop")
        }))
        .chain(handler_body.iter().map(|i| i.offset))
        .chain(checked.removed)
        .collect();
    let removed: std::collections::BTreeSet<_> = removed_offsets.iter().copied().collect();
    for i in &mut normalized {
        if removed.contains(&i.offset) {
            i.name = "nop".into();
            i.operands.clear();
            i.acc = AccEffect::None;
        }
    }
    Ok(Recovery {
        instructions: normalized,
        layout: retained_layout,
        origin: AsyncOrigin {
            owner_method: method.offset,
            enter_offset: enter_instruction.offset,
            resolve_offsets: resolves,
            reject_handler: region.handler,
            reject_carrier_copies: copies.into_iter().collect(),
            removed_offsets,
            await_offsets: awaits,
            proof: "isolated local carrier; bounded await/resume pattern and dead resume scratch; preserved user catch dispatch; each resolve immediately returns; isolated compiler reject handler".into(),
        },
    })
}

// es2abc may hoist the THROW-mode constant when a function awaits twice.
// Compiler constants may be defined after guards and early returns. Only the
// reaching value at this exact comparison matters; exception paths participate.
fn is_one(i: &Instruction, instructions: &[Instruction], layout: &ExceptionLayout) -> Result<bool> {
    if i.name == "ldai" {
        return Ok(i.operand(0)? == 1);
    }
    if i.name != "lda" {
        return Ok(false);
    }
    constant_one_at(instructions, layout, i.offset, i.operand(0)?)
}

/// A later register reuse is harmless unless control flow brings it back to
/// this comparison. Track definite numeric-one facts on normal and exceptional
/// edges; a failed write sends its prestate, with an unknown exception ACC.
fn constant_one_at(
    instructions: &[Instruction],
    layout: &ExceptionLayout,
    query: u32,
    register: i64,
) -> Result<bool> {
    use std::collections::BTreeMap;
    let positions: BTreeMap<_, _> = instructions
        .iter()
        .enumerate()
        .map(|(n, i)| (i.offset, n))
        .collect();
    // (ACC is numeric 1, register is numeric 1); None means unreachable.
    let mut entries = vec![None; instructions.len()];
    entries[0] = Some((false, false));
    let mut pending = crate::flow::WorkList::new(
        instructions.len(),
        instructions.len().saturating_mul(8),
        "async_analysis_limit",
    );
    pending.push(0);
    while let Some(index) = pending.pop()? {
        let i = &instructions[index];
        let (mut acc_one, mut register_one) = entries[index].unwrap();
        let mut successors = Vec::with_capacity(3);
        if crate::effects::effect(i) != crate::effects::Effect::Pure
            && let crate::exception::Dispatch::Handler(handler) = layout.dispatch(i.offset)
        {
            successors.push((
                *positions
                    .get(&handler)
                    .context("invalid constant-proof handler")?,
                (false, register_one),
            ));
        }
        match i.name.as_str() {
            "ldai" => acc_one = i.operand(0)? == 1,
            "lda" => acc_one = i.operand(0)? == register && register_one,
            "sta" if i.operand(0)? == register => register_one = acc_one,
            "mov" if i.operand(0)? == register => {
                register_one = i.operand(1)? == register && register_one;
            }
            _ if matches!(i.acc, AccEffect::Write | AccEffect::ReadWrite) => acc_one = false,
            _ => {}
        }
        let state = (acc_one, register_one);
        if crate::cfg::is_jump(&i.name) {
            let target = crate::cfg::jump_target(i)?;
            successors.push((
                *positions
                    .get(&target)
                    .context("invalid constant-proof branch")?,
                state,
            ));
        }
        if !crate::cfg::is_exit(&i.name) && i.name != "jmp" && index + 1 < instructions.len() {
            successors.push((index + 1, state));
        }
        for (next, incoming) in successors {
            let joined =
                entries[next].map_or(incoming, |old| (old.0 && incoming.0, old.1 && incoming.1));
            if entries[next] != Some(joined) {
                entries[next] = Some(joined);
                pending.push(next);
            }
        }
    }
    let index = *positions
        .get(&query)
        .context("invalid constant-proof query")?;
    Ok(entries[index].is_some_and(|(_, value)| value))
}

#[cfg(test)]
mod constant_tests {
    use super::*;
    use crate::isa::Operand;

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
        assert!(constant_one_at(&ops, &layout, 2, 3).unwrap());
        ops[5].name = "jmp".into();
        ops[5].acc = None;
        ops[5].operands = vec![Operand {
            name: "target".into(),
            kind: OperandKind::Signed,
            value: -3,
        }];
        assert!(!constant_one_at(&ops, &layout, 2, 3).unwrap());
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
        assert!(constant_one_at(&ops, &layout, 6, 3).unwrap());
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
        assert!(!constant_one_at(&ops, &layout, 6, 3).unwrap());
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
        assert!(!constant_one_at(&ops, &layout, 8, 3).unwrap());
        ops[5].name = "nop".into();
        ops[5].acc = None;
        ops[5].operands.clear();
        assert!(constant_one_at(&ops, &layout, 8, 3).unwrap());
    }
}
