//! Structure closed regions with forward branches and single-entry loops.
//! The normal postdominator walk produces the most compact output. In graphs
//! with crossing joins, split at multi-entry tails. A local boolean records
//! traversal of exactly one incoming edge. Forward order guarantees the tail
//! runs at most once and that all predecessors have executed before its test.
use super::{End, Expr, LoweredBlock, Statement, Stmt};

pub(super) fn structure(blocks: &[LoweredBlock]) -> Option<Vec<Statement>> {
    forward(blocks)
        .or_else(|| loops(blocks, false))
        .or_else(|| loops(blocks, true))
}

fn forward(blocks: &[LoweredBlock]) -> Option<Vec<Statement>> {
    super::structure(blocks).or_else(|| shared_tails(blocks))
}

fn shared_tails(blocks: &[LoweredBlock]) -> Option<Vec<Statement>> {
    let n = blocks.len();
    if n == 0 || n > 512 {
        return None;
    }
    // A virtual exit at n also models the end of a for-of body. Ignore dead
    // predecessors when deciding which tails need a marker.
    let mut incoming = vec![0usize; n + 1];
    let mut mandatory = vec![false; n + 1];
    incoming[0] = 1;
    let mut furthest = 0;
    for (i, b) in blocks.iter().enumerate() {
        if incoming[i] == 0 {
            continue;
        }
        // No earlier edge can jump across a mandatory tail. Every live
        // execution must pass it, so it can simply follow the previous tree.
        mandatory[i] = furthest <= i;
        let mut edge = |target| {
            if target <= i || target > n {
                return None;
            }
            incoming[target] += 1;
            furthest = furthest.max(target);
            Some(())
        };
        match b.end {
            End::Goto(next) => edge(next)?,
            End::Branch(_, a, b) => {
                edge(a)?;
                edge(b)?;
            }
            End::Done | End::Return(_) | End::Throw(_) => edge(n)?,
        }
    }
    let mut markers = vec![None; n + 1];
    let mut body = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        if incoming[i] > 1 && !mandatory[i] {
            let name = format!("__abc_join_{:x}", b.offset);
            markers[i] = Some(name.clone());
            body.push(Statement::synthetic(Stmt::Let {
                name,
                value: Some(Expr::Bool(false)),
            }));
        }
    }
    struct Trees<'a> {
        blocks: &'a [LoweredBlock],
        incoming: &'a [usize],
        markers: &'a [Option<String>],
        emitted: Vec<bool>,
    }
    impl Trees<'_> {
        fn path(&mut self, mut at: usize, entry: bool, depth: usize) -> Option<Vec<Statement>> {
            if depth > 100 {
                return None;
            }
            let mut root = entry;
            let mut out = Vec::new();
            while at < self.blocks.len() {
                if !root && self.incoming[at] > 1 {
                    if let Some(name) = &self.markers[at] {
                        out.push(Statement::synthetic(Stmt::Assign {
                            target: Expr::name(name),
                            value: Expr::Bool(true),
                        }));
                    }
                    break;
                }
                root = false;
                if std::mem::replace(&mut self.emitted[at], true) {
                    return None;
                }
                let b = &self.blocks[at];
                out.extend(b.statements.iter().cloned());
                let end = match &b.end {
                    End::Done => break,
                    End::Return(value) => Stmt::Return(value.clone()),
                    End::Throw(value) => Stmt::Throw(value.clone()),
                    End::Goto(next) => {
                        at = *next;
                        continue;
                    }
                    End::Branch(condition, a, b) => Stmt::If {
                        condition: condition.clone(),
                        then_body: self.path(*a, false, depth + 1)?,
                        else_body: self.path(*b, false, depth + 1)?,
                    },
                };
                out.push(Statement::at(b.offset, end));
                break;
            }
            Some(out)
        }
    }
    let mut trees = Trees {
        blocks,
        incoming: &incoming,
        markers: &markers,
        emitted: vec![false; n],
    };
    for i in 0..n {
        if i != 0 && incoming[i] < 2 {
            continue;
        }
        let tail = trees.path(i, true, 0)?;
        if let Some(name) = &markers[i] {
            body.push(Statement::synthetic(Stmt::If {
                condition: Expr::name(name),
                then_body: tail,
                else_body: vec![],
            }));
        } else {
            body.extend(tail);
        }
    }
    Some(body)
}

