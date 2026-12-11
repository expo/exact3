//! Pure-scalar infix formula parser for flat JSONL `Sandboxed` widgets (`LLP 1210.000` D4.2).
//!
//! Admits both `&&`/`||`/`!` and `and`/`or`/`not`, ternary `? :`, comparisons, arithmetic,
//! pure math calls (`abs`, `min`, `max`, `clamp`, `floor`, `ceil`, `round`, `pow`, `sqrt`,
//! `log`, `exp`, `mod`), `fmt(x, "USD")`, `count(tbl, col == val)`, `tbl[idx].col`, and
//! template interpolation `"...{expr}..."`. Runs strictly on the server; clients receive
//! parserless binary `FormulaExpr` DAGs.

use exact_sdui_wire::{
    BinaryOp, FormulaExpr, InterpPart, MathFn, NumFmt, ScalarValue, StaticTable, UnaryOp,
    MAX_EXPR_DEPTH,
};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError(pub String);

pub struct ParseCtx<'a> {
    pub cells: &'a BTreeMap<String, u16>,
    pub calcs: &'a BTreeMap<String, u16>,
    pub tables: &'a [StaticTable],
    pub loop_var: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Dot,
    Comma,
    Question,
    Colon,
    Bang,
    EqEq,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Eof,
}

fn lex(input: &str) -> Result<Vec<Tok>, ParseError> {
    let b = input.as_bytes();
    let mut i = 0usize;
    let mut out = Vec::new();
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b[i] {
            b'+' => {
                out.push(Tok::Plus);
                i += 1;
            }
            b'-' => {
                out.push(Tok::Minus);
                i += 1;
            }
            b'*' => {
                out.push(Tok::Star);
                i += 1;
            }
            b'/' => {
                out.push(Tok::Slash);
                i += 1;
            }
            b'(' => {
                out.push(Tok::LParen);
                i += 1;
            }
            b')' => {
                out.push(Tok::RParen);
                i += 1;
            }
            b'[' => {
                out.push(Tok::LBracket);
                i += 1;
            }
            b']' => {
                out.push(Tok::RBracket);
                i += 1;
            }
            b'.' => {
                out.push(Tok::Dot);
                i += 1;
            }
            b',' => {
                out.push(Tok::Comma);
                i += 1;
            }
            b'?' => {
                out.push(Tok::Question);
                i += 1;
            }
            b':' => {
                out.push(Tok::Colon);
                i += 1;
            }
            b'=' if b.get(i + 1) == Some(&b'=') => {
                out.push(Tok::EqEq);
                i += 2;
            }
            b'!' if b.get(i + 1) == Some(&b'=') => {
                out.push(Tok::BangEq);
                i += 2;
            }
            b'!' => {
                out.push(Tok::Bang);
                i += 1;
            }
            b'<' if b.get(i + 1) == Some(&b'=') => {
                out.push(Tok::Le);
                i += 2;
            }
            b'<' => {
                out.push(Tok::Lt);
                i += 1;
            }
            b'>' if b.get(i + 1) == Some(&b'=') => {
                out.push(Tok::Ge);
                i += 2;
            }
            b'>' => {
                out.push(Tok::Gt);
                i += 1;
            }
            b'&' if b.get(i + 1) == Some(&b'&') => {
                out.push(Tok::AndAnd);
                i += 2;
            }
            b'|' if b.get(i + 1) == Some(&b'|') => {
                out.push(Tok::OrOr);
                i += 2;
            }
            b'"' | b'\'' => {
                let quote = b[i];
                i += 1;
                let mut s = String::new();
                while i < b.len() && b[i] != quote {
                    if b[i] == b'\\' && i + 1 < b.len() {
                        i += 1;
                        let ch = input[i..].chars().next().unwrap();
                        match ch {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            other => s.push(other),
                        }
                        i += ch.len_utf8();
                    } else {
                        let ch = input[i..].chars().next().unwrap();
                        s.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if i >= b.len() {
                    return Err(ParseError("unterminated string literal".into()));
                }
                i += 1;
                out.push(Tok::Str(s));
            }
            c if c.is_ascii_digit() => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                    i += 1;
                }
                if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                    i += 1;
                    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                        i += 1;
                    }
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let n: f64 = input[start..i]
                    .parse()
                    .map_err(|_| ParseError(format!("invalid number `{}`", &input[start..i])))?;
                if !n.is_finite() {
                    return Err(ParseError("non-finite number literal".into()));
                }
                out.push(Tok::Num(n));
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let word = &input[start..i];
                match word {
                    "and" => out.push(Tok::AndAnd),
                    "or" => out.push(Tok::OrOr),
                    "not" => out.push(Tok::Bang),
                    _ => out.push(Tok::Ident(word.to_owned())),
                }
            }
            _ => {
                let ch = input[i..].chars().next().unwrap();
                return Err(ParseError(format!("unexpected character `{ch}`")));
            }
        }
    }
    out.push(Tok::Eof);
    Ok(out)
}

