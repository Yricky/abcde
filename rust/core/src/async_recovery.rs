//! Bounded proof of the compiler's no-await async wrapper. Raw Code stays intact;
//! all later analyses receive the same PC-preserving normalized instruction view.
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
    ensure!(
        layout.regions.len() == 1,
        "requires one compiler catch-all wrapper"
    );
    let region = &layout.regions[0];
    let handler = instructions
        .iter()
        .position(|i| i.offset == region.handler)
        .context("missing reject handler")?;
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
    ensure!(
        carrier >= 0 && carrier < i64::from(code.num_vregs),
        "pc 0x{:x}: carrier must be local",
        save.offset
    );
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
    // Reject every alternate protocol even if it would be unreachable.
    for i in instructions {
        let name = i.name.as_str();
        ensure!(
            !crate::cfg::is_jump(name),
            "pc 0x{:x}: branches are outside no-await proof",
            i.offset
        );
        ensure!(
            !name.contains("await")
                && !name.contains("suspend")
                && !name.contains("resume")
                && !name.contains("generator")
                && !name.contains("concurrent")
                && !name.contains("sendable"),
            "pc 0x{:x}: unsupported protocol {}",
            i.offset,
            name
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
    let mut initialized_acc = false;
    let mut resolves = Vec::new();
    for (index, i) in body.iter().enumerate() {
        let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
        ensure!(
            i.offset >= region.start
                && (i.offset < region.end || (index + 1 == body.len() && name == "return")),
            "pc 0x{:x}: body outside compiler wrapper",
            i.offset
        );
        if name == "asyncfunctionresolve" {
            ensure!(
                initialized_acc
                    && i.operand(0)? == carrier
                    && index + 2 == body.len()
                    && body[index + 1].name == "return",
                "pc 0x{:x}: resolve must use carrier and immediately return",
                i.offset
            );
            resolves.push(i.offset);
            continue;
        }
        ensure!(
            !name.contains("async"),
            "pc 0x{:x}: unexpected async opcode {}",
            i.offset,
            name
        );
        ensure!(
            !i.operands
                .iter()
                .any(|o| o.kind == OperandKind::Register && o.value == carrier),
            "pc 0x{:x}: carrier escapes or is overwritten",
            i.offset
        );
        // ISA range_1 also marks this opcode despite its name lacking "range".
        // Its excluded-key register list is unproved; reject before any later
        // source-lowering decision can accidentally certify carrier isolation.
        ensure!(
            name != "createobjectwithexcludedkeys",
            "pc 0x{:x}: unproven implicit register range in {}",
            i.offset,
            i.name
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
                count >= 0
                    && start >= 0
                    && end <= i64::from(code.num_vregs) + i64::from(code.num_args)
                    && !(start <= carrier && carrier < end),
                "pc 0x{:x}: implicit range reads carrier or is invalid",
                i.offset
            );
        }
        if matches!(i.acc, AccEffect::Read | AccEffect::ReadWrite) {
            ensure!(
                initialized_acc,
                "pc 0x{:x}: accumulator leaks carrier",
                i.offset
            );
        }
        if matches!(i.acc, AccEffect::Write | AccEffect::ReadWrite) {
            initialized_acc = true;
        }
        if crate::cfg::is_exit(name) {
            ensure!(
                (index + 1 == body.len()
                    && (name == "throw" || (name == "return" && !resolves.is_empty())))
                    || (name == "throw"
                        && index + 4 == body.len()
                        && body[index + 1].name == "ldundefined"
                        && body[index + 2].name == "asyncfunctionresolve"
                        && body[index + 3].name == "return"),
                "pc 0x{:x}: unresolved or non-final completion",
                i.offset
            );
        }
    }
    ensure!(
        body.last()
            .is_some_and(|i| i.name == "throw" || (i.name == "return" && !resolves.is_empty())),
        "pc 0x{:x}: normal entry into reject handler",
        region.handler
    );
    let removed_offsets: Vec<_> = [enter_instruction.offset, save.offset]
        .into_iter()
        .chain(resolves.iter().copied())
        .chain(handler_body.iter().map(|i| i.offset))
        .collect();
    let mut normalized = instructions[..handler].to_vec();
    for i in &mut normalized {
        if removed_offsets.contains(&i.offset) {
            i.name = "nop".into();
            i.operands.clear();
            i.acc = AccEffect::None;
        }
    }
    Ok(Recovery {
        instructions: normalized,
        origin: AsyncOrigin {
            owner_method: method.offset,
            enter_offset: enter_instruction.offset,
            resolve_offsets: resolves,
            reject_handler: region.handler,
            removed_offsets,
            await_offsets: vec![],
            proof: "unique local carrier; straight-line no-await body covered by one catch-all; resolve immediately returns; isolated reject-only handler".into(),
        },
    })
}
