//! Counted loops allocate the first environment before testing the condition.
//! Each backedge saves every slot, pops that environment and restores the
//! values into a new one *before* evaluating the increment.
use crate::{
    abc::Code,
    cfg::{is_exit, is_jump, jump_target},
    exception::{ExceptionLayout, Region},
    isa::Instruction,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Renewals {
    frames: BTreeMap<u32, Renewal>,
    sites: BTreeMap<u32, u32>,
}

pub(crate) struct Renewal {
    pub first: u32,
    pub head: u32,
    pub next: u32,
    pub end: u32,
    saves: std::ops::Range<u32>,
    restores: std::ops::Range<u32>,
}

impl Renewals {
    pub fn verify(
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
        object_sites: &BTreeSet<u32>,
    ) -> Self {
        let mut result = Self::default();
        if ins.len().saturating_mul(layout.regions.len()) > 1_000_000
            || !ins.iter().any(|i| i.name == "poplexenv")
        {
            return result;
        }
        for r in &layout.regions {
            if let Some(frame) = Renewal::verify(code, ins, layout, r, object_sites) {
                result.record(frame);
            }
        }
        result
    }
    /// Commit a verified frame only when its interval does not overlap an
    /// already accepted frame. A rejected frame touches neither `frames` nor
    /// `sites`, so every remaining frame keeps its paired site mapping.
    fn record(&mut self, frame: Renewal) -> bool {
        if self
            .frames
            .values()
            .any(|f| f.first < frame.end && frame.first < f.end)
        {
            return false;
        }
        self.sites.insert(frame.next, frame.first);
        self.frames.insert(frame.first, frame);
        true
    }
    pub fn canonical(&self, site: u32) -> u32 {
        self.sites.get(&site).copied().unwrap_or(site)
    }
    pub fn get(&self, first: u32) -> Option<&Renewal> {
        self.frames.get(&first)
    }
    /// The compiler may copy an untouched slot on a continue edge.
    /// No user read or closure may consume that slot before a real write.
    pub fn private_restore(&self, site: u32, pc: u32) -> bool {
        self.get(site).is_some_and(|r| r.restores.contains(&pc))
    }
    pub fn reads_in_body(&self, site: u32, pc: u32) -> bool {
        self.get(site).is_some_and(|r| !r.saves.contains(&pc))
    }
    pub fn iter(&self) -> impl Iterator<Item = &Renewal> {
        self.frames.values()
    }
}

impl Renewal {
    fn verify(
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
        r: &Region,
        object_sites: &BTreeSet<u32>,
    ) -> Option<Self> {
        let at = |pc| ins.binary_search_by_key(&pc, |i| i.offset).ok();
        let op = |p| ins.get(p).map(|i: &Instruction| i.name.as_str());
        let begin = at(r.start)?;
        let initial = begin.checked_sub(1)?;
        if op(initial)? != "newlexenv" {
            return None;
        }
        let count = usize::try_from(ins[initial].operand(0).ok()?).ok()?;
        if !(1..=32).contains(&count) {
            return None;
        }
        let handler = at(r.handler)?;
        let end = at(r.end)?;
        // O2 excludes the backedge. O0 protects it and uses a final
        // forward skip before the compiler's scope-cleanup handler.
        if handler != end + 1 || op(end)? != "jmp" {
            return None;
        }
        let skip = jump_target(&ins[end]).ok()?;
        let back = if skip < r.end {
            end
        } else {
            end.checked_sub(1)?
        };
        if op(back)? != "jmp" {
            return None;
        }
        let head = at(jump_target(&ins[back]).ok()?)?;
        if head < begin || head >= back {
            return None;
        }
        let mut p = handler;
        let saved = if op(p)? == "sta" {
            let reg = ins[p].operand(0).ok()?;
            if !(0..i64::from(code.num_vregs)).contains(&reg) {
                return None;
            }
            p += 1;
            Some(reg)
        } else {
            None
        };
        while matches!(op(p)?, "nop" | "mov") {
            if op(p)? == "mov" && Some(ins[p].operand(0).ok()?) == saved {
                return None;
            }
            p += 1;
        }
        if op(p)? != "poplexenv" {
            return None;
        }
        p += 1;
        if let Some(reg) = saved {
            if op(p)? != "lda" || ins[p].operand(0).ok()? != reg {
                return None;
            }
            p += 1;
        }
        let done = p + 1;
        if op(p)? != "throw" || op(done)? != "poplexenv" || (back != end && at(skip)? != done) {
            return None;
        }
        let next = head + ins[head..back].iter().position(|i| i.name == "newlexenv")?;
        let pop = next.checked_sub(1)?;
        let save = pop.checked_sub(2 * count)?;
        let update = next + 1 + 2 * count;
        if save <= head
            || update >= back
            || op(pop)? != "poplexenv"
            || ins[next].operand(0).ok()? != count as i64
        {
            return None;
        }
        let mut registers = BTreeSet::new();
        for i in 0..count {
            let read = &ins[save + 2 * i];
            let store = &ins[save + 2 * i + 1];
            let load = &ins[next + 1 + 2 * i];
            let write = &ins[next + 2 + 2 * i];
            let slot = |op: &Instruction| {
                op.operand(0).ok() == Some(0) && op.operand(1).ok() == Some(i as i64)
            };
            let reg = store.operand(0).ok()?;
            if read.name != "ldlexvar"
                || !slot(read)
                || store.name != "sta"
                || load.name != "lda"
                || load.operand(0).ok()? != reg
                || write.name != "stlexvar"
                || !slot(write)
                || !(0..i64::from(code.num_vregs)).contains(&reg)
                || !registers.insert(reg)
            {
                return None;
            }
        }
        // No second entry or alternate latch. No user closures can
        // observe the carrier between allocation and the next test.
        let mut exit = false;
        let mut capture = false;
        for (pos, i) in ins.iter().enumerate() {
            if is_jump(&i.name) {
                let to = at(jump_target(i).ok()?)?;
                if (head..save).contains(&pos) {
                    if (back == end && to == done) || (back != end && to == end) {
                        exit = true;
                    } else if to <= head || to > save {
                        return None;
                    }
                } else if pos != back && pos != end && (begin..=done).contains(&to) {
                    return None;
                }
            }
            if !(begin..back).contains(&pos) || (save..update).contains(&pos) {
                continue;
            }
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            if matches!(name, "newlexenv" | "newlexenvwithname") {
                return None;
            }
            if name == "poplexenv" || is_exit(name) {
                // O0/O2 may pop the current frame before an early return.
                // Validate the straight-line return, never skip a user op.
                let terminal = match name {
                    "poplexenv" => {
                        matches!(op(pos + 1)?, "return" | "returnundefined")
                            || (op(pos + 1)? == "lda" && op(pos + 2)? == "return")
                    }
                    "return" => {
                        op(pos - 1)? == "poplexenv"
                            || (op(pos - 1)? == "lda" && pos > 1 && op(pos - 2)? == "poplexenv")
                    }
                    "returnundefined" => op(pos - 1)? == "poplexenv",
                    "throw" => true,
                    _ => false,
                };
                if !(head..save).contains(&pos) || !terminal {
                    return None;
                }
            }
            if matches!(
                name,
                "definefunc" | "definemethod" | "defineclasswithbuffer" | crate::sendable::DEFINE
            ) || object_sites.contains(&i.offset)
            {
                if !(head..save).contains(&pos) {
                    return None;
                }
                capture = true;
            }
            if !(head..save).contains(&pos) && is_jump(name) {
                return None;
            }
        }
        if !exit
            || !capture
            || layout.regions.iter().any(|other| {
                !std::ptr::eq(r, other)
                    && ((ins[initial].offset..=ins[done].offset).contains(&other.handler)
                        || (other.start < ins[done].offset
                            && other.end > ins[initial].offset
                            && !(other.start <= ins[initial].offset
                                && other.end >= ins[done].offset)))
            })
        {
            return None;
        }
        Some(Self {
            first: ins[initial].offset,
            head: ins[head].offset,
            next: ins[next].offset,
            end: ins[done].offset,
            saves: ins[save].offset..ins[pop].offset,
            restores: ins[next].offset..ins[update].offset,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isa::{Instruction, Isa};

    fn spliced_counted_loop(
        fixture: &str,
        suffix: &str,
        copies: usize,
    ) -> (Code, Vec<Instruction>, ExceptionLayout) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(fixture);
        let abc = crate::abc::Abc::parse(std::fs::read(path).unwrap()).unwrap();
        let m = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(suffix))
            .unwrap();
        let code = m.code.as_ref().unwrap();
        let isa = Isa::load().unwrap();
        let raw = code.decode(&isa).unwrap();
        let base_layout = ExceptionLayout::new(code, &raw).unwrap();
        let max_pc = raw.iter().map(|i| i.offset + i.size).max().unwrap();
        let delta = max_pc + 0x100;
        let mut ins = Vec::new();
        let mut regions = Vec::new();
        for k in 0..copies {
            let shift = delta * k as u32;
            for i in &raw {
                let mut copy = i.clone();
                copy.offset += shift;
                ins.push(copy);
            }
            for r in &base_layout.regions {
                regions.push(Region {
                    start: r.start + shift,
                    end: r.end + shift,
                    handler: r.handler + shift,
                    handler_end: r.handler_end + shift,
                });
            }
        }
        ins.sort_by_key(|i| i.offset);
        let header_code = Code {
            num_vregs: code.num_vregs,
            num_args: code.num_args,
            bytes: code.bytes.clone(),
            tries: vec![],
        };
        (header_code, ins, ExceptionLayout { regions })
    }

    fn clone_frame(f: &Renewal) -> Renewal {
        Renewal {
            first: f.first,
            head: f.head,
            next: f.next,
            end: f.end,
            saves: f.saves.clone(),
            restores: f.restores.clone(),
        }
    }

    #[test]
    fn renewals_verify_retains_all_disjoint_verified_renewals() {
        for (fixture, suffix) in [
            ("counted-capture/o0.abc", "#both"),
            ("counted-capture/o2.abc", "#indices"),
        ] {
            let (code, ins, layout) = spliced_counted_loop(fixture, suffix, 3);
            let r = Renewals::verify(&code, &ins, &layout, &Default::default());
            assert_eq!(r.iter().count(), 3, "{fixture} {suffix}");
            assert_eq!(r.frames.len(), 3);
            assert_eq!(r.sites.len(), 3);
            for f in r.iter() {
                assert_eq!(r.canonical(f.next), f.first);
                assert!(r.get(f.first).is_some());
            }
        }
    }

    #[test]
    fn overlapping_candidate_is_excluded_without_touching_maps_or_siblings() {
        let (code, ins, layout) = spliced_counted_loop("counted-capture/o2.abc", "#both", 3);
        let verified: Vec<Renewal> = layout
            .regions
            .iter()
            .filter_map(|r| Renewal::verify(&code, &ins, &layout, r, &Default::default()))
            .collect();
        assert_eq!(verified.len(), 3);
        let fa = &verified[0];
        let fb = &verified[1];
        let fc = &verified[2];

        // Overlapping conflicting candidates with distinct `next` and `first`
        // markers so any partial insertion into either map is observable.
        let overlap_a = Renewal {
            first: fa.first + 1, // nested inside fa's [first, end) interval
            head: fa.head,
            next: 0xdead_0001,
            end: fa.end - 1,
            saves: fa.saves.clone(),
            restores: fa.restores.clone(),
        };
        let overlap_b = Renewal {
            first: fb.first, // same frames key as fb: must not overwrite fb
            head: fb.head,
            next: 0xdead_0002,
            end: fb.end - 1,
            saves: fb.saves.clone(),
            restores: fb.restores.clone(),
        };

        let mut r = Renewals::default();
        assert!(r.record(clone_frame(fa)));
        assert!(!r.record(overlap_a));
        assert!(r.record(clone_frame(fb)));
        assert!(!r.record(overlap_b));
        assert!(r.record(clone_frame(fc)));

        assert_eq!(r.iter().count(), 3);
        assert_eq!(
            r.frames.keys().copied().collect::<Vec<_>>(),
            vec![fa.first, fb.first, fc.first]
        );
        assert_eq!(
            r.sites.keys().copied().collect::<Vec<_>>(),
            vec![fa.next, fb.next, fc.next]
        );
        for valid in [fa, fb, fc] {
            let kept = r.get(valid.first).unwrap();
            assert_eq!(
                (kept.first, kept.head, kept.next, kept.end),
                (valid.first, valid.head, valid.next, valid.end)
            );
            assert_eq!(kept.saves, valid.saves);
            assert_eq!(kept.restores, valid.restores);
            assert_eq!(r.canonical(valid.next), valid.first);
            assert!(r.private_restore(valid.first, valid.restores.start));
            assert!(!r.reads_in_body(valid.first, valid.saves.start));
        }
        assert!(!r.sites.contains_key(&0xdead_0001));
        assert!(!r.sites.contains_key(&0xdead_0002));
        assert_eq!(r.canonical(0xdead_0001), 0xdead_0001);
        assert!(r.get(fa.first + 1).is_none());
    }
}
