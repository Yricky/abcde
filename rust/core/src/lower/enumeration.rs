//! Verify the compiler's property enumeration protocol against the original
//! CFG. Native for-in preserves inherited keys, prototype changes and traps.
use super::{ACC, End, LoweredBlock, reg};
use crate::{
    abc::Code,
    cfg::{Graph, is_exit, is_jump, jump_target},
    exception::ExceptionLayout,
    flow::{dead_before_read, reads_register, writes_register},
    ir::{Expr, Statement, Stmt},
    isa::Instruction,
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

pub(super) struct Enumeration {
    head: usize,
    test: usize,
    body: usize,
    exit: usize,
    offsets: Vec<u32>,
    keys: Vec<(u32, i64)>,
    comparison: u32,
    initializers: Vec<Statement>,
}

impl Enumeration {
    pub fn verify(
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
    ) -> Result<Option<Self>> {
        let Some(head) = ins.iter().position(|i| i.name == "getpropiterator") else {
            return Ok(None);
        };
        Self::parse(code, ins, layout, head)
            .map(Some)
            .with_context(|| {
                format!(
                    "unsupported_instruction: getpropiterator at 0x{:x}",
                    ins[head].offset
                )
            })
    }

    fn parse(
        code: &Code,
        ins: &[Instruction],
        layout: &ExceptionLayout,
        head: usize,
    ) -> Result<Self> {
        let at = |pc| {
            ins.binary_search_by_key(&pc, |i| i.offset)
                .ok()
                .context("invalid enumeration boundary")
        };
        let op = |p: usize, name: &str| {
            ins.get(p)
                .filter(|i| i.name == name)
                .context("unverified enumeration header")
        };
        let local = |i: &Instruction| -> Result<i64> {
            let r = i.operand(0)?;
            ensure!(
                (0..i64::from(code.num_vregs)).contains(&r),
                "enumeration needs local registers"
            );
            Ok(r)
        };
        let [r] = layout.regions.as_slice() else {
            anyhow::bail!("unverified enumeration handlers")
        };
        ensure!(
            r.start <= ins[head].offset && at(r.end)? == head + 2,
            "invalid acquisition interval"
        );
        let iterator = local(op(head + 1, "sta")?)?;
        let mut skip = head + 2;
        // Some O2 loops initialize a private local between acquisition
        // and the skip. An unobservable literal assignment may move before
        // acquisition only because its sole handler immediately rethrows.
        let mut initializers = Vec::new();
        while ins.get(skip).is_some_and(|i| i.name == "ldai") {
            ensure!(initializers.len() < 32, "enumeration initializer budget");
            let value = ins[skip].operand(0)?;
            let store = op(skip + 1, "sta")?;
            let dest = local(store)?;
            ensure!(dest != iterator, "enumerator overwritten by initializer");
            let mut statement = Statement::at(
                ins[skip].offset,
                Stmt::Assign {
                    target: reg(code, dest)?,
                    value: Expr::Number(f64::from(i32::try_from(value)?)),
                },
            );
            statement.offsets.push(store.offset);
            skip += 2;
            initializers.push(statement);
        }
        let test = skip + 4;
        let handler = op(skip + 1, "sta")?;
        ensure!(
            r.handler == handler.offset
                && local(handler)? == local(op(skip + 2, "lda")?)?
                && op(skip + 3, "throw").is_ok()
                && at(jump_target(op(skip, "jmp")?)?)? == test,
            "invalid acquisition rethrow"
        );
        ensure!(
            local(op(test, "getnextpropname")?)? == iterator,
            "property step uses a different enumerator"
        );
        let mut keys = Vec::new();
        let mut pos = test + 1;
        for _ in 0..2 {
            if let Ok(i) = op(pos, "sta") {
                let r = local(i)?;
                ensure!(r != iterator, "key overwrites enumerator");
                keys.push((i.offset, r));
                pos += 1;
            }
        }
        op(pos, "ldundefined")?;
        let cmp = op(pos + 1, "eq")?;
        let comparison = cmp.offset;
        ensure!(
            keys.last()
                .is_some_and(|&(_, r)| cmp.operand(1).ok() == Some(r)),
            "invalid end-of-keys check"
        );
        let exit = at(jump_target(op(pos + 2, "jnez")?)?)?;
        let body = pos + 3;
        ensure!(
            body < exit && (is_exit(&ins[exit - 1].name) || ins[exit - 1].name == "jmp"),
            "invalid enumeration exit"
        );
        let limit = i64::from(code.num_vregs) + i64::from(code.num_args);
        let mut back = false;
        for (p, i) in ins.iter().enumerate() {
            ensure!(
                (i.name != "getpropiterator" || p == head)
                    && (i.name != "getnextpropname" || p == test)
                    && i.name != "getiterator",
                "overlapping enumeration protocols"
            );
            if (body..exit).contains(&p) {
                ensure!(
                    !writes_register(i, iterator) && !reads_register(i, iterator, limit)?,
                    "property enumerator is visible in the body"
                );
            }
            if is_jump(&i.name) && p != skip && p != pos + 2 {
                let to = at(jump_target(i)?)?;
                if (body..exit).contains(&p) {
                    if to == test {
                        back = true
                    } else {
                        ensure!((body..exit).contains(&to), "unverified enumeration branch");
                    }
                } else {
                    ensure!(to <= head || to >= exit, "jump enters property enumeration");
                }
            }
        }
        ensure!(
            back && dead_before_read(ins, layout, ins[exit].offset, iterator, None, limit)?,
            "missing backedge or observable enumerator on exit"
        );
        Ok(Self {
            head,
            test,
            body,
            exit,
            keys,
            comparison,
            initializers,
            offsets: ins[head..body].iter().map(|i| i.offset).collect(),
        })
    }

    pub fn contains(&self, pc: u32) -> bool {
        self.offsets.binary_search(&pc).is_ok()
    }

    pub fn contract(
        self,
        code: &Code,
        graph: &Graph,
        blocks: &mut Vec<LoweredBlock>,
    ) -> Result<Vec<u32>> {
        let find = |pos| graph.blocks.partition_point(|b| b.instructions.end <= pos);
        let start = find(self.head);
        let test = find(self.test);
        let first = find(self.body);
        let exit = find(self.exit);
        ensure!(
            start < test
                && test < first
                && first < exit
                && exit < blocks.len()
                && graph.blocks[first].instructions.start == self.body
                && graph.blocks[exit].instructions.start == self.exit,
            "invalid enumeration CFG"
        );
        let binding = format!("__abc_key_{}", self.offsets[0]);
        let mut body = Vec::new();
        let mut unique = BTreeSet::new();
        for &(pc, r) in &self.keys {
            if unique.insert(r) {
                body.push(Statement::at(
                    pc,
                    Stmt::Assign {
                        target: reg(code, r)?,
                        value: Expr::name(&binding),
                    },
                ));
            }
        }
        body.push(Statement::at(
            self.comparison,
            Stmt::Assign {
                target: Expr::name(ACC),
                value: Expr::Bool(false),
            },
        ));
        let compact = |id| -> Result<usize> {
            if id == test {
                return Ok(exit - first);
            }
            ensure!(
                (first..exit).contains(&id),
                "unverified property enumeration edge"
            );
            Ok(id - first)
        };
        for b in &mut blocks[first..exit] {
            match &mut b.end {
                End::Goto(to) if *to == test => b.end = End::Done,
                End::Goto(to) => *to = compact(*to)?,
                End::Branch(_, a, b) => {
                    *a = compact(*a)?;
                    *b = compact(*b)?;
                }
                _ => {}
            }
        }
        body.extend(
            super::region::structure(&blocks[first..exit])
                .context("unstructured enumeration body")?,
        );
        let block = &mut blocks[start];
        block.statements.extend(self.initializers);
        let mut statement = Statement::synthetic(Stmt::ForIn {
            binding,
            object: Expr::name(ACC),
            body,
        });
        statement.offsets = self.offsets;
        block.statements.push(statement);
        // Natural exhaustion stores undefined in all key aliases and
        // leaves the true result of the comparison in the accumulator.
        for (pc, r) in self.keys {
            block.statements.push(Statement::at(
                pc,
                Stmt::Assign {
                    target: reg(code, r)?,
                    value: Expr::Undefined,
                },
            ));
        }
        block.statements.push(Statement::at(
            self.comparison,
            Stmt::Assign {
                target: Expr::name(ACC),
                value: Expr::Bool(true),
            },
        ));
        block.end = End::Goto(exit);
        let mut removed = vec![false; blocks.len()];
        removed[start + 1..exit].fill(true);
        super::iteration::compact(graph, blocks, &removed)
    }
}
