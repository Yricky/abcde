//! Structure a closed acyclic region without copying shared branch bodies.
//! The normal postdominator walk produces the most compact output. In graphs
//! with crossing joins, split at multi-entry tails. A local boolean records
//! traversal of exactly one incoming edge. Forward order guarantees the tail
//! runs at most once and that all predecessors have executed before its test.
use super::{End, Expr, LoweredBlock, Statement, Stmt};

pub(super) fn structure(blocks: &[LoweredBlock]) -> Option<Vec<Statement>> {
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