/// Contract innermost single-entry loops with at most one normal exit. Within
/// each iteration a backedge is the virtual end of the body, and an exit is
/// a native break. A return or throw already has the correct completion.
/// This runs after region ownership and throw dispatch have been checked.
fn loops(blocks: &[LoweredBlock], nested: bool) -> Option<Vec<Statement>> {
    fn targets(end: &End) -> impl Iterator<Item = usize> {
        let edges = match *end {
            End::Branch(_, a, b) => [Some(a), Some(b)],
            End::Goto(a) => [Some(a), None],
            _ => [None, None],
        };
        edges.into_iter().flatten()
    }
    if blocks.len() > 512 {
        return None;
    }
    let mut blocks = blocks.to_vec();
    for _ in 0..32 {
        let n = blocks.len();
        if nested {
            // O2 may place the update of one continue edge ahead of
            // the main body. Fold only a private, single-predecessor
            // latch into the unconditional jump that reaches it.
            let mut incoming = vec![0usize; n + 1];
            for b in &blocks {
                for to in targets(&b.end) {
                    *incoming.get_mut(to)? += 1;
                }
            }
            for from in 0..n {
                if let End::Goto(to) = blocks[from].end
                    && to < from
                    && incoming[to] == 1
                    && let End::Goto(head) = blocks[to].end
                    && head < to
                {
                    let moves = std::mem::take(&mut blocks[to].statements);
                    blocks[from].statements.extend(moves);
                    blocks[from].end = End::Goto(head);
                }
            }
        }
        // An early continue of the outer loop may appear before the
        // first backedge of a nested loop. Contract the inner header
        // first on retry, retaining the same single-entry proof.
        let candidate = {
            let mut headers = blocks
                .iter()
                .enumerate()
                .flat_map(|(i, b)| targets(&b.end).filter(move |&to| to <= i));
            if nested {
                headers.max()
            } else {
                headers.next()
            }
        };
        let Some(head) = candidate else {
            return forward(&blocks);
        };
        let mut last = blocks
            .iter()
            .rposition(|b| targets(&b.end).any(|to| to == head))?;
        let mut exit = None;
        for _ in 0..=n - head {
            let mut exits = std::collections::BTreeSet::new();
            for (i, b) in blocks.iter().enumerate() {
                let inside = (head..=last).contains(&i);
                if inside && matches!(b.end, End::Done) {
                    exits.insert(n);
                }
                for to in targets(&b.end) {
                    if !inside {
                        if head < to && to <= last {
                            return None;
                        }
                    } else if to < head || to > n {
                        return None;
                    } else if to > last {
                        exits.insert(to);
                    } else if to != head && to <= i {
                        return None;
                    }
                }
            }
            match exits.len() {
                // A loop with no normal successor may still leave via a
                // handler. Require a multi-block body. A throwing opcode
                // splitting its empty jump into a separate block does not
                // establish a second executable block.
                0 if last + 1 == n
                    && blocks[head..=last]
                        .iter()
                        .filter(|b| !b.statements.is_empty() || matches!(b.end, End::Branch(..)))
                        .nth(1)
                        .is_some() =>
                {
                    exit = Some(n);
                    break;
                }
                1 => {
                    exit = exits.first().copied();
                    break;
                }
                _ => {
                    // O2 places the result moves of individual exit arms
                    // immediately after the last backedge. Grow the loop
                    // through those blocks, then repeat all entry and edge
                    // checks. Never absorb an unrelated following arm.
                    let next = &blocks.get(last + 1)?.end;
                    // An early return on a failed latch test is a
                    // terminal path, not a second normal continuation.
                    let terminal = nested
                        && matches!(next, End::Return(_) | End::Throw(_))
                        && matches!(blocks[last].end, End::Branch(_, x, y)
                            if (x, y) == (head, last+1) || (y,x) == (head,last+1));
                    if exits.first().copied() != Some(last + 1)
                        || !(terminal || matches!(next, End::Goto(to) if *to > last + 1))
                    {
                        return None;
                    }
                    last += 1;
                }
            }
        }
        let exit = exit?;
        if exit <= last {
            return None;
        }
        let size = last + 1 - head;
        let local = |to| {
            if to == head {
                size + 1
            } else if to == exit {
                size
            } else {
                to - head
            }
        };
        let mut inner: Vec<_> = blocks.drain(head..=last).collect();
        let offset = inner[0].offset;
        for b in &mut inner {
            b.end = match std::mem::replace(&mut b.end, End::Done) {
                End::Goto(to) if to == head => End::Done,
                End::Goto(to) => End::Goto(local(to)),
                End::Branch(c, a, d) => End::Branch(c, local(a), local(d)),
                End::Done => End::Goto(size),
                other => other,
            };
        }
        inner.push(LoweredBlock {
            offset,
            statements: vec![Statement::synthetic(Stmt::Break)],
            end: End::Done,
        });
        let body = forward(&inner)?;
        let adjust = |to: usize| if to > last { to - (size - 1) } else { to };
        for b in &mut blocks {
            match &mut b.end {
                End::Goto(to) => *to = adjust(*to),
                End::Branch(_, a, d) => {
                    *a = adjust(*a);
                    *d = adjust(*d);
                }
                _ => {}
            }
        }
        blocks.insert(
            head,
            LoweredBlock {
                offset,
                statements: vec![Statement::at(
                    offset,
                    Stmt::While {
                        condition: Expr::Bool(true),
                        body,
                    },
                )],
                end: if exit == n {
                    End::Done
                } else {
                    End::Goto(adjust(exit))
                },
            },
        );
    }
    forward(&blocks)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn check(ends: Vec<End>) -> Option<Vec<Statement>> {
        let blocks = ends
            .into_iter()
            .enumerate()
            .map(|(i, end)| LoweredBlock {
                offset: i as u32,
                statements: vec![],
                end,
            })
            .collect::<Vec<_>>();
        structure(&blocks)
    }

    #[test]
    fn loops_require_one_entry_and_a_unique_normal_continuation() {
        let branch = |a, b| End::Branch(Expr::name("flag"), a, b);
        assert!(check(vec![End::Goto(0)]).is_none());
        assert!(check(vec![End::Goto(1), End::Goto(0)]).is_none());
        // A continue in the outer loop precedes the inner backedge.
        assert!(
            check(vec![
                branch(1, 5),
                branch(0, 2),
                branch(3, 4),
                End::Goto(2),
                End::Goto(0),
                End::Return(None)
            ])
            .is_some()
        );
        // The same shape with a second entry into the inner body.
        assert!(
            check(vec![
                branch(1, 5),
                branch(3, 2),
                branch(3, 4),
                End::Goto(2),
                End::Goto(0),
                End::Return(None)
            ])
            .is_none()
        );
        // A result move cannot be pulled into a loop when another arm
        // reaches that same move from outside.
        assert!(
            check(vec![
                branch(1, 3),
                branch(2, 3),
                branch(1, 4),
                End::Goto(4),
                End::Return(None)
            ])
            .is_none()
        );
        assert!(
            check(vec![
                branch(1, 2),
                branch(2, 3),
                End::Goto(1),
                End::Return(None)
            ])
            .is_none()
        );
        assert!(
            check(vec![
                branch(1, 3),
                branch(2, 4),
                End::Goto(0),
                End::Return(None),
                End::Return(None)
            ])
            .is_none()
        );
        assert!(
            check(vec![
                branch(1, 3),
                branch(2, 0),
                End::Goto(0),
                End::Return(None)
            ])
            .is_some()
        );
    }
}
