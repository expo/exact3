//! Expressions: precedence climbing over binary operators, prefix
//! operators, postfix field access, and primaries (literals, templates,
//! calls, `some`, inline `match`), with the depth each node is built at.

use super::*;

/// How deeply expressions may nest in the source (parentheses, prefix
/// operators, arguments, branches), and how deep one expression's tree may
/// be (a long `+` chain is a deep tree). Every later pass recurses over the
/// tree; these bounds keep a compile inside a 2 MB thread's stack even
/// unoptimized (a release build has room for ten times as much), and past
/// them is a refusal, never a stack overflow. No app's deepest expression
/// is a third of either (21 levels, 2026-09-22).
const MAX_NESTING: u32 = 64;
const MAX_TREE_DEPTH: usize = 100;

impl Parser<'_> {
    #[inline(never)]
    pub(super) fn record_expression(&mut self, start: usize, expr: &mut Expr) {
        let range = (self.tokens[start].span, self.tokens[self.pos - 1].span);
        if let Some(id) = expr.expression_id() {
            self.expression_ranges[id.get() as usize - 1] = range;
        } else {
            #[cfg(test)]
            let capacity = self.expression_ranges.capacity();
            self.expression_ranges.push(range);
            #[cfg(test)]
            if self.expression_ranges.capacity() != capacity {
                self.expression_work += self.expression_ranges.len() - 1;
            }
            let id = u32::try_from(self.expression_ranges.len()).expect("source expression limit");
            expr.mark_expression(std::num::NonZeroU32::new(id).unwrap());
        }
        #[cfg(test)]
        {
            self.expression_work += 1;
        }
    }

    pub(super) fn expr(&mut self) -> R<Expr> {
        self.nest()?;
        let e = self.ternary();
        self.depth -= 1;
        e
    }

    /// Record the depth of a node just built over children `below` deep,
    /// refusing it past the bound before anything deeper exists.
    pub(super) fn built(&mut self, below: usize, span: Span) -> R<()> {
        self.last = below + 1;
        if self.last > MAX_TREE_DEPTH {
            return Err(SyntaxError {
                id: "syntax-expression-depth",
                message: format!(
                    "this expression is more than {MAX_TREE_DEPTH} operations deep: split it into `derive`s"
                ),
                span,
            });
        }
        Ok(())
    }

    pub(super) fn nest(&mut self) -> R<()> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            self.depth -= 1;
            return self.err(
                "syntax-expression-depth",
                format!("expressions nest more than {MAX_NESTING} deep here: name the inner ones with `derive`"),
            );
        }
        Ok(())
    }

    pub(super) fn ternary(&mut self) -> R<Expr> {
        let start = self.pos;
        let cond = self.coalesce()?;
        if self.eat_punct("?") {
            let below = self.last;
            let a = self.expr()?;
            let below = below.max(self.last);
            // A ternary broken over lines outside brackets: the
            // next line starts with its `:`.
            let next = self.tokens[self.pos..]
                .iter()
                .find(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Indent));
            if matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Indent)
                && matches!(next.map(|t| &t.kind), Some(TokenKind::Punct(":")))
            {
                return self.err(
                    "syntax-expected",
                    "the ternary's `:` is on the next line, and a line ends an expression \
                     outside brackets: wrap the whole ternary in parentheses, as in \
                     `let label = (done\n      ? \"Done\"\n      : \"Open\")`",
                );
            }
            self.expect_punct(":")?;
            let b = self.expr()?;
            let span = cond.span();
            self.built(below.max(self.last), span)?;
            let mut expr = Expr::Ternary(Box::new(cond), Box::new(a), Box::new(b), span);
            self.record_expression(start, &mut expr);
            return Ok(expr);
        }
        Ok(cond)
    }

    pub(super) fn binary(&mut self, min_prec: u8) -> R<Expr> {
        let start = self.pos;
        let mut left = self.unary()?;
        let mut depth = self.last;
        loop {
            let (op, prec) = match self.peek_kind() {
                TokenKind::Punct("||") => (BinOp::Or, 1),
                TokenKind::Ident(w) if w == "or" => {
                    if self.in_operation && matches!(self.peek2(), TokenKind::Str(_)) {
                        break;
                    }
                    if self.strict_vnext {
                        return self.err(
                            "syntax-legacy-bool",
                            "legacy `or` is removed in Exact 3 (`P17`): write `||` instead",
                        );
                    }
                    (BinOp::Or, 1)
                }
                TokenKind::Punct("&&") => (BinOp::And, 2),
                TokenKind::Ident(w) if w == "and" => {
                    if self.strict_vnext {
                        return self.err(
                            "syntax-legacy-bool",
                            "legacy `and` is removed in Exact 3 (`P17`): write `&&` instead",
                        );
                    }
                    (BinOp::And, 2)
                }
                TokenKind::Punct("==") => (BinOp::Eq, 3),
                TokenKind::Punct("!=") => (BinOp::Ne, 3),
                TokenKind::Punct("<") => (BinOp::Lt, 4),
                TokenKind::Punct("<=") => (BinOp::Le, 4),
                TokenKind::Punct(">") => (BinOp::Gt, 4),
                TokenKind::Punct(">=") => (BinOp::Ge, 4),
                TokenKind::Punct("+") => (BinOp::Add, 5),
                TokenKind::Punct("-") => (BinOp::Sub, 5),
                TokenKind::Punct("*") => (BinOp::Mul, 6),
                TokenKind::Punct("/") => (BinOp::Div, 6),
                TokenKind::Punct("%") => (BinOp::Rem, 6),
                _ => break,
            };
            if prec < min_prec {
                break;
            }
            self.next();
            // `a === b`: `==` then `=`.
            if matches!(op, BinOp::Eq | BinOp::Ne) && self.at_punct("=") {
                let strict = if op == BinOp::Eq { "===" } else { "!==" };
                let loose = if op == BinOp::Eq { "==" } else { "!=" };
                return self.err(
                    "syntax-refused-idiom",
                    format!("Contract has no `{strict}`: write `{loose}`, which compares lists and records by value"),
                );
            }
            let right = self.binary(prec + 1)?;
            let span = left.span();
            self.built(depth.max(self.last), span)?;
            depth = self.last;
            left = Expr::Binary(op, Box::new(left), Box::new(right), span);
            self.record_expression(start, &mut left);
        }
        self.last = depth;
        Ok(left)
    }

    pub(super) fn unary(&mut self) -> R<Expr> {
        self.refuse_update_operator()?;
        let op = if self.at_punct("-") {
            UnOp::Neg
        } else if self.at_punct("!") {
            UnOp::Not
        } else if self.at_ident("not") {
            if self.strict_vnext {
                return self.err(
                    "syntax-legacy-bool",
                    "legacy `not` is removed in Exact 3 (`P17`): write `!` instead",
                );
            }
            UnOp::Not
        } else {
            return self.postfix();
        };
        let start = self.pos;
        let span = self.next().span;
        self.nest()?;
        let e = self.unary();
        self.depth -= 1;
        let e = e?;
        self.built(self.last, span)?;
        let mut expr = Expr::Unary(op, Box::new(e), span);
        self.record_expression(start, &mut expr);
        Ok(expr)
    }

    pub(super) fn postfix(&mut self) -> R<Expr> {
        let start = self.pos;
        let mut e = self.primary()?;
        self.record_expression(start, &mut e);
        loop {
            let (last, next) = (self.tokens[self.pos - 1].span, self.peek().span);
            if next.line == last.line {
                self.refuse_update_operator()?;
            }
            // `xs[i]`, `s[0]`: the web's bracket indexing, directly after its value.
            if self.at_punct("[") && next.line == last.line && next.col == last.end_col {
                return self.err(
                    "syntax-refused-idiom",
                    "Contract has no `xs[i]`: write `xs.at(i)`, an option (`none` past the end; a negative index counts from the end, unlike `xs[i]`), read as `match xs.at(i) { case some(x) => x, case none => 0 }` with what `none` shows; for text, `s.slice(i, i + 1)`",
                );
            }
            if self.at_punct("?.") {
                let opt_span = self.next().span;
                e = self.optional_chain(e, start, opt_span)?;
                continue;
            }
            if !self.at_punct(".") {
                break;
            }
            self.next();
            let (field, span) = self.field_name()?;
            // `xs.map(f)`: the web's method call, directly after the name.
            let next = self.peek().span;
            // Pre-scanned file-local namespace references (`LLP 1217.002` N3):
            // disambiguate 2-dot enums (`Ns.Enum.Variant(...)`), 1-dot calls
            // (`Ns.NoVariables()`, `Helpers.trim(x)`), and 1-dot members (`Styles.length`,
            // `Styles.Card`) before method/1-dot-enum heuristics can destroy them.
            if let Expr::Ident(ref ns_name, _) = e {
                if self.namespaces.contains(ns_name) {
                    let ns_name = ns_name.clone();
                    let touching_call = self.at_punct("(")
                        && next.line == span.line
                        && next.col == span.col + field.chars().count() as u32;
                    if field.starts_with(|c: char| c.is_ascii_uppercase())
                        && self.at_punct(".")
                        && matches!(self.peek2(), TokenKind::Ident(v) if v.starts_with(|c: char| c.is_ascii_uppercase()))
                    {
                        self.next();
                        let (variant, vspan) = self.ident()?;
                        let vnext = self.peek().span;
                        let vcall = self.at_punct("(")
                            && vnext.line == vspan.line
                            && vnext.col == vspan.col + variant.chars().count() as u32;
                        let args = if vcall {
                            let below = self.last;
                            self.next();
                            self.bracket_depth += 1;
                            let args = self.call_args();
                            self.bracket_depth = self.bracket_depth.saturating_sub(1);
                            let args = args?;
                            self.built(below.max(self.last), vspan)?;
                            args
                        } else {
                            self.built(self.last, vspan)?;
                            Vec::new()
                        };
                        e = Expr::EnumVariant {
                            enum_name: format!("{ns_name}.{field}"),
                            variant,
                            args,
                            span: vspan,
                        };
                        self.record_expression(start, &mut e);
                        continue;
                    }
                    if touching_call {
                        let below = self.last;
                        self.next();
                        self.bracket_depth += 1;
                        let args = self.call_args();
                        self.bracket_depth = self.bracket_depth.saturating_sub(1);
                        let args = args?;
                        self.built(below.max(self.last), span)?;
                        e = Expr::Call(format!("{ns_name}.{field}"), args, span);
                        self.record_expression(start, &mut e);
                        continue;
                    }
                    self.built(self.last, span)?;
                    e = Expr::Member(Box::new(e), field, span);
                    self.record_expression(start, &mut e);
                    continue;
                }
            }
            // `Enum.Variant(args…)` or `Map.empty()` / `Set.from(...)` (`LLP 1196` D2b / `LLP 1217.000`).
            if let Expr::Ident(ref ns_name, _) = e {
                if ns_name.starts_with(|c: char| c.is_ascii_uppercase()) {
                    let ns_name = ns_name.clone();
                    let touching_call = self.at_punct("(")
                        && next.line == span.line
                        && next.col == span.col + field.chars().count() as u32;
                    if field.starts_with(|c: char| c.is_ascii_uppercase()) {
                        if touching_call {
                            let below = self.last;
                            self.next();
                            self.bracket_depth += 1;
                            let args = self.call_args();
                            self.bracket_depth = self.bracket_depth.saturating_sub(1);
                            let args = args?;
                            self.built(below.max(self.last), span)?;
                            if args.iter().any(|a| matches!(a, Expr::NamedArg(..))) {
                                e = Expr::Call(format!("{ns_name}.{field}"), args, span);
                            } else {
                                e = Expr::EnumVariant {
                                    enum_name: ns_name,
                                    variant: field,
                                    args,
                                    span,
                                };
                            }
                            self.record_expression(start, &mut e);
                            continue;
                        }
                        self.built(self.last, span)?;
                        e = Expr::EnumVariant {
                            enum_name: ns_name,
                            variant: field,
                            args: Vec::new(),
                            span,
                        };
                        self.record_expression(start, &mut e);
                        continue;
                    } else if touching_call && !crate::idioms::is_method(&field) {
                        let below = self.last;
                        self.next();
                        self.bracket_depth += 1;
                        let args = self.call_args();
                        self.bracket_depth = self.bracket_depth.saturating_sub(1);
                        let args = args?;
                        self.built(below.max(self.last), span)?;
                        let head = match (ns_name.as_str(), field.as_str()) {
                            ("Map", "empty") => crate::MAP_EMPTY_CALL.to_string(),
                            ("Map", "from") => crate::MAP_FROM_CALL.to_string(),
                            ("Set", "empty") => crate::SET_EMPTY_CALL.to_string(),
                            ("Set", "from") => crate::SET_FROM_CALL.to_string(),
                            _ => format!("{ns_name}.{field}"),
                        };
                        e = Expr::Call(head, args, span);
                        self.record_expression(start, &mut e);
                        continue;
                    }
                }
            }
            if self.at_punct("(")
                && next.line == span.line
                && next.col == span.col + field.chars().count() as u32
            {
                // @ref LLP 1116.015 D2 / LLP 1217.000 D2/D5 — method calls on values.
                if crate::idioms::is_method(&field) || Self::is_vnext_method(&field) {
                    let below = self.last;
                    self.next();
                    self.bracket_depth += 1;
                    let call_args = self.call_args();
                    self.bracket_depth = self.bracket_depth.saturating_sub(1);
                    let call_args = call_args?;
                    self.built(below.max(self.last), span)?;
                    if let Some(desugared) =
                        self.desugar_method_call(e.clone(), &field, call_args.clone(), span)
                    {
                        e = desugared;
                    } else {
                        let mut args = vec![e];
                        args.extend(call_args);
                        self.methods.push((field.clone(), span, self.in_block));
                        e = Expr::Call(field, args, span);
                    }
                    self.record_expression(start, &mut e);
                    continue;
                }
                return Err(SyntaxError {
                    id: "syntax-method-call",
                    message: format!(
                        "`.{field}(…)` is a method call: {}",
                        crate::idioms::method_fix(&field)
                    ),
                    span,
                });
            }
            self.built(self.last, span)?;
            // `xs.length` is `length(xs)`, which the checker resolves by the
            // receiver's type: a record's `length` field is read as one
            // (@ref LLP 1116.015 D2).
            e = if field == "length" {
                self.methods.push((field.clone(), span, self.in_block));
                Expr::Call(field, vec![e], span)
            } else {
                Expr::Member(Box::new(e), field, span)
            };
            self.record_expression(start, &mut e);
        }
        // Closed effect lifecycle predicate: `x is Ok | Pending | Failed | Idle | Cancelled`
        // (`LLP 1217.000` D4).
        if self.at_ident("is")
            && matches!(self.peek2(), TokenKind::Ident(s)
                if matches!(s.as_str(), "Ok" | "Pending" | "Failed" | "Idle" | "Cancelled"))
        {
            self.next();
            let (state, state_span) = self.ident()?;
            let head = match state.as_str() {
                "Pending" => "pending",
                "Failed" => "failed",
                "Ok" => crate::IS_OK_CALL,
                "Idle" => crate::IS_IDLE_CALL,
                "Cancelled" => crate::IS_CANCELLED_CALL,
                _ => unreachable!(),
            };
            self.built(self.last, state_span)?;
            e = Expr::Call(head.into(), vec![e], state_span);
            self.record_expression(start, &mut e);
        }
        Ok(e)
    }

    // Only expression positions distinguish updates from CSS's dashed names.
    // Keep the signs separate in the lexer for `color-profile --brand`.
    fn refuse_update_operator(&self) -> R<()> {
        let first = self.peek();
        let Some(second) = self.tokens.get(self.pos + 1) else {
            return Ok(());
        };
        if let (TokenKind::Punct(sign @ ("-" | "+")), TokenKind::Punct(other)) =
            (&first.kind, &second.kind)
        {
            if sign == other
                && first.span.line == second.span.line
                && first.span.end_col == second.span.col
            {
                return self.err(
                    "syntax-refused-idiom",
                    format!("Contract has no `{sign}{sign}`: write `n {sign} 1`, or `n = n {sign} 1` in an action; for double negation write `-(-n)` or `- -n`"),
                );
            }
        }
        Ok(())
    }

    pub(super) fn primary(&mut self) -> R<Expr> {
        let t = self.next();
        let span = t.span;
        // A leaf's depth; a composite records its own below.
        self.last = 1;
        match t.kind {
            TokenKind::Number(n) => Ok(Expr::Number(n, span)),
            TokenKind::Str(s) => Ok(Expr::Str(s, span)),
            TokenKind::Template(raw) => self.template(&raw, span),
            TokenKind::Punct("(") => {
                self.bracket_depth += 1;
                let res = (|| {
                    let e = self.expr()?;
                    self.expect_punct(")")?;
                    Ok(e)
                })();
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
                res
            }
            TokenKind::Punct("[") => {
                self.bracket_depth += 1;
                let res = self.list_expression(span);
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
                res
            }
            TokenKind::Punct("{") => self.record_literal_expression(span),
            TokenKind::Ident(w) => self.primary_ident(w, span),
            other => Err(expected_expression(&other, span)),
        }
    }

    // Keep the list's temporaries off the stack when parsing other forms.
    // Items may span lines, and a trailing comma is allowed (LLP 1088 §9.1).
    #[inline(never)]
    fn list_expression(&mut self, span: Span) -> R<Expr> {
        let (mut items, mut deepest) = (Vec::new(), 0);
        while !self.at_punct("]") {
            if self.at_punct("...") || self.at_punct(".") {
                return self.err(
                    "syntax-refused-idiom",
                    "Contract has no spread: write `xs.concat([x])` for `[...xs, x]`",
                );
            }
            items.push(self.expr()?);
            deepest = deepest.max(self.last);
            if !self.eat_punct(",") {
                break;
            }
        }
        if !self.eat_punct("]") {
            return self.err(
                "syntax-expected",
                format!(
                    "expected `,` or `]` in a list, found {}",
                    describe(self.peek_kind())
                ),
            );
        }
        self.built(deepest, span)?;
        Ok(Expr::List(items, span))
    }

    #[inline(never)]
    fn primary_ident(&mut self, word: String, span: Span) -> R<Expr> {
        // `none(value=1)`: a reserved word names no shape (LLP 1088 D5).
        if matches!(word.as_str(), "true" | "false" | "none") && self.at_punct("(") {
            return Err(SyntaxError {
                id: "syntax-keyword-as-value",
                message: format!(
                    "{}, so it names no shape or function",
                    super::names::reserved_message(&word).replace("; choose another name", "")
                ),
                span,
            });
        }
        match word.as_str() {
            "true" => Ok(Expr::Bool(true, span)),
            "false" => Ok(Expr::Bool(false, span)),
            "none" => Ok(Expr::None(span)),
            "some" => self.some_expression(span),
            "parseId" if self.at_punct("<") => self.parse_id_expr(span),
            "parseJson" if self.at_punct("<") => self.parse_json_expr(span),
            "match" => self.match_expression(span),
            // A contextual keyword (`state`, `key`, `refresh`) reads as the
            // name it is here; a reserved one is never a value (LLP 1088 D5).
            _ if super::names::is_reserved(&word) => Err(SyntaxError {
                id: "syntax-keyword-as-value",
                message: format!(
                    "`{word}` is reserved in Contract (it shapes an expression), so it is not a value"
                ),
                span,
            }),
            _ if self.eat_punct("(") => self.call_expression(word, span),
            _ => Ok(Expr::Ident(word, span)),
        }
    }

    #[inline(never)]
    fn some_expression(&mut self, span: Span) -> R<Expr> {
        self.expect_punct("(")?;
        let e = self.expr()?;
        // `some(xs, x => …)`: the web's `Array.prototype.some`.
        if self.at_punct(",") {
            return self.err(
                "syntax-refused-idiom",
                format!(
                    "`some(x)` makes an option; {}",
                    crate::idioms::refusal("some").expect("refused")
                ),
            );
        }
        self.expect_punct(")")?;
        self.built(self.last, span)?;
        Ok(Expr::Some(Box::new(e), span))
    }

    #[inline(never)]
    fn match_expression(&mut self, span: Span) -> R<Expr> {
        let subject = self.expr()?;
        let below = self.last;
        if !self.at_punct("{") {
            return self.match_expr_indented(subject, below, span);
        }
        if self.strict_vnext {
            return self.err(
                "syntax-legacy-match",
                "braced `match ... { case ... }` is removed in Exact 3 (`P17`): write brace-free indented `match` without `{` or `case`",
            );
        }
        self.expect_punct("{")?;
        if self.is_enum_match_ahead() {
            return self.enum_match_expr(subject, below, span);
        }
        self.expect_word("case")?;
        self.case_word("some")?;
        self.expect_punct("(")?;
        let var = self.named_ident(span)?;
        self.expect_punct(")")?;
        self.expect_punct("=>")?;
        let some = self.expr()?;
        let below = below.max(self.last);
        self.expect_punct(",")?;
        self.expect_word("case")?;
        self.case_word("none")?;
        self.expect_punct("=>")?;
        let none = self.expr()?;
        self.built(below.max(self.last), span)?;
        self.eat_punct(",");
        self.expect_punct("}")?;
        Ok(Expr::Match {
            subject: Box::new(subject),
            var,
            some: Box::new(some),
            none: Box::new(none),
            span,
        })
    }

    #[inline(never)]
    fn call_expression(&mut self, name: String, span: Span) -> R<Expr> {
        let start = self.pos - 2;
        self.bracket_depth += 1;
        let args = self.call_args();
        self.bracket_depth = self.bracket_depth.saturating_sub(1);
        let args = args?;
        if self.strict_vnext
            && args.len() == 1
            && matches!(name.as_str(), "pending" | "failed" | "ok")
        {
            let state = match name.as_str() {
                "pending" => "Pending",
                "failed" => "Failed",
                _ => "Ok",
            };
            return Err(SyntaxError {
                id: "syntax-legacy-predicate",
                message: format!(
                    "legacy `{name}(x)` is removed in Exact 3 (`P17`): write `x is {state}` instead"
                ),
                span,
            });
        }
        if (crate::idioms::is_method(&name) || name == "length") && !args.is_empty() {
            let message = crate::idioms::method_form(&name, &args);
            let edits = self.method_edits(start, &name, args.len());
            self.free.push((
                name.clone(),
                SyntaxError {
                    id: "syntax-method-form",
                    message,
                    span,
                },
                edits,
                self.in_block,
            ));
        }
        self.built(self.last, span)?;
        Ok(self.desugar_math_call(&name, args, span))
    }

    /// Whether an arrow function starts here: `x =>`, `() =>`, `(x) =>`,
    /// `(x, i) =>`, or parenthesized destructuring `({ a, b }, i) =>` (`LLP 1217.004` R2).
    pub(super) fn arrow_ahead(&self) -> bool {
        let at = |k: usize| &self.tokens[(self.pos + k).min(self.tokens.len() - 1)].kind;
        let name = |k: usize| matches!(at(k), TokenKind::Ident(_));
        let punct = |k: usize, p: &str| matches!(at(k), TokenKind::Punct(q) if *q == p);
        if name(0) {
            return punct(1, "=>");
        }
        if !punct(0, "(") {
            return false;
        }
        let skip_param = |mut k: usize| -> Option<usize> {
            if name(k) {
                return Some(k + 1);
            }
            if punct(k, "{") {
                let mut depth = 0usize;
                while self.pos + k < self.tokens.len() {
                    match at(k) {
                        TokenKind::Punct("{") => depth += 1,
                        TokenKind::Punct("}") => {
                            depth -= 1;
                            if depth == 0 {
                                return Some(k + 1);
                            }
                        }
                        TokenKind::Eof => return None,
                        _ => {}
                    }
                    k += 1;
                }
            }
            None
        };
        let mut k = 1;
        if let Some(next) = skip_param(k) {
            k = next;
            while punct(k, ",") {
                let Some(next) = skip_param(k + 1) else {
                    break;
                };
                k = next;
            }
        }
        punct(k, ")") && punct(k + 1, "=>")
    }

    /// An arrow function: its parameters (identifiers or `{ ... }` patterns), `=>`, and one expression.
    pub(super) fn arrow(&mut self) -> R<Expr> {
        let start = self.pos;
        let span = self.peek().span;
        let mut params = Vec::new();
        let mut param_pats: Vec<Option<RecordPat>> = Vec::new();
        let mut seen_locals: Vec<(String, Span)> = Vec::new();
        let mut projections: Vec<(String, Span, String, Vec<(String, Span)>)> = Vec::new();
        if self.eat_punct("(") {
            while !self.at_punct(")") {
                if self.at_punct("{") {
                    let pat = self.parse_record_pat(0, &mut seen_locals)?;
                    let synth = self.fresh_hygienic("p");
                    for (local, bspan, chain) in pat.bound_paths() {
                        projections.push((local, bspan, synth.clone(), chain));
                    }
                    params.push(synth);
                    param_pats.push(Some(pat));
                } else {
                    let (pname, pspan) = self.ident()?;
                    if let Some((_, first)) = seen_locals.iter().find(|(n, _)| n == &pname) {
                        return Err(SyntaxError {
                            id: "syntax-duplicate-declaration",
                            message: format!(
                                "`{pname}` is bound twice in the same callback parameters (first at line {})",
                                first.line
                            ),
                            span: pspan,
                        });
                    }
                    seen_locals.push((pname.clone(), pspan));
                    params.push(pname);
                    param_pats.push(None);
                }
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
        } else {
            params.push(self.ident()?.0);
            param_pats.push(None);
        }
        self.expect_punct("=>")?;
        let mut body = self.expr()?;
        // `x => text x.name`: a view node where a value goes.
        if matches!(body, Expr::Ident(..)) && !self.at_punct(",") && !self.at_punct(")") {
            return Err(SyntaxError {
                id: "syntax-callback-view",
                message: "a callback returns one value, not a view node: repeat children with `for x in xs key=x.id` under their parent".into(),
                span: body.span(),
            });
        }
        for (local, bspan, synth, chain) in projections.into_iter().rev() {
            body = Expr::Let {
                name: local,
                value: Box::new(super::pat::build_member_chain(&synth, &chain, bspan)),
                body: Box::new(body),
                authored: false,
                pat: None,
                span: bspan,
            };
        }
        self.built(self.last, span)?;
        let mut expr = Expr::Arrow {
            params,
            param_pats,
            body: Box::new(body),
            span,
        };
        self.record_expression(start, &mut expr);
        Ok(expr)
    }

    pub(super) fn template(&mut self, raw: &str, span: Span) -> R<Expr> {
        let (mut parts, mut deepest) = (Vec::new(), 0);
        let mut text = String::new();
        let mut pos = 0;
        // Text decodes the escapes a `"…"` string does; `\${` is literal text.
        while let Some(c) = raw[pos..].chars().next() {
            if c == '\\' {
                let (decoded, len) = escape(&raw[pos + 1..]).map_err(|message| SyntaxError {
                    id: "syntax-bad-escape",
                    message,
                    span: Span {
                        source_id: span.source_id,
                        ..Span::point(span.line, span.col + 1 + pos as u32)
                    },
                })?;
                text.push(decoded);
                pos += 1 + len;
                continue;
            }
            if !raw[pos..].starts_with("${") {
                text.push(c);
                pos += c.len_utf8();
                continue;
            }
            let after = &raw[pos + 2..];
            let end = template_expr_end(after).ok_or(SyntaxError {
                id: "syntax-unterminated-template-expr",
                message: "`${` never closes`}`".into(),
                span,
            })?;
            if !text.is_empty() {
                parts.push(TemplatePart::Text(std::mem::take(&mut text)));
            }
            let inner = &after[..end];
            // Leading spaces in an expression fragment are not file indentation.
            let leading = inner.len() - inner.trim_start_matches(' ').len();
            let inner = &inner[leading..];
            // `raw` starts after the backtick. Keep byte offsets through Unicode
            // prefixes, repeated interpolations, and recursively nested templates.
            let col = span.col + 1 + (raw.len() - after.len() + leading) as u32;
            // Wrap multi-line `${...}` in synthetic parens only when it spans lines
            // so newlines inside `${...}` join like other bracketed expressions.
            let mut tokens = if inner.contains('\n') {
                let mut wrapped = String::with_capacity(inner.len() + 2);
                wrapped.push('(');
                wrapped.push_str(inner);
                wrapped.push(')');
                let mut t = Lexer::tokenize_at(
                    &wrapped,
                    Span {
                        source_id: span.source_id,
                        ..Span::point(span.line, col.saturating_sub(1).max(1))
                    },
                )?;
                // Strip the synthetic outer `(` and `)`.
                if matches!(t.first().map(|tok| &tok.kind), Some(TokenKind::Punct("("))) {
                    t.remove(0);
                }
                if let Some(close_pos) = t
                    .iter()
                    .rposition(|tok| matches!(tok.kind, TokenKind::Punct(")")))
                {
                    t.remove(close_pos);
                }
                t
            } else {
                Lexer::tokenize_at(
                    inner,
                    Span {
                        source_id: span.source_id,
                        ..Span::point(span.line, col)
                    },
                )?
            };
            // A template fragment ends at its closing brace, not the next file
            // line. In particular, `${}` must report that brace's position.
            tokens.last_mut().unwrap().span = Span {
                source_id: span.source_id,
                ..Span::point(span.line, col + inner.len() as u32)
            };
            let mut sub = Parser {
                depth: self.depth,
                view_depth: self.view_depth,
                in_block: self.in_block,
                synth: self.synth,
                bracket_depth: self.bracket_depth + 1,
                strict_vnext: self.strict_vnext,
                in_operation: false,
                namespaces: std::rc::Rc::clone(&self.namespaces),
                ..Parser::new(tokens)
            };
            let mark = self.expression_ranges.len();
            std::mem::swap(&mut self.expression_ranges, &mut sub.expression_ranges);
            let result = sub.expr();
            self.synth = sub.synth;
            std::mem::swap(&mut self.expression_ranges, &mut sub.expression_ranges);
            if result.is_err() {
                self.expression_ranges.truncate(mark);
            }
            let e = result?;
            self.free.append(&mut sub.free);
            self.retired.append(&mut sub.retired);
            self.edits.append(&mut sub.edits);
            self.methods.append(&mut sub.methods);
            deepest = deepest.max(sub.last);
            while matches!(sub.peek_kind(), TokenKind::Newline | TokenKind::Dedent) {
                sub.next();
            }
            if !matches!(sub.peek_kind(), TokenKind::Eof) {
                self.expression_ranges.truncate(mark);
                return sub.err("syntax-template-expr", "unexpected token in `${…}`");
            }
            #[cfg(test)]
            {
                self.expression_work += sub.expression_work;
            }
            self.names
                .extend(sub.names)
                .expect("interpolations declare no source units");
            parts.push(TemplatePart::Expr(e));
            pos += 2 + end + 1;
        }
        if !text.is_empty() {
            parts.push(TemplatePart::Text(text));
        }
        self.built(deepest, span)?;
        Ok(Expr::Template(parts, span))
    }
}

