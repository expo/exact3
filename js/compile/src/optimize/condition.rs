//! Compile a short-circuit expression consumed only as a condition. Each
//! leaf branches at the point where the source would convert it to boolean.
use crate::{Compiler, Expr, ExprKind, Op, Patch, Result};

impl<'a> Compiler<'a> {
    pub(crate) fn false_exits(&mut self, x: &'a Expr) -> Result<Vec<Patch>> {
        let mut exits = Vec::new();
        if self.optimize && !self.helpers {
            self.branch_when(x, false, &mut exits)?;
        } else {
            let value = self.operand(x)?;
            exits.push(self.jump(Op::JumpIfFalse, &[value]));
        }
        Ok(exits)
    }

    /// Keep a scalar indexed sum in the forward-test form matched by the
    /// verified byte-view reduction. Both the view and ordinary array use it.
    pub(crate) fn indexed_sum(test: &Expr, stmt: &crate::Stmt) -> bool {
        use crate::{Key, StmtKind};
        let ExprKind::Binary(op, index, end) = &test.kind else {
            return false;
        };
        if op != "<" || !matches!(end.kind, ExprKind::Local(_)) {
            return false;
        }
        let ExprKind::Local(index) = index.kind else {
            return false;
        };
        let mut stmt = stmt;
        while let StmtKind::Block(ss) = &stmt.kind {
            let [only] = ss.as_slice() else { return false };
            stmt = only;
        }
        let StmtKind::Expr(e) = &stmt.kind else {
            return false;
        };
        let ExprKind::Assign(op, _, rhs) = &e.kind else {
            return false;
        };
        let value = match (op.as_str(), &rhs.kind) {
            ("+=", _) => rhs,
            ("=", ExprKind::Binary(plus, _, right)) if plus == "+" => right,
            _ => return false,
        };
        matches!(&value.kind, ExprKind::Member(_, Key::Computed(key)) if matches!(key.kind, ExprKind::Local(id) if id == index))
    }

    pub(crate) fn back_when_true(&mut self, x: &'a Expr, target: u32) -> Result<()> {
        let mut back = Vec::new();
        self.branch_when(x, true, &mut back)?;
        for patch in back {
            self.patch(patch, target);
        }
        Ok(())
    }

    fn branch_when(&mut self, x: &'a Expr, truth: bool, exits: &mut Vec<Patch>) -> Result<()> {
        match &x.kind {
            ExprKind::Bool(value) if self.p.fuel_schedule() >= 12 => {
                if *value == truth {
                    let before = self.position.replace(x.span);
                    exits.push(self.jump(Op::Jump, &[]));
                    self.position = before;
                }
                return Ok(());
            }
            ExprKind::Unary(op, inner) if op == "!" => {
                return self.branch_when(inner, !truth, exits);
            }
            ExprKind::Binary(op, left, right) if op == "&&" || op == "||" => {
                let short = op == "||";
                if short == truth {
                    self.branch_when(left, truth, exits)?;
                    return self.branch_when(right, truth, exits);
                }
                let mut skip = Vec::new();
                self.branch_when(left, short, &mut skip)?;
                self.branch_when(right, truth, exits)?;
                self.resolve_exits(skip);
                return Ok(());
            }
            _ => {}
        }
        let before = self.position.replace(x.span);
        let value = self.operand(x)?;
        exits.push(self.jump(
            if truth {
                Op::JumpIfTrue
            } else {
                Op::JumpIfFalse
            },
            &[value],
        ));
        self.position = before;
        Ok(())
    }

    pub(crate) fn resolve_exits(&mut self, exits: Vec<Patch>) {
        for patch in exits {
            self.here(patch);
        }
    }
}
