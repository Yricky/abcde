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
use crate::{
    abc::Method,
    exception::ExceptionLayout,
    isa::{AccEffect, Instruction, OperandKind},
};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, serde::Serialize)]
pub struct AsyncOrigin {
    pub owner_method: u32,
    pub enter_offset: u32,
    pub resolve_offsets: Vec<u32>,
    pub reject_handler: u32,
    pub removed_offsets: Vec<u32>,
    pub await_offsets: Vec<u32>,
    pub proof: String,
}

pub struct Recovery {
    pub instructions: Vec<Instruction>,
    pub origin: AsyncOrigin,
    pub layout: ExceptionLayout,
}

pub fn recover(method: &Method, instructions: &[Instruction]) -> Result<Recovery> {
    let code = method.code.as_ref().context("async method has no code")?;
    ensure!(
        method.function_kind() == 4,
        "requires async function kind 4"
    );
    ensure!(
        instructions.len() <= 100_000,
        "async_analysis_limit: instruction budget exceeded"
    );
    let layout = ExceptionLayout::new(code, instructions)?;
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
    for i in &instructions[..enter] {
        ensure!(
            i.name == "nop"
                || (i.name == "mov"
                    && i.operand(0)? >= 0
                    && i.operand(0)? < i64::from(code.num_vregs)),
            "pc 0x{:x}: unsupported prelude {}",
            i.offset,
            i.name
        );
        ensure!(
            !i.operands
                .iter()
                .any(|o| o.kind == OperandKind::Register && o.value == carrier),
            "pc 0x{:x}: carrier used before enter",
            i.offset
        );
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
        reject.name == "asyncfunctionreject"
            && reject.operand(0)? == carrier
            && handler_body[reject_index + 1].name == "return",
        "pc 0x{:x}: malformed reject handler/carrier",
        region.handler
    );
    ensure!(
        region.handler_end == region.handler || region.handler_end == code.bytes.len() as u32,
        "pc 0x{:x}: reject handler size mismatch",
        region.handler
    );

    let body = &instructions[enter + 2..handler];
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
    for (index, i) in instructions[..handler].iter().enumerate() {
        if i.name != "asyncfunctionawaituncaught" {
            continue;
        }
        let tail = instructions
            .get(index..index + 14)
            .context("truncated await protocol")?;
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
            tail[..13]
                .iter()
                .zip(names)
                .enumerate()
                .all(|(j, (i, n))| i.name == n || (j == 8 && i.name == "lda")),
            "pc 0x{:x}: unrecognized await/resume protocol",
            i.offset
        );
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
                && is_one(&tail[8], instructions, index, &layout)?
                && tail[9].operand(1)? == mode
                && tail[11].operand(0)? == result
                && crate::cfg::jump_target(&tail[10])? == tail[13].offset,
            "pc 0x{:x}: malformed await carrier, result or resume mode",
            i.offset
        );
        let dispatch = layout.dispatch(i.offset);
        ensure!(
            tail[..13]
                .iter()
                .all(|i| layout.dispatch(i.offset) == dispatch),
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
                    region.handler,
                    register_limit
                )? && dead_before_read(
                    instructions,
                    &layout,
                    target,
                    mode,
                    region.handler,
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
                tail[13].offset,
                mode,
                region.handler,
                register_limit
            )?,
            "pc 0x{:x}: continuation observes resume mode",
            i.offset
        );
        awaits.push(i.offset);
        for j in 0..13 {
            protocol.insert(tail[j].offset);
            normalized[index + j].name = "nop".into();
            normalized[index + j].operands.clear();
            normalized[index + j].acc = AccEffect::None;
        }
        normalized[index].name = "async.await".into();
        normalized[index].acc = AccEffect::ReadWrite;
        normalized[index + 4] = tail[4].clone(); // fulfilled resume result
        normalized[index + 9].name = "ldfalse".into(); // eq(mode, THROW) on fulfillment
        normalized[index + 9].acc = AccEffect::Write;
    }
    let mut resolves = Vec::new();
    for (index, i) in body.iter().enumerate() {
        let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
        ensure!(
            i.offset >= region.start
                && (i.offset < region.end || (index + 1 == body.len() && name == "return")),
            "pc 0x{:x}: body outside compiler wrapper",
            i.offset
        );
        if protocol.contains(&i.offset) {
            continue;
        }
        if name == "asyncfunctionresolve" {
            ensure!(
                i.operand(0)? == carrier && body.get(index + 1).is_some_and(|i| i.name == "return"),
                "pc 0x{:x}: resolve must use carrier and immediately return",
                i.offset
            );
            resolves.push(i.offset);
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
            !reads_register(i, carrier, register_limit)? && !writes_register(i, carrier),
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
                index > 0 && body[index - 1].name == "asyncfunctionresolve",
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
        .chain(protocol.iter().copied().filter(|pc| {
            !awaits.contains(pc)
                && positions
                    .get(pc)
                    .is_some_and(|&n| normalized[n].name == "nop")
        }))
        .chain(handler_body.iter().map(|i| i.offset))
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
            removed_offsets,
            await_offsets: awaits,
            proof: "isolated local carrier; bounded await/resume pattern and dead resume scratch; preserved user catch dispatch; each resolve immediately returns; isolated compiler reject handler".into(),
        },
    })
}

