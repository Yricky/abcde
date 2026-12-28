//! A verified pending exception carried through a compiler finalizer.
//! Ark uses a private Hole as the no-throw sentinel. A thrown JS value may
//! itself be undefined, null or an object. Preserve the thrown value and
//! record presence independently, without exposing or comparing VM values.
use crate::{
    abc::Code,
    cfg::{is_jump, jump_target},
    exception::{ExceptionLayout, Region},
    flow::{dead_before_read, reads_register, writes_register},
    isa::{AccEffect, Instruction},
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Completions {
    // Map the two control-flow stores and the final test to the owner handler.
    pub(crate) stores: BTreeMap<u32, (u32, bool)>,
    pub(crate) tests: BTreeMap<u32, u32>,
    holes: Vec<usize>,
}

impl Completions {
    pub(crate) fn verify(
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
        iterations: Option<&crate::iteration::Iterations>,
    ) -> Self {
        let mut result = Self::default();
        if !ins.iter().any(|i| i.name == "ldhole")
            || (iterations.is_none() && ins.iter().any(|i| i.name == "getiterator"))
        {
            return result;
        }
        // Use the same whole-method budget as exception table validation.
        if layout.regions.len().saturating_mul(ins.len()) > 1_000_000 {
            return result;
        }
        for r in &layout.regions {
            if let Some(path) = Path::verify(code, ins, layout, r) {
                // Both IteratorClose and user finally use a private Hole.
                // Only the loop verifier can consume a marker overlapping
                // its protocol. A surrounding finally can start after it.
                if iterations.is_some_and(|verified| {
                    verified
                        .loops
                        .iter()
                        .any(|l| path.start < l.end && l.head < path.end)
                }) {
                    continue;
                }
                if result.stores.contains_key(&r.handler)
                    || result.tests.contains_key(&ins[path.comparison].offset)
                    || path
                        .normal
                        .is_some_and(|pos| result.stores.contains_key(&ins[pos].offset))
                {
                    return Self::default();
                }
                result.stores.insert(r.handler, (r.handler, true));
                if let Some(normal) = path.normal {
                    result.stores.insert(ins[normal].offset, (r.handler, false));
                    result.holes.push(normal);
                }
                result.tests.insert(ins[path.comparison].offset, r.handler);
                result.holes.push(path.sentinel);
            }
        }
        result
    }

    pub(crate) fn normalize(&self, ins: &mut [Instruction]) {
        for &pos in &self.holes {
            ins[pos].name = "ldundefined".into();
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.tests.is_empty()
    }
}

struct Path {
    start: usize,
    end: usize,
    normal: Option<usize>,
    comparison: usize,
    sentinel: usize,
}

impl Path {
    fn verify(
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
        r: &Region,
    ) -> Option<Self> {
        let at = |pc| ins.binary_search_by_key(&pc, |i| i.offset).ok();
        let handler = at(r.handler)?;
        let join = handler + 1;
        let begin = at(r.end)?;
        let local = |reg| (0..i64::from(code.num_vregs)).contains(&reg);
        let limit = i64::from(code.num_vregs) + i64::from(code.num_args);
        let reg = |p: usize| ins.get(p)?.operand(0).ok();
        let op = |p: usize| ins.get(p).map(|i| i.name.as_str());
        let target = |p: usize| at(jump_target(ins.get(p)?).ok()?);
        let skip = |mut p: usize| {
            while op(p) == Some("nop") {
                p += 1;
            }
            p
        };
        // Both O0 and O2 put a single save at the outer catch entry.
        // An inner handler owns the user's catch or an identity rethrow.
        if begin > handler
            || op(handler)? != "sta"
            || !layout.regions.iter().any(|inner| {
                inner.start == r.start && inner.end < r.end && inner.handler < r.handler
            })
        {
            return None;
        }
        let pending = reg(handler)?;
        // O2 may restore different locals on the exceptional edge
        // before meeting the normal path at the first cleanup operation.
        // Retain each copy. Both paths must overwrite ACC before use.
        let mut first = join;
        while matches!(op(first)?, "mov" | "nop") {
            first += 1;
        }
        if !local(pending) || ins.get(first)?.acc != AccEffect::Write {
            return None;
        }
        let normal = if begin == handler {
            None // All normal paths already exit through an inlined cleanup.
        } else {
            let jump = handler.checked_sub(1)?;
            if op(jump)? != "jmp" || !(join..=first).contains(&target(jump)?) {
                return None;
            }
            // O2 uses a parallel-copy edge to carry the result and
            // other live values alongside the marker. Keep these ordinary
            // stores. Only one copy may read the private marker.
            let mut copies = jump;
            while copies > begin && matches!(op(copies - 1)?, "mov" | "nop") {
                copies -= 1;
            }
            let store = copies.checked_sub(1)?;
            let hole = store.checked_sub(1)?;
            if hole < begin || op(hole)? != "ldhole" || op(store)? != "sta" {
                return None;
            }
            let temp = reg(store)?;
            let mut saved = temp == pending;
            if !local(temp) {
                return None;
            }
            for i in &ins[copies..jump] {
                if i.name == "nop" {
                    continue;
                }
                let (dst, src) = (i.operand(0).ok()?, i.operand(1).ok()?);
                if !saved && dst == pending && src == temp {
                    saved = true;
                } else if [dst, src].iter().any(|&v| v == temp || v == pending) {
                    return None;
                }
            }
            if !saved
                || (temp != pending
                    && !dead_before_read(ins, layout, ins[target(jump)?].offset, temp, None, limit)
                        .ok()?)
            {
                return None;
            }
            Some(hole)
        };
        // The cleanup can contain arbitrary user effects. Its pending
        // exception register must remain private and unchanged throughout.
        let mut test = join;
        while test < ins.len() {
            let i = &ins[test];
            if reads_register(i, pending, limit).ok()? || writes_register(i, pending) {
                break;
            }
            test += 1;
        }
        if op(test)? != "lda" || reg(test)? != pending {
            return None;
        }
        let (tail, sentinel, read, source) = if op(test + 1)? == "sta" && op(test + 2)? == "ldhole"
        {
            // O0 copies the pending value before comparing.
            (test, test + 2, test + 4, reg(test + 1)?)
        } else {
            // Async carrier refreshes become PC-preserving nops.
            let mut before = test;
            while before > join && op(before - 1)? == "nop" {
                before -= 1;
            }
            (
                before.checked_sub(2)?,
                before.checked_sub(2)?,
                test,
                pending,
            )
        };
        let comparison = read + 1;
        let temp = reg(sentinel + 1)?;
        if tail < join
            || op(sentinel)? != "ldhole"
            || op(sentinel + 1)? != "sta"
            || !local(source)
            || !local(temp)
            || source == temp
            || pending == temp
            || op(read)? != "lda"
            || reg(read)? != source
            || op(comparison)? != "noteq"
            || ins[comparison].operand(1).ok()? != temp
        {
            return None;
        }
        let branch = skip(comparison + 1);
        let reload = skip(branch + 1);
        let after = reload + 2;
        let continuation = target(branch)?;
        if op(branch)? != "jeqz"
            || continuation < after
            || op(reload)? != "lda"
            || reg(reload)? != source
            || op(reload + 1)? != "throw"
        {
            return None;
        }
        // The normal edge can skip sibling arms that do not execute the
        // cleanup. Test liveness only on actual exits. A catch wholly
        // inside cleanup may rejoin at the test, never inside it.
        let start = normal.unwrap_or(handler);
        let mut escapes = std::collections::BTreeSet::from([ins[continuation].offset]);
        for other in &layout.regions {
            let dest = at(other.handler)?;
            let nested = (join..=tail).contains(&dest)
                && other.start >= ins[join].offset
                && other.end <= ins[tail].offset;
            if !nested
                && other.handler != r.handler
                && (start..after).contains(&dest)
                && Some(dest) != normal
            {
                return None;
            }
            if !nested && other.start < ins.get(after)?.offset && other.end > ins[join].offset {
                escapes.insert(other.handler);
            }
        }
        if escapes.len() > 16 {
            return None;
        }
        for register in [pending, source, temp] {
            for &pc in &escapes {
                if !dead_before_read(ins, layout, pc, register, None, limit).ok()? {
                    return None;
                }
            }
        }
        // No side entry can bypass a store or jump into the middle of
        // the sentinel test. Throws from cleanup may propagate outward.
        for (pos, i) in ins.iter().enumerate() {
            let enters = |to| {
                if (join..tail).contains(&pos) {
                    return to < join || to > tail;
                }
                if (start..after).contains(&pos) {
                    return false;
                }
                (start..after).contains(&to) && normal != Some(to)
            };
            if is_jump(&i.name) && enters(target(pos)?) {
                return None;
            }
        }
        if handler == 0
            || !matches!(
                op(handler - 1)?,
                "throw" | "return" | "returnundefined" | "jmp"
            )
        {
            return None;
        }
        Some(Self {
            start,
            end: after,
            normal,
            comparison,
            sentinel,
        })
    }
}
