//! Unified `operation` declaration parser (`LLP 1203.002`, `LLP 1217.000` D2/F4).
//!
//! Parses replicated `operation Name(params...)` bodies directly over Contract's shared
//! expression parser (`self.expr()`), supporting:
//! - `require <expr> or "code"`
//! - `let <slot> = <collection>.get(<key_exprs...>) or "code"`
//! - `set <slot>.<field> = <expr>`

use super::*;

impl Parser<'_> {
    /// Parse `operation Name(param: type, ...)` with indented steps.
    pub(super) fn operation_decl(&mut self) -> R<OperationDecl> {
        let span = self.expect_word("operation")?;
        let name = self.named_ident(span)?;
        self.expect_punct("(")?;
        let mut params: Vec<Param> = Vec::new();
        self.bracket_depth += 1;
        let header_res = (|| {
            while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
                let (pname, pspan) = self.ident()?;
                if let Some(first) = params.iter().find(|p| p.name == pname) {
                    return duplicate("operation parameter", &pname, pspan, first.span);
                }
                self.expect_punct(":")?;
                let ty = self.type_expr()?;
                params.push(Param {
                    name: pname,
                    ty: Some(ty),
                    default: None,
                    span: pspan,
                });
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
            Ok(())
        })();
        self.bracket_depth = self.bracket_depth.saturating_sub(1);
        header_res?;
        self.newline()?;
        let prev = self.in_operation;
        self.in_operation = true;
        let steps_res = self.required_block(span, "operation", |p| p.operation_step());
        self.in_operation = prev;
        let steps = steps_res?;
        Ok(OperationDecl {
            name,
            params,
            steps,
            span,
        })
    }

    fn operation_step(&mut self) -> R<OperationStep> {
        if self.at_ident("require") {
            let span = self.next().span;
            let raw = self.expr()?;
            let (cond, code) = if self.at_ident("else") || self.at_ident("or") {
                self.next();
                (raw, self.str_lit("a refusal code")?)
            } else if let Expr::Binary(BinOp::Or, lhs, rhs, _) = raw {
                if let Expr::Str(code, _) = *rhs {
                    (*lhs, code)
                } else {
                    return self.err(
                        "syntax-expected",
                        "`require` in an `operation` names its refusal code: `require <cond> else \"code\"` or `require <cond> or \"code\"`",
                    );
                }
            } else {
                return self.err(
                    "syntax-expected",
                    "`require` in an `operation` names its refusal code: `require <cond> else \"code\"` or `require <cond> or \"code\"`",
                );
            };
            self.newline()?;
            return Ok(OperationStep::Require { cond, code, span });
        }
        if self.at_ident("let") {
            let span = self.next().span;
            let (slot, _) = self.ident()?;
            self.expect_punct("=")?;
            let (collection, _) = self.ident()?;
            self.expect_punct(".")?;
            self.expect_word("get")?;
            self.expect_punct("(")?;
            self.bracket_depth += 1;
            let keys = self.call_args();
            self.bracket_depth = self.bracket_depth.saturating_sub(1);
            let keys = keys?;
            let absent = if self.at_ident("else") || self.at_ident("or") {
                self.next();
                self.str_lit("an absent-row refusal code")?
            } else {
                return self.err(
                    "syntax-expected",
                    "`let row = collection.get(key) else \"code\"` needs an absent-row refusal code",
                );
            };
            self.newline()?;
            return Ok(OperationStep::Get {
                slot,
                collection,
                keys,
                absent,
                span,
            });
        }
        if self.at_ident("set") {
            let span = self.next().span;
            let (slot, _) = self.ident()?;
            self.expect_punct(".")?;
            let (field, fspan) = self.ident()?;
            self.expect_punct("=")?;
            let value = self.expr()?;
            self.newline()?;
            return Ok(OperationStep::Set {
                slot,
                fields: vec![(field, value, fspan)],
                span,
            });
        }
        self.err(
            "syntax-expected-statement",
            "an `operation` body holds `require <expr> or \"code\"`, `let row = collection.get(key) or \"code\"`, or `set row.field = <expr>`",
        )
    }
}