fn writes_register(i: &Instruction, register: i64) -> bool {
    matches!(i.name.as_str(), "sta" | "mov") && i.operand(0).ok() == Some(register)
}
fn reads_register(i: &Instruction, register: i64, register_limit: i64) -> Result<bool> {
    let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
    ensure!(
        name != "createobjectwithexcludedkeys",
        "pc 0x{:x}: unproven implicit register range in {}",
        i.offset,
        name
    );
    if name.contains("range") {
        ensure!(
            matches!(
                name,
                "callrange" | "callthisrange" | "newobjrange" | "supercallthisrange"
            ),
            "pc 0x{:x}: unknown implicit register range",
            i.offset
        );
        let count = i.operand(usize::from(!i.name.starts_with("wide.")))?
            + i64::from(name == "callthisrange");
        let start = i.operands.last().context("range start")?.value;
        let end = start.checked_add(count).context("range overflow")?;
        ensure!(
            count >= 0 && start >= 0 && end <= register_limit,
            "invalid implicit register range"
        );
        if start <= register && register < end {
            return Ok(true);
        }
    }
    Ok(i.operands.iter().enumerate().any(|(n, o)| {
        o.kind == OperandKind::Register
            && o.value == register
            && !(n == 0 && matches!(name, "sta" | "mov"))
    }))
}
fn dead_before_read(
    instructions: &[Instruction],
    layout: &ExceptionLayout,
    start: u32,
    register: i64,
    reject: u32,
    register_limit: i64,
) -> Result<bool> {
    let positions: std::collections::BTreeMap<_, _> = instructions
        .iter()
        .enumerate()
        .map(|(n, i)| (i.offset, n))
        .collect();
    let mut pending = vec![start];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(pc) = pending.pop() {
        if pc == reject || !seen.insert(pc) {
            continue;
        }
        let index = *positions
            .get(&pc)
            .context("invalid scratch liveness boundary")?;
        let i = &instructions[index];
        if reads_register(i, register, register_limit)? {
            return Ok(false);
        }
        if writes_register(i, register) {
            continue;
        }
        if let crate::exception::Dispatch::Handler(target) = layout.dispatch(pc)
            && crate::effects::effect(i) != crate::effects::Effect::Pure
        {
            pending.push(target);
        }
        if crate::cfg::is_jump(&i.name) {
            pending.push(crate::cfg::jump_target(i)?);
        }
        if !crate::cfg::is_exit(&i.name)
            && i.name != "jmp"
            && let Some(next) = instructions.get(index + 1)
        {
            pending.push(next.offset);
        }
    }
    Ok(true)
}

// es2abc may hoist the THROW-mode constant when a function awaits twice.
// Admit only a single unconditional local definition before any control split.
fn is_one(
    i: &Instruction,
    instructions: &[Instruction],
    await_index: usize,
    layout: &ExceptionLayout,
) -> Result<bool> {
    if i.name == "ldai" {
        return Ok(i.operand(0)? == 1);
    }
    if i.name != "lda" {
        return Ok(false);
    }
    let register = i.operand(0)?;
    let writes: Vec<_> = instructions
        .iter()
        .enumerate()
        .filter(|(_, i)| writes_register(i, register))
        .collect();
    if writes.len() != 1 {
        return Ok(false);
    }
    let (index, write) = writes[0];
    Ok(index > 0
        && index < await_index
        && write.name == "sta"
        && instructions[index - 1].name == "ldai"
        && instructions[index - 1].operand(0)? == 1
        && instructions[..index].iter().all(|i| {
            !crate::cfg::is_jump(&i.name)
                && !crate::cfg::is_exit(&i.name)
                && (crate::effects::effect(i) == crate::effects::Effect::Pure
                    || (i.name == "asyncfunctionenter"
                        && layout.dispatch(i.offset) == crate::exception::Dispatch::Propagate))
        })
        && !instructions
            .iter()
            .filter(|i| crate::cfg::is_jump(&i.name))
            .any(|i| crate::cfg::jump_target(i).ok() == Some(write.offset)))
}