pub fn parse_formula(input: &str, ctx: &ParseCtx<'_>) -> Result<FormulaExpr, ParseError> {
    let tokens = lex(input)?;
    let mut p = Parser { tokens, at: 0, ctx };
    let expr = p.ternary(0)?;
    if *p.peek() != Tok::Eof {
        return Err(ParseError(format!("trailing token {:?}", p.peek())));
    }
    Ok(expr)
}

/// Parses a template text string with `{expr}` interpolation spans into a `FormulaExpr`.
pub fn parse_interp(template: &str, ctx: &ParseCtx<'_>) -> Result<FormulaExpr, ParseError> {
    if !template.contains('{') {
        return Ok(FormulaExpr::Lit(ScalarValue::Str(template.to_owned())));
    }
    let mut parts = Vec::new();
    let mut i = 0usize;
    let bytes = template.as_bytes();
    let mut lit_start = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if i > lit_start {
                parts.push(InterpPart::Literal(template[lit_start..i].to_owned()));
            }
            let close = template[i + 1..]
                .find('}')
                .map(|r| i + 1 + r)
                .ok_or_else(|| ParseError("unclosed `{` in template".into()))?;
            let expr = parse_formula(&template[i + 1..close], ctx)?;
            parts.push(InterpPart::Expr(expr));
            i = close + 1;
            lit_start = i;
        } else {
            i += 1;
        }
    }
    if lit_start < bytes.len() {
        parts.push(InterpPart::Literal(template[lit_start..].to_owned()));
    }
    Ok(FormulaExpr::Interp(parts))
}

