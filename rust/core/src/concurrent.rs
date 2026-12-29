//! Ark's concurrent function kind applies to both ordinary and async
//! functions. The VM passes ACC and the current function to a host
//! callback. Only the compiler's terminal notification can be expressed
//! by a native "use concurrent" directive.
use crate::{
    abc::{Abc, Method},
    cfg::{is_jump, jump_target},
    exception::ExceptionLayout,
    isa::Instruction,
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

const NOTIFY: &str = "callruntime.notifyconcurrentresult";

#[derive(Clone, Debug, serde::Serialize)]
pub struct ConcurrentOrigin {
    pub owner_method: u32,
    pub asynchronous: bool,
    pub notify_offsets: Vec<u32>,
    pub module_requests: BTreeSet<u32>,
}

pub(crate) struct Verified {
    pub origin: ConcurrentOrigin,
    pub instructions: Vec<Instruction>,
    pub removed: BTreeSet<u32>,
}

pub(crate) fn normalize(
    abc: &Abc,
    method: &Method,
    ins: &[Instruction],
) -> Result<Option<Verified>> {
    if method.function_kind() != 7 {
        return Ok(None);
    }
    verify(abc, method, ins)
        .map(Some)
        .context("unsupported_concurrent_protocol")
}

fn verify(abc: &Abc, method: &Method, ins: &[Instruction]) -> Result<Verified> {
    let code = method.code.as_ref().context("missing concurrent body")?;
    let layout = ExceptionLayout::new(code, ins)?;
    let module_requests = abc
        .concurrent_requests(method)?
        .context("missing concurrent request annotation")?;
    let asynchronous = ins.iter().any(|i| i.name == "asyncfunctionenter");
    let mut boundaries = BTreeSet::new();
    for r in &layout.regions {
        boundaries.extend([r.start, r.end, r.handler, r.handler_end]);
    }
    for i in ins.iter().filter(|i| is_jump(&i.name)) {
        boundaries.insert(jump_target(i)?);
    }
    let mut removed = BTreeSet::new();
    let mut returns = BTreeSet::new();
    let mut notify_offsets = vec![];
    for (at, i) in ins.iter().enumerate().filter(|(_, i)| i.name == NOTIFY) {
        ensure!(i.operands.is_empty(), "invalid notification operands");
        let mut first = at;
        let mut next = at + 1;
        // A spilled reject carrier can be refreshed around the
        // notification. Keep all such moves for the async verifier.
        if asynchronous {
            while first > 0 && ins[first - 1].name == "mov" {
                first -= 1
            }
            while ins.get(next).is_some_and(|x| x.name == "mov") {
                next += 1
            }
        }
        if let Some(load) = ins.get(next).filter(|x| x.name == "lda") {
            let prev = first.checked_sub(1).context("missing concurrent result")?;
            let save = &ins[prev];
            let reg = load.operand(0)?;
            ensure!(
                (save.name == "sta" || !asynchronous && save.name == "lda")
                    && save.operand(0)? == reg
                    && ins[first..next]
                        .iter()
                        .filter(|x| x.name == "mov")
                        .all(|x| x.operands.iter().all(|o| o.value != reg)),
                "notification and return use different values"
            );
            if asynchronous {
                ensure!(
                    (0..i64::from(code.num_vregs)).contains(&reg),
                    "async notification requires local result"
                );
                removed.insert(save.offset);
                first = prev;
            }
            removed.insert(load.offset);
            next += 1;
        }
        let ret = ins.get(next).context("missing return after notification")?;
        if asynchronous {
            ensure!(
                first > 0
                    && matches!(
                        ins[first - 1].name.as_str(),
                        "asyncfunctionresolve" | "asyncfunctionreject"
                    )
                    && ret.name == "return",
                "expected a settled promise at notification"
            );
        } else if ret.name == "returnundefined" {
            ensure!(
                next == at + 1 && at > 0 && ins[at - 1].name == "ldundefined",
                "implicit result must be undefined"
            );
        } else {
            ensure!(ret.name == "return", "notification must precede a return");
        }
        // No branch may bypass the save or the notification.
        ensure!(
            ins[first..=next]
                .iter()
                .all(|x| !boundaries.contains(&x.offset)),
            "branch or exception boundary enters concurrent completion"
        );
        ensure!(
            returns.insert(ret.offset),
            "duplicate concurrent completion"
        );
        removed.insert(i.offset);
        notify_offsets.push(i.offset);
    }
    ensure!(
        ins.iter()
            .filter(|i| matches!(i.name.as_str(), "return" | "returnundefined"))
            .all(|i| returns.contains(&i.offset)),
        "return bypasses concurrent notification"
    );
    let instructions = ins
        .iter()
        .filter(|i| !removed.contains(&i.offset))
        .cloned()
        .collect();
    Ok(Verified {
        origin: ConcurrentOrigin {
            owner_method: method.offset,
            asynchronous,
            notify_offsets,
            module_requests,
        },
        instructions,
        removed,
    })
}