#[cold]
#[inline(never)]
fn expected_expression(kind: &TokenKind, span: Span) -> SyntaxError {
    // `press={() => add()}`: a JSX handler.
    let hint = if matches!(kind, TokenKind::Punct("{")) {
        "; Contract has no `{…}`: a handler names an action (`press=add`, `press=add(item)`) and a value is written directly (`width=10`)"
    } else {
        ""
    };
    SyntaxError {
        id: "syntax-expected-expression",
        message: format!("expected an expression, found {}{hint}", describe(kind)),
        span,
    }
}

#[cfg(test)]
mod extent_work {
    use super::*;

    fn within_limit(count: usize, work: usize) -> bool {
        work <= 4 * count + 1
    }

    fn merge_accumulated_ranges(
        names: &NameSpans,
        parts: &[TemplatePart],
        mut work: usize,
    ) -> usize {
        let mut retained = std::collections::BTreeMap::new();
        for part in parts {
            let TemplatePart::Expr(expr) = part else {
                panic!("expected an interpolation");
            };
            let (first, last) = names.expression(expr).unwrap();
            let mut incoming = std::collections::BTreeMap::from([(first, last)]);
            if !retained.is_empty() {
                work += retained.len() + incoming.len();
            }
            retained.append(&mut incoming);
        }
        work
    }

    #[test]
    fn interpolation_extent_work_is_proportional_to_input() {
        let mut over = Vec::new();
        for count in [10, 100, 1_000] {
            let input = format!("fn f(): string = `{}`\n", "${(0)}".repeat(count));
            let started = std::time::Instant::now();
            let tokens = Lexer::tokenize(&input, 1).unwrap();
            let mut parser = Parser::for_file(tokens, &input);
            let file = parser.file().unwrap();
            let Expr::Template(parts, _) = &file.fns[0].body else {
                panic!("expected a template");
            };
            assert_eq!(parts.len(), count);
            let work = parser.expression_work;
            eprintln!(
                "{count} interpolations, {work} extent operations, {:?}",
                started.elapsed()
            );
            if !within_limit(count, work) {
                over.push((count, work));
            }
            let excess = merge_accumulated_ranges(&file.names, parts, work);
            assert!(
                !within_limit(count, excess),
                "the old merge must exceed the work bound"
            );
            eprintln!("retained merge of {excess} operations refused");
        }
        assert!(over.is_empty(), "extent work exceeds 4N + 1 at {over:?}");
    }
}
