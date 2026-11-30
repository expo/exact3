//! Numeric literals do not allocate, throw or call user code. Keep a bounded
//! set in registers outside a loop. A nested function gets its own frame.
use super::*;

impl Compiler<'_> {
    pub(super) fn loop_literals(
        &mut self,
        test: Option<&Expr>,
        update: Option<&Expr>,
        body: &Stmt,
    ) -> usize {
        let start = self.frame().loop_numbers.len();
        let mut numbers = Vec::new();
        let mut budget = 64;
        for expr in test.into_iter().chain(update) {
            expression(expr, &mut numbers, &mut budget);
        }
        statement(body, &mut numbers, &mut budget);
        for bits in numbers {
            if self.cached_number(bits).is_none() {
                let r = self.number(f64::from_bits(bits));
                self.frame().loop_numbers.push((bits, r));
            }
        }
        self.frame().last = None;
        start
    }

    pub(crate) fn cached_number(&mut self, bits: u64) -> Option<Reg> {
        self.frame()
            .loop_numbers
            .iter()
            .rev()
            .find(|(k, _)| *k == bits)
            .map(|p| p.1)
    }

    pub(crate) fn number_operand(&mut self, n: f64) -> Reg {
        self.cached_number(n.to_bits())
            .unwrap_or_else(|| self.number(n))
    }
}

fn expression(x: &Expr, out: &mut Vec<u64>, budget: &mut usize) {
    if *budget == 0 || out.len() == 8 {
        return;
    }
    *budget -= 1;
    match &x.kind {
        ExprKind::Number(n) => {
            if !out.contains(&n.to_bits()) {
                out.push(n.to_bits());
            }
        }
        ExprKind::Update(_, _, _) => {
            if !out.contains(&1f64.to_bits()) {
                out.push(1f64.to_bits());
            }
        }
        ExprKind::Binary(op, a, b) | ExprKind::Assign(op, a, b) => {
            expression(a, out, budget);
            if !matches!(op.as_str(), "&&" | "||" | "??" | "&&=" | "||=" | "??=") {
                expression(b, out, budget);
            }
        }
        ExprKind::Member(a, Key::Computed(b)) => {
            expression(a, out, budget);
            expression(b, out, budget);
        }
        ExprKind::Unary(_, a) => expression(a, out, budget),
        _ => {}
    }
}

fn statement(stmt: &Stmt, out: &mut Vec<u64>, budget: &mut usize) {
    if *budget == 0 || out.len() == 8 {
        return;
    }
    *budget -= 1;
    match &stmt.kind {
        StmtKind::Expr(x) => expression(x, out, budget),
        StmtKind::If(test, yes, no) => {
            expression(test, out, budget);
            statement(yes, out, budget);
            if let Some(no) = no {
                statement(no, out, budget);
            }
        }
        StmtKind::Block(stmts) => {
            for s in stmts.iter().take(*budget) {
                statement(s, out, budget);
            }
        }
        StmtKind::Decl(ds, _) => {
            for x in ds.iter().take(*budget).filter_map(|(_, x)| x.as_ref()) {
                expression(x, out, budget);
            }
        }
        _ => {}
    }
}
