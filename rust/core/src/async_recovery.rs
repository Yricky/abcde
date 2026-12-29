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
    allow_new_target: bool,
    shared_member: bool,
) -> Result<Option<Recovery>> {
    Ok(
        if matches!(method.function_kind(), 4 | 6)
            || method.function_kind() == 7
                && instructions.iter().any(|i| i.name == "asyncfunctionenter")
        {
            Some(
                recover_inner(method, instructions, allow_new_target, shared_member).map_err(
                    |error| {
                        let category = if crate::budget::is_async_analysis_limit(&error) {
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
                    },
                )?,
            )
        } else {
            None
        },
    )
}

pub fn recover(method: &Method, instructions: &[Instruction]) -> Result<Recovery> {
    ensure!(
        method.function_kind() != 7,
        "unsupported_concurrent_context: verify notifications before async recovery"
    );
    recover_inner(method, instructions, false, false)
}

fn recover_inner(
    method: &Method,
    instructions: &[Instruction],
    allow_new_target: bool,
    shared_member: bool,
) -> Result<Recovery> {
    let code = method.code.as_ref().context("async method has no code")?;
    ensure!(
        matches!(method.function_kind(), 4 | 6 | 7),
        "requires a synchronous-entry async function or async arrow"
    );
    if instructions.len() > 100_000 {
        return Err(crate::budget::async_analysis_limit(
            "instruction budget exceeded",
        ));
    }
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
    if instructions.len().saturating_mul(await_count) > 1_000_000 {
        return Err(crate::budget::async_analysis_limit(
            "await proof budget exceeded",
        ));
    }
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
    // original PCs. Only a verified non-arrow creation can supply
    // new.target. No calls, outer writes or FunctionObject reads may
    // move inside the native async rejection boundary. Lexical recovery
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
            "ldai" | "ldundefined" | "lda" => {
                // Hoisted constants and parameters may initialize a fresh
                // lexical slot. Only constants may also use a local save.
                if i.name == "lda" {
                    let arg = i.operand(0)?;
                    ensure!(
                        (i64::from(code.num_vregs) + 2..register_limit).contains(&arg)
                            || allow_new_target
                                && matches!(method.function_kind(), 4 | 7)
                                && arg == i64::from(code.num_vregs) + 1,
                        "pc 0x{:x}: expected this or explicit argument before enter",
                        i.offset
                    );
                }
                let store = prelude.next().context("missing async prelude store")?;
                if store.name == "sta" && i.name != "lda" {
                    ensure!(
                        (0..i64::from(code.num_vregs)).contains(&store.operand(0)?)
                            && store.operand(0)? != carrier,
                        "pc 0x{:x}: invalid constant save before enter",
                        store.offset
                    );
                } else {
                    let size = environment.context("async prelude requires a local environment")?;
                    ensure!(
                        matches!(store.name.as_str(), "stlexvar" | "wide.stlexvar")
                            && store.operand(0)? == 0
                            && (0..size).contains(&store.operand(1)?)
                            && stored.insert(store.operand(1)?),
                        "pc 0x{:x}: expected a fresh local slot before enter",
                        store.offset
                    );
                }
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
    let mut resume_reads = carrier_proof.resume_reads;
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
    let equalities = std::cell::OnceCell::new();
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
        let active = i.operand(0)?;
        let reads = [0, 1, 2, 5].map(|j| tail[j]);
        ensure!(
            reads.iter().all(|op| op.operand(0).ok()==Some(active))
                && (if reject_carrier==carrier {active==carrier}
                    else { reads.iter().all(|op|resume_reads.remove(&op.offset)) })
                && result != active
                && mode != active
                && result != mode
                // A fulfilled result is an ordinary committed store. O2
                // can reuse a dead parameter, while implicit arguments
                // and observable rejection scratch remain forbidden.
                && ((0..i64::from(code.num_vregs)).contains(&result)
                    || (i64::from(code.num_vregs)+3..register_limit).contains(&result))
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
        // The old mode slot may be read only before its protocol store.
        if span.len() != tail.len() {
            carrier::verify_refreshes(
                instructions,
                &layout,
                index,
                span,
                &copies,
                [active, result, mode],
                code,
                &equalities,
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
    ensure!(
        resume_reads.is_empty(),
        "async carrier read outside a verified await"
    );
    let mut resolves = Vec::new();
    let mut paired_returns = std::collections::BTreeSet::new();
    for (index, i) in body
        .iter()
        .enumerate()
        .filter(|(_, i)| i.name == "asyncfunctionresolve")
    {
        // O2 refreshes exception snapshots even between resolve and
        // return. This straight-line suffix cannot throw or observe any
        // register after these local writes. Retain PCs as nops and
        // reject all incoming branches and handler entries below.
        let mut end = index + 1;
        let locals = i64::from(code.num_vregs);
        while let Some(j) = body.get(end).filter(|j| j.name == "mov") {
            if !copies.contains(&j.offset) {
                let (dest, src) = (j.operand(0)?, j.operand(1)?);
                ensure!(
                    (0..locals).contains(&dest)
                        && ![carrier, reject_carrier].contains(&dest)
                        && ((0..locals).contains(&src)
                            || (locals + 2..register_limit).contains(&src))
                        && ![carrier, reject_carrier].contains(&src),
                    "pc 0x{:x}: invalid local snapshot after resolve",
                    j.offset
                );
                let raw = &mut normalized[enter + 2 + end];
                raw.name = "nop".into();
                raw.acc = AccEffect::None;
                raw.operands.clear();
            }
            end += 1;
        }
        ensure!(end < body.len(), "missing return after resolve");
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
        if protocol.contains(&i.offset)
            || copies.contains(&i.offset)
            || carrier_proof.dead.contains(&i.offset)
        {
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
                && (!name.contains("sendable")
                    || shared_member
                        && (name == crate::sendable::SELF
                            || crate::sendable::shared_import(name).is_some())),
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
            .all(|r| !protocol.contains(&r.handler) && !paired_returns.contains(&r.handler)),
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
        .chain(carrier_proof.dead.iter().copied())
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
            proof: "isolated local carrier; bounded await/resume pattern and dead resume scratch; preserved user catch dispatch; each resolve returns through a private copy suffix; isolated compiler reject handler".into(),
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
    Ok(crate::flow::integer_at(instructions, layout, i.offset, i.operand(0)?)? == Some(1))
}