struct Parser<'a> {
    tokens: Vec<Tok>,
    at: usize,
    ctx: &'a ParseCtx<'a>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Tok {
        self.tokens.get(self.at).unwrap_or(&Tok::Eof)
    }
    fn next(&mut self) -> Tok {
        let tok = self.peek().clone();
        if self.at < self.tokens.len() {
            self.at += 1;
        }
        tok
    }
    fn expect(&mut self, expected: &Tok) -> Result<(), ParseError> {
        if self.peek() == expected {
            self.next();
            Ok(())
        } else {
            Err(ParseError(format!(
                "expected {expected:?}, found {:?}",
                self.peek()
            )))
        }
    }
    fn check_depth(depth: usize) -> Result<(), ParseError> {
        if depth > MAX_EXPR_DEPTH {
            Err(ParseError("formula exceeds max depth 16".into()))
        } else {
            Ok(())
        }
    }

    fn ternary(&mut self, depth: usize) -> Result<FormulaExpr, ParseError> {
        Self::check_depth(depth)?;
        let cond = self.or_expr(depth + 1)?;
        if *self.peek() == Tok::Question {
            self.next();
            let t = self.ternary(depth + 1)?;
            self.expect(&Tok::Colon)?;
            let f = self.ternary(depth + 1)?;
            Ok(FormulaExpr::Ternary(
                Box::new(cond),
                Box::new(t),
                Box::new(f),
            ))
        } else {
            Ok(cond)
        }
    }

    fn or_expr(&mut self, depth: usize) -> Result<FormulaExpr, ParseError> {
        let mut lhs = self.and_expr(depth)?;
        while *self.peek() == Tok::OrOr {
            self.next();
            let rhs = self.and_expr(depth)?;
            lhs = FormulaExpr::Binary(BinaryOp::Or, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn and_expr(&mut self, depth: usize) -> Result<FormulaExpr, ParseError> {
        let mut lhs = self.eq_expr(depth)?;
        while *self.peek() == Tok::AndAnd {
            self.next();
            let rhs = self.eq_expr(depth)?;
            lhs = FormulaExpr::Binary(BinaryOp::And, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn eq_expr(&mut self, depth: usize) -> Result<FormulaExpr, ParseError> {
        let mut lhs = self.cmp_expr(depth)?;
        loop {
            let op = match self.peek() {
                Tok::EqEq => BinaryOp::Eq,
                Tok::BangEq => BinaryOp::Ne,
                _ => break,
            };
            self.next();
            let rhs = self.cmp_expr(depth)?;
            lhs = FormulaExpr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn cmp_expr(&mut self, depth: usize) -> Result<FormulaExpr, ParseError> {
        let mut lhs = self.add_expr(depth)?;
        loop {
            let op = match self.peek() {
                Tok::Lt => BinaryOp::Lt,
                Tok::Le => BinaryOp::Le,
                Tok::Gt => BinaryOp::Gt,
                Tok::Ge => BinaryOp::Ge,
                _ => break,
            };
            self.next();
            let rhs = self.add_expr(depth)?;
            lhs = FormulaExpr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn add_expr(&mut self, depth: usize) -> Result<FormulaExpr, ParseError> {
        let mut lhs = self.mul_expr(depth)?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinaryOp::Add,
                Tok::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.next();
            let rhs = self.mul_expr(depth)?;
            lhs = FormulaExpr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn mul_expr(&mut self, depth: usize) -> Result<FormulaExpr, ParseError> {
        let mut lhs = self.unary_expr(depth)?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinaryOp::Mul,
                Tok::Slash => BinaryOp::Div,
                _ => break,
            };
            self.next();
            let rhs = self.unary_expr(depth)?;
            lhs = FormulaExpr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn unary_expr(&mut self, depth: usize) -> Result<FormulaExpr, ParseError> {
        Self::check_depth(depth)?;
        match self.peek() {
            Tok::Minus => {
                self.next();
                Ok(FormulaExpr::Unary(
                    UnaryOp::Neg,
                    Box::new(self.unary_expr(depth + 1)?),
                ))
            }
            Tok::Bang => {
                self.next();
                Ok(FormulaExpr::Unary(
                    UnaryOp::Not,
                    Box::new(self.unary_expr(depth + 1)?),
                ))
            }
            _ => self.primary(depth + 1),
        }
    }

    fn primary(&mut self, depth: usize) -> Result<FormulaExpr, ParseError> {
        Self::check_depth(depth)?;
        match self.next() {
            Tok::Num(n) => Ok(FormulaExpr::Lit(ScalarValue::Number(n))),
            Tok::Str(s) => Ok(FormulaExpr::Lit(ScalarValue::Str(s))),
            Tok::LParen => {
                let inner = self.ternary(depth + 1)?;
                self.expect(&Tok::RParen)?;
                Ok(inner)
            }
            Tok::Ident(name) => {
                if name == "true" {
                    return Ok(FormulaExpr::Lit(ScalarValue::Bool(true)));
                }
                if name == "false" {
                    return Ok(FormulaExpr::Lit(ScalarValue::Bool(false)));
                }
                if *self.peek() == Tok::LParen {
                    self.next();
                    return self.parse_call(&name, depth + 1);
                }
                if *self.peek() == Tok::LBracket {
                    let table_idx = self
                        .ctx
                        .tables
                        .iter()
                        .position(|t| t.name == name)
                        .ok_or_else(|| ParseError(format!("unknown table `{name}`")))?;
                    self.next();
                    let row_idx = self.ternary(depth + 1)?;
                    self.expect(&Tok::RBracket)?;
                    self.expect(&Tok::Dot)?;
                    let Tok::Ident(col_name) = self.next() else {
                        return Err(ParseError("expected column name after `.`".into()));
                    };
                    let col_idx = self.ctx.tables[table_idx]
                        .cols
                        .iter()
                        .position(|c| c == &col_name)
                        .ok_or_else(|| {
                            ParseError(format!("unknown column `{col_name}` on `{name}`"))
                        })?;
                    return Ok(FormulaExpr::TableLookup {
                        table: table_idx as u16,
                        row_idx: Box::new(row_idx),
                        col: col_idx as u16,
                    });
                }
                if self.ctx.loop_var == Some(name.as_str()) {
                    return Ok(FormulaExpr::LoopVar);
                }
                if let Some(&id) = self.ctx.cells.get(&name) {
                    return Ok(FormulaExpr::Cell(id));
                }
                if let Some(&id) = self.ctx.calcs.get(&name) {
                    return Ok(FormulaExpr::Calc(id));
                }
                Err(ParseError(format!("unknown identifier `{name}`")))
            }
            other => Err(ParseError(format!("unexpected token {other:?}"))),
        }
    }

    fn parse_call(&mut self, name: &str, depth: usize) -> Result<FormulaExpr, ParseError> {
        if name == "fmt" {
            let val = self.ternary(depth + 1)?;
            self.expect(&Tok::Comma)?;
            let Tok::Str(spec) = self.next() else {
                return Err(ParseError("fmt() expects string format name".into()));
            };
            self.expect(&Tok::RParen)?;
            let fmt = NumFmt::from_name(&spec)
                .ok_or_else(|| ParseError(format!("unknown format `{spec}`")))?;
            return Ok(FormulaExpr::Format(Box::new(val), fmt));
        }
        if name == "count" {
            let Tok::Ident(tbl_name) = self.next() else {
                return Err(ParseError("count() expects table name".into()));
            };
            let table_idx = self
                .ctx
                .tables
                .iter()
                .position(|t| t.name == tbl_name)
                .ok_or_else(|| ParseError(format!("unknown table `{tbl_name}`")))?;
            self.expect(&Tok::Comma)?;
            let Tok::Ident(col_name) = self.next() else {
                return Err(ParseError("count() expects column name".into()));
            };
            let col_idx = self.ctx.tables[table_idx]
                .cols
                .iter()
                .position(|c| c == &col_name)
                .ok_or_else(|| ParseError(format!("unknown column `{col_name}`")))?;
            let op = match self.next() {
                Tok::EqEq => BinaryOp::Eq,
                Tok::BangEq => BinaryOp::Ne,
                Tok::Lt => BinaryOp::Lt,
                Tok::Le => BinaryOp::Le,
                Tok::Gt => BinaryOp::Gt,
                Tok::Ge => BinaryOp::Ge,
                other => return Err(ParseError(format!("invalid count() op {other:?}"))),
            };
            let rhs = self.ternary(depth + 1)?;
            self.expect(&Tok::RParen)?;
            return Ok(FormulaExpr::TableCount {
                table: table_idx as u16,
                col: col_idx as u16,
                op,
                rhs: Box::new(rhs),
            });
        }
        let func = MathFn::from_name(name)
            .ok_or_else(|| ParseError(format!("unknown function `{name}`")))?;
        let mut args = Vec::new();
        if *self.peek() != Tok::RParen {
            loop {
                args.push(self.ternary(depth + 1)?);
                if *self.peek() == Tok::Comma {
                    self.next();
                } else {
                    break;
                }
            }
        }
        self.expect(&Tok::RParen)?;
        Ok(FormulaExpr::Math(func, args))
    }
}
