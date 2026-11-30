//! Loading a primitive literal does not allocate, throw or call user code.
//! A loop may keep a bounded set in its frame. A nested function has its own.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoopLiteral {
    Number(u64),
    Boolean(bool),
    Null,
    Undefined,
}

impl LoopLiteral {
    pub(crate) fn of(x: &Expr) -> Option<Self> {
        match x.kind {
            ExprKind::Number(n) => Some(Self::Number(n.to_bits())),
            ExprKind::Bool(b) => Some(Self::Boolean(b)),
            ExprKind::Null => Some(Self::Null),
            ExprKind::Undefined => Some(Self::Undefined),
            _ => None,
        }
    }

    pub(crate) fn load(self, compiler: &mut Compiler<'_>) -> Reg {
        match self {
            Self::Number(bits) => compiler.number(f64::from_bits(bits)),
            Self::Boolean(b) => compiler.value(Op::LoadBool, &[u32::from(b)]),
            Self::Null => compiler.value(Op::LoadNull, &[]),
            Self::Undefined => compiler.value(Op::LoadUndef, &[]),
        }
    }
}

impl Compiler<'_> {
    pub(super) fn loop_literals(
        &mut self,
        test: Option<&Expr>,
        update: Option<&Expr>,
        body: &Stmt,
    ) -> usize {
        let start = self.frame().loop_literals.len();
        let mut values = Vec::new();
        let mut budget = 64;
        for expr in test.into_iter().chain(update) {
            expression(expr, &mut values, &mut budget);
        }
        statement(body, &mut values, &mut budget);
        for literal in values {
            if self.cached_literal(literal).is_none() {
                let r = literal.load(self);
                self.frame().loop_literals.push((literal, r));
            }
        }
        self.frame().last = None;
        start
    }

    pub(crate) fn cached_literal(&mut self, literal: LoopLiteral) -> Option<Reg> {
        self.frame()
            .loop_literals
            .iter()
            .rev()
            .find(|(k, _)| *k == literal)
            .map(|p| p.1)
    }

    pub(crate) fn literal_value(&mut self, literal: LoopLiteral) -> Reg {
        match self.cached_literal(literal) {
            Some(r) => self.value(Op::Move, &[r]),
            None => literal.load(self),
        }
    }

    pub(crate) fn number_operand(&mut self, n: f64) -> Reg {
        self.cached_literal(LoopLiteral::Number(n.to_bits()))
            .unwrap_or_else(|| self.number(n))
    }
}

fn expression(x: &Expr, out: &mut Vec<LoopLiteral>, budget: &mut usize) {
    if *budget == 0 || out.len() == 8 {
        return;
    }
    *budget -= 1;
    let literal = if matches!(x.kind, ExprKind::Update(_, _, _)) {
        Some(LoopLiteral::Number(1f64.to_bits()))
    } else {
        LoopLiteral::of(x)
    };
    if let Some(literal) = literal {
        if !out.contains(&literal) {
            out.push(literal);
        }
        return;
    }
    match &x.kind {
        ExprKind::Binary(_, a, b) | ExprKind::Assign(_, a, b) => {
            expression(a, out, budget);
            expression(b, out, budget);
        }
        ExprKind::Member(a, Key::Computed(b)) => {
            expression(a, out, budget);
            expression(b, out, budget);
        }
        ExprKind::Unary(_, a) => expression(a, out, budget),
        _ => {}
    }
}

fn statement(stmt: &Stmt, out: &mut Vec<LoopLiteral>, budget: &mut usize) {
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
