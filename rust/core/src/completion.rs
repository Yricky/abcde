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
    /// Handler through the pending-exception test, in original PCs.
    pub cleanups: Vec<std::ops::Range<u32>>,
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
                if iterations.is_some_and(|verified| verified.overlaps(path.start, path.end)) {
                    continue;
                }
                // Each path's stores, test and private Hole rewrites form one
                // atomic unit. Skip only this conflicting path, before any
                // partial insertion, so previously accepted disjoint paths
                // keep all of their entries and `holes` stay consistent with
                // `stores` and `tests`.
                let touched = |pc: u32| {
                    result.stores.contains_key(&pc)
                        || result.tests.contains_key(&pc)
                        || result.holes.iter().any(|&pos| ins[pos].offset == pc)
                };
                if touched(r.handler)
                    || touched(ins[path.comparison].offset)
                    || touched(ins[path.sentinel].offset)
                    || path.normal.is_some_and(|pos| touched(ins[pos].offset))
                {
                    continue;
                }
                result.cleanups.push(r.handler..ins[path.comparison].offset);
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
        // O2 spills the enclosing handler's snapshots between the
        // operations of the sentinel test. Keep those moves in place
        // and check their operands against all private registers below.
        let is_copy = |pos| matches!(op(pos), Some("nop" | "mov"));
        let skip = |mut p: usize| {
            while is_copy(p) {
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
            let mut holds_marker = true;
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
                } else if dst == pending || src == pending || (holds_marker && src == temp) {
                    return None;
                } else if dst == temp {
                    // After the marker is copied, its temporary can
                    // receive a live result on the very same edge.
                    if !saved || !(0..limit).contains(&src) {
                        return None;
                    }
                    holds_marker = false;
                }
            }
            if !saved
                || (holds_marker
                    && temp != pending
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
            while before > join && is_copy(before - 1) {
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
        for i in ins.get(sentinel + 2..reload)? {
            if i.name == "mov" {
                let (dst, src) = (i.operand(0).ok()?, i.operand(1).ok()?);
                if [pending, source, temp]
                    .iter()
                    .any(|&v| v == dst || v == src)
                {
                    return None;
                }
            }
        }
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
        // A user break/continue in cleanup can replace the pending
        // completion. Its target must leave the entire test and cannot
        // observe any of the scratch values or bypass their next seed.
        for i in &ins[join..tail] {
            if is_jump(&i.name) {
                let to = jump_target(i).ok()?;
                if to >= ins.get(after)?.offset {
                    escapes.insert(to);
                }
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
                    return to < join || (to > tail && to < after);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        abc::Abc,
        isa::{Instruction, Isa},
    };

    /// Concatenate `copies` shifted copies of a real method body and its
    /// exception regions into one synthetic stream. Relative jump offsets are
    /// unchanged so every jump target and exception boundary shifts by the
    /// same delta; copies are separated by `0x100` extra bytes so no region
    /// from one copy overlaps another copy's PC range.
    fn spliced_method(
        fixture: &str,
        suffix: &str,
        copies: usize,
    ) -> (Code, Vec<Instruction>, ExceptionLayout, Vec<usize>) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(fixture);
        let abc = Abc::parse(std::fs::read(path).unwrap()).unwrap();
        let m = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(suffix))
            .expect("fixture method");
        let code = m.code.as_ref().unwrap();
        let isa = Isa::load().unwrap();
        let raw = code.decode(&isa).unwrap();
        let checked = ExceptionLayout::checked(code, &raw).unwrap();
        let src_ins: &[Instruction] = checked.instructions.as_ref();
        let max_pc = src_ins.iter().map(|i| i.offset + i.size).max().unwrap();
        let delta = max_pc + 0x100;
        let mut ins = Vec::new();
        let mut regions = Vec::new();
        for k in 0..copies {
            let shift = delta * k as u32;
            for i in src_ins {
                let mut copy = i.clone();
                copy.offset += shift;
                ins.push(copy);
            }
            for r in &checked.layout.regions {
                regions.push(Region {
                    start: r.start + shift,
                    end: r.end + shift,
                    handler: r.handler + shift,
                    handler_end: r.handler_end + shift,
                });
            }
        }
        ins.sort_by_key(|i| i.offset);
        let layout = ExceptionLayout { regions };
        let ok_indices: Vec<usize> = layout
            .regions
            .iter()
            .enumerate()
            .filter_map(|(ri, r)| Path::verify(code, &ins, &layout, r).map(|_| ri))
            .collect();
        assert_eq!(ok_indices.len(), copies, "{fixture} {suffix}");
        (clone_code_header(code), ins, layout, ok_indices)
    }

    fn clone_code_header(code: &Code) -> Code {
        Code {
            num_vregs: code.num_vregs,
            num_args: code.num_args,
            bytes: code.bytes.clone(),
            tries: vec![],
        }
    }

    #[test]
    fn conflicting_paths_skip_only_themselves_and_preserve_disjoint_paths() {
        for (fixture, suffix) in [
            ("finally/o0.abc", "#cleanup"),
            ("finally/o0.abc", "#handled"),
            ("finally/o2.abc", "#cleanup"),
            ("finally/o2.abc", "#handled"),
        ] {
            let (code, ins, layout, ok) = spliced_method(fixture, suffix, 2);
            assert_eq!(ok.len(), 2);
            // Both verified paths have distinct handlers and are non-adjacent.
            assert_ne!(layout.regions[ok[0]].handler, layout.regions[ok[1]].handler);
            let base = Completions::verify(&code, &ins, &layout, None);
            assert!(!base.is_empty());
            assert_eq!(base.tests.len(), 2, "{fixture} {suffix}");
            let mut baseline_norm = ins.clone();
            base.normalize(&mut baseline_norm);

            // Duplicate a verified region under a distinct Region value: it
            // still passes Path::verify on its own, so Completions::verify's
            // cross-path conflict check is what must reject only the copy.
            let dup_a = layout.regions[ok[0]].clone();
            let dup_b = layout.regions[ok[1]].clone();

            // 1. Conflict at the very end (after BOTH valid paths accepted):
            // previously `return Self::default()` wiped everything.
            let mut end_regions = layout.regions.clone();
            end_regions.push(dup_a.clone());
            let end_layout = ExceptionLayout {
                regions: end_regions,
            };
            assert!(Path::verify(&code, &ins, &end_layout, &dup_a).is_some());
            let got = Completions::verify(&code, &ins, &end_layout, None);
            assert_eq!(got.stores, base.stores, "{fixture} {suffix} end");
            assert_eq!(got.tests, base.tests, "{fixture} {suffix} end");
            assert_eq!(got.holes, base.holes, "{fixture} {suffix} end");
            assert!(!got.is_empty());

            // 2. Conflict inserted between the two accepted paths: the first
            // path and the later non-conflicting second path must survive.
            let mut mid_regions = layout.regions.clone();
            mid_regions.insert(ok[0] + 1, dup_a.clone());
            let mid_layout = ExceptionLayout {
                regions: mid_regions,
            };
            assert!(Path::verify(&code, &ins, &mid_layout, &dup_a).is_some());
            let got_mid = Completions::verify(&code, &ins, &mid_layout, None);
            assert_eq!(got_mid.stores, base.stores, "{fixture} {suffix} mid");
            assert_eq!(got_mid.tests, base.tests, "{fixture} {suffix} mid");
            assert_eq!(got_mid.holes, base.holes, "{fixture} {suffix} mid");

            // 3. Conflicting second copy of B after both A and B: A and B kept.
            let mut b_regions = layout.regions.clone();
            b_regions.push(dup_b.clone());
            let b_layout = ExceptionLayout { regions: b_regions };
            let got_b = Completions::verify(&code, &ins, &b_layout, None);
            assert_eq!(got_b.stores, base.stores);
            assert_eq!(got_b.tests, base.tests);
            assert_eq!(got_b.holes, base.holes);

            // 4. Repeated duplicates of the same path still commit its stores,
            // tests and Hole rewrites exactly once, keeping all three in sync.
            let mut triple = layout.regions.clone();
            triple.insert(ok[0] + 1, dup_a.clone());
            triple.insert(ok[0] + 2, dup_a.clone());
            let got_triple =
                Completions::verify(&code, &ins, &ExceptionLayout { regions: triple }, None);
            assert_eq!(got_triple.stores, base.stores);
            assert_eq!(got_triple.tests, base.tests);
            assert_eq!(got_triple.holes, base.holes);
            let mut triple_norm = ins.clone();
            got_triple.normalize(&mut triple_norm);
            assert_eq!(
                triple_norm.iter().map(|i| &i.name).collect::<Vec<_>>(),
                baseline_norm.iter().map(|i| &i.name).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn normal_none_completion_conflict_does_not_corrupt_holes() {
        let (code, ins, layout, ok) = spliced_method("finally/o2.abc", "#returned", 2);
        // `finally/o2.abc #returned` has normal: None paths (no normal Hole store).
        let base = Completions::verify(&code, &ins, &layout, None);
        assert_eq!(ok.len(), 2);
        assert_eq!(base.tests.len(), 2);
        let mut regions = layout.regions.clone();
        regions.push(layout.regions[ok[0]].clone());
        let got = Completions::verify(&code, &ins, &ExceptionLayout { regions }, None);
        assert_eq!(got.stores, base.stores);
        assert_eq!(got.tests, base.tests);
        assert_eq!(got.holes, base.holes);
    }
}
