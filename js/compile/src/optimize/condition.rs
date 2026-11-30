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

    fn branch_when(&mut self, x: &'a Expr, truth: bool, exits: &mut Vec<Patch>) -> Result<()> {
        match &x.kind {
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
