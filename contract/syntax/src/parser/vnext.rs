//! Contract vNext parser extensions (LLP 1218.000).
//!
//! Keeps `parser.rs` well under the 1,500-line source cap while implementing:
//! - Typed `action(T...)`, postfix `T?` + `T??` refusal, inline `where` refinements,
//!   and shorthand `enum Sort = *"a" | "b"`.
//! - `??`, `?.`, `.find`/`.some`/`.every`, `is Ok|Failed|Pending|Idle`, and `?` holes.
//! - Parenthesized `tag(pos?, attrs...)`, whitespace-invariant `{ ... }` Option B
//!   child/control blocks, slashdash `/-`, physical units (`px`/`%`/`ms`/`s`/`deg`),
//!   `let` in `view` and multi-line `fn`, `for ... empty`, `empty` view node,
//!   HTML aliases (`a`/`img`/`div`), `@section` slots, and `with style(...)`.
//! - Inline component headers, prop defaults, call-site shorthand, directional
//!   `in`/`event`/`out`, local `fragment`s, upward `chrome`, and relational `query`.
//! - Top-level grouped `use { ... }`, `style ... with` / parameterized `style` /
//!   `&:hover` / `@media`, `api` groups, `assert ===`, `preview`, and `app uses [...]`.

use super::*;
use crate::ast::vnext::{
    EnumVocab, OutcomeVariant, RefinementKind, RefinementTarget, ScalarRefinement, STYLE_LIST_ATTR,
};

/// Format a float cleanly without trailing `.0` for CSS unit strings (`14px`, `1.5rem`).
pub(super) fn format_unit_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        n.to_string()
    }
}

/// Tags whose first parenthesized positional slot is their content (`text`, `button`, `a`/`link`, `img`/`image`, `h1`..`h6`).
fn has_positional_slot(tag: &str) -> bool {
    matches!(
        tag,
        "text"
            | "button"
            | "link"
            | "a"
            | "image"
            | "img"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
    )
}

/// Normalize HTML core tag aliases (`a` -> `link`, `img` -> `image`, `div` -> `view`).
pub(super) fn canonical_html_tag(word: String) -> String {
    match word.as_str() {
        "a" => "link".into(),
        "img" => "image".into(),
        "div" => "view".into(),
        _ => word,
    }
}

impl Parser<'_> {
    /// Whether the next token is the slashdash `/-` prefix (`LLP 1223.000` D1/D3).
    pub(super) fn at_slashdash(&self) -> bool {
        self.at_punct("/-")
    }

    /// Consume a slashdash `/-` and parse-and-discard the following view node (including children),
    /// isolating all side-table writes so disabled holes/diagnostics never leak (`LLP 1223.000` D3).
    #[inline(never)]
    pub(super) fn skip_slashdash_node(&mut self, _in_braces: bool) -> R<()> {
        let sm = self.mark();
        self.next(); // `/-`
        let res = self.discarding(|p| {
            let mut discarded = Vec::new();
            p.node(&mut discarded)?;
            Ok(())
        });
        self.finish(sm, crate::cst::SyntaxKind::SlashdashItem);
        res
    }

    /// Parse `?` typed hole in view position (separate stack frame from `node_inner`).
    #[inline(never)]
    pub(super) fn node_hole(&mut self, out: &mut Vec<Node>) -> R<()> {
        let span = self.next().span;
        self.names.vnext_mut().holes.push(span);
        self.newline()?;
        out.push(Node::Hole(span));
        Ok(())
    }

    /// Parse `empty` view node (separate stack frame from `node_inner`).
    #[inline(never)]
    pub(super) fn node_empty(&mut self, span: Span, out: &mut Vec<Node>) -> R<()> {
        self.next();
        self.newline()?;
        out.push(Node::Empty(span));
        Ok(())
    }

    /// Parse `let name = expr` inside an indented view block (separate stack frame from `view_rest`).
    #[inline(never)]
    pub(super) fn view_rest_let(&mut self, out: &mut Vec<Node>) -> R<()> {
        if self.view_depth >= 256 {
            return self.err("syntax-view-depth", "views nest more than 256 sites deep");
        }
        self.view_depth += 1;
        let res = (|| {
            let (name, value, span) = self.parse_view_let_header(false)?;
            let body = self.view_rest()?;
            out.push(Node::Let {
                name,
                value,
                body,
                span,
            });
            Ok(())
        })();
        self.view_depth -= 1;
        res
    }

    /// Parse `action(T1, T2)` or `action()` (`Some(...)`) vs legacy bare `action` (`None`).
    pub(super) fn parse_action_type(&mut self, span: Span) -> R<TypeExpr> {
        if !self.eat_punct("(") {
            return Ok(TypeExpr::Action(None, span));
        }
        let mut params = Vec::new();
        while !self.at_punct(")") {
            // Optional parameter name label: `action(handle: string)` or `action(string)`.
            if matches!(self.peek_kind(), TokenKind::Ident(_))
                && matches!(self.peek2(), TokenKind::Punct(":"))
            {
                self.next();
                self.next();
            }
            params.push(self.type_expr()?);
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        Ok(TypeExpr::Action(Some(params), span))
    }

    /// Apply postfix `?` optional sugar to `ty`, refusing nested `T??` (`syntax-nested-optional`).
    pub(super) fn apply_optional_suffix(&mut self, mut ty: TypeExpr, span: Span) -> R<TypeExpr> {
        let m = self.tokens[..self.pos]
            .iter()
            .rev()
            .find_map(|t| t.raw_idx.map(super::blocks::CstMark));
        loop {
            if self.at_punct("??") {
                return Err(SyntaxError {
                    id: "syntax-nested-optional",
                    message: "nested optional `T??` is refused to prevent silent collapse of `none`; write `option<option<T>>` explicitly when two layers of absence are intended".into(),
                    span: self.peek().span,
                });
            }
            if !self.eat_punct("?") {
                break;
            }
            if matches!(ty, TypeExpr::Option(..)) {
                return Err(SyntaxError {
                    id: "syntax-nested-optional",
                    message: "nested optional `T??` is refused to prevent silent collapse of `none`; write `option<option<T>>` explicitly when two layers of absence are intended".into(),
                    span: self.tokens[self.pos - 1].span,
                });
            }
            ty = TypeExpr::Option(Box::new(ty), span);
            self.finish(m, crate::cst::SyntaxKind::OptionalType);
        }
        Ok(ty)
    }

    /// Parse an optional inline bounded scalar refinement: `where lo..hi` or `where !isEmpty`.
    pub(super) fn parse_optional_refinement(
        &mut self,
        target: RefinementTarget,
    ) -> R<Option<ScalarRefinement>> {
        if !self.at_ident("where") {
            return Ok(None);
        }
        let span = self.next().span;
        let kind = if self.eat_punct("!") {
            self.expect_word("isEmpty")?;
            RefinementKind::NonEmpty
        } else {
            let min = self.parse_signed_number()?;
            self.expect_punct("..")?;
            let max = self.parse_signed_number()?;
            if min > max {
                return Err(SyntaxError {
                    id: "syntax-refinement-range",
                    message: format!(
                        "range refinement `{min}..{max}` has lower bound greater than upper bound"
                    ),
                    span,
                });
            }
            RefinementKind::Range { min, max }
        };
        let refinement = ScalarRefinement { target, kind, span };
        self.names.vnext_mut().refinements.push(refinement.clone());
        Ok(Some(refinement))
    }

    fn parse_signed_number(&mut self) -> R<f64> {
        let neg = self.eat_punct("-");
        match self.peek_kind().clone() {
            TokenKind::Number(n) => {
                self.next();
                Ok(if neg { -n } else { n })
            }
            other => self.err(
                "syntax-expected",
                format!(
                    "expected a numeric bound in `where`, found {}",
                    describe(&other)
                ),
            ),
        }
    }

    /// Parse shorthand string-vocabulary enum `enum Sort = *"featured" | "price-asc" | ...`.
    /// Called when `=` follows `enum Name`.
    pub(super) fn parse_enum_vocab(&mut self, name: String, span: Span) -> R<()> {
        self.expect_punct("=")?;
        let mut values = Vec::new();
        let mut default = None;
        loop {
            let is_default = self.eat_punct("*");
            let tok = self.next();
            let TokenKind::Str(val) = tok.kind else {
                return Err(SyntaxError {
                    id: "syntax-enum",
                    message: "shorthand `enum` members must be quoted strings (e.g. `enum Sort = *\"featured\" | \"price-asc\"`)".into(),
                    span: tok.span,
                });
            };
            if values.contains(&val) {
                return Err(SyntaxError {
                    id: "syntax-enum",
                    message: format!("duplicate enum member `{val}`"),
                    span: tok.span,
                });
            }
            if is_default {
                if default.is_some() {
                    return Err(SyntaxError {
                        id: "syntax-enum",
                        message: "a shorthand `enum` may mark at most one `*` default member"
                            .into(),
                        span: tok.span,
                    });
                }
                default = Some(val.clone());
            }
            values.push(val);
            if !self.eat_punct("|") {
                break;
            }
        }
        self.newline()?;
        self.names.vnext_mut().enum_vocabs.insert(
            name,
            EnumVocab {
                values,
                default,
                span,
            },
        );
        Ok(())
    }

    /// Lower `lhs ?? rhs` to `match lhs { case some(__opt_N) => __opt_N, case none => rhs }`.
    pub(super) fn build_nullish_coalesce(&mut self, lhs: Expr, rhs: Expr, span: Span) -> Expr {
        let var = self.fresh_opt_var();
        Expr::Match {
            subject: Box::new(lhs),
            var: var.clone(),
            some: Box::new(Expr::Ident(var, span)),
            none: Box::new(rhs),
            span,
        }
    }

    /// Lower `lhs?.field` to `match lhs { case some(__opt_N) => some(__opt_N.field), case none => none }`.
    /// When `lhs` is already a `?.` chain returning `option<T>`, flattens into one `option` layer.
    pub(super) fn build_optional_member(&mut self, lhs: Expr, field: String, span: Span) -> Expr {
        fn chain_into(p: &mut Parser<'_>, expr: Expr, field: String, span: Span) -> Expr {
            match expr {
                Expr::Match {
                    subject,
                    var,
                    some,
                    none,
                    span: mspan,
                } if var.starts_with("__opt_") && matches!(*none, Expr::None(_)) => {
                    let inner = match *some {
                        Expr::Some(inner_val, _) => {
                            Expr::Some(Box::new(Expr::Member(inner_val, field, span)), span)
                        }
                        other => chain_into(p, other, field, span),
                    };
                    Expr::Match {
                        subject,
                        var,
                        some: Box::new(inner),
                        none,
                        span: mspan,
                    }
                }
                other => {
                    let var = p.fresh_opt_var();
                    Expr::Match {
                        subject: Box::new(other),
                        var: var.clone(),
                        some: Box::new(Expr::Some(
                            Box::new(Expr::Member(Box::new(Expr::Ident(var, span)), field, span)),
                            span,
                        )),
                        none: Box::new(Expr::None(span)),
                        span,
                    }
                }
            }
        }
        chain_into(self, lhs, field, span)
    }

    /// Lower `.find(pred)`, `.some(pred)`, `.every(pred)`, `.isSome()`, `.isNone()`,
    /// `.prepend(x[, cap])`, `.append(x)`, and `.toggle(x[, cap])` directly onto bounded Plan stdlib calls.
    pub(super) fn try_vnext_collection_method(
        &mut self,
        recv: Expr,
        field: &str,
        span: Span,
    ) -> R<Option<Expr>> {
        if !matches!(
            field,
            "find" | "some" | "every" | "isSome" | "isNone" | "prepend" | "append" | "toggle"
        ) {
            return Ok(None);
        }
        self.next(); // `(`
        let args = self.call_args()?;
        if matches!(field, "isSome" | "isNone") {
            if !args.is_empty() {
                return Err(SyntaxError {
                    id: "syntax-expected",
                    message: format!("`.{field}()` takes no arguments"),
                    span,
                });
            }
            let var = self.fresh_opt_var();
            let is_some = field == "isSome";
            return Ok(Some(Expr::Match {
                subject: Box::new(recv),
                var,
                some: Box::new(Expr::Bool(is_some, span)),
                none: Box::new(Expr::Bool(!is_some, span)),
                span,
            }));
        }
        if matches!(field, "prepend" | "append" | "toggle") {
            let max_args = if field == "append" { 1 } else { 2 };
            if args.is_empty() || args.len() > max_args {
                return Err(SyntaxError {
                    id: "syntax-expected",
                    message: if field == "append" {
                        "`.append(item)` takes exactly one argument".into()
                    } else {
                        format!("`.{field}(item[, cap])` takes 1 or 2 arguments")
                    },
                    span,
                });
            }
            let mut it = args.into_iter();
            let item = it.next().unwrap();
            let cap = it.next();
            if let Some(ref c) = cap {
                let valid = matches!(c, Expr::Number(n, _) if n.is_finite() && *n >= 1.0 && n.fract() == 0.0);
                if !valid {
                    return Err(SyntaxError {
                        id: "syntax-expected",
                        message: format!(
                            "`.{field}(item, cap)` requires `cap` to be a positive integer literal"
                        ),
                        span: c.span(),
                    });
                }
            }
            let body = match field {
                "prepend" => Expr::Call(
                    "concat".into(),
                    vec![Expr::List(vec![item], span), recv],
                    span,
                ),
                "append" => Expr::Call(
                    "concat".into(),
                    vec![recv, Expr::List(vec![item], span)],
                    span,
                ),
                "toggle" => {
                    let tl = self.fresh_opt_var();
                    let tv = self.fresh_opt_var();
                    let ti = self.fresh_opt_var();
                    let tl_ref = || Expr::Ident(tl.clone(), span);
                    let tv_ref = || Expr::Ident(tv.clone(), span);
                    let ti_ref = Expr::Ident(ti.clone(), span);
                    let cond = Expr::Call("includes".into(), vec![tl_ref(), tv_ref()], span);
                    let pred = Expr::Arrow {
                        params: vec![ti],
                        body: Box::new(Expr::Binary(
                            BinOp::Ne,
                            Box::new(ti_ref),
                            Box::new(tv_ref()),
                            span,
                        )),
                        span,
                    };
                    let removed = Expr::Call("filter".into(), vec![tl_ref(), pred], span);
                    let added = Expr::Call(
                        "concat".into(),
                        vec![Expr::List(vec![tv_ref()], span), tl_ref()],
                        span,
                    );
                    let branch =
                        Expr::Ternary(Box::new(cond), Box::new(removed), Box::new(added), span);
                    Expr::Let {
                        name: tl,
                        value: Box::new(recv),
                        body: Box::new(Expr::Let {
                            name: tv,
                            value: Box::new(item),
                            body: Box::new(branch),
                            span,
                        }),
                        span,
                    }
                }
                _ => unreachable!(),
            };
            let lowered = match cap {
                Some(cap_expr) => Expr::Call(
                    "slice".into(),
                    vec![body, Expr::Number(0.0, span), cap_expr],
                    span,
                ),
                None => body,
            };
            return Ok(Some(lowered));
        }
        if args.len() != 1 {
            return Err(SyntaxError {
                id: "syntax-expected",
                message: format!("`.{field}(pred)` takes exactly one predicate callback"),
                span,
            });
        }
        let pred = args.into_iter().next().unwrap();
        let lowered = match field {
            "find" => Expr::Call(
                "first".into(),
                vec![Expr::Call("filter".into(), vec![recv, pred], span)],
                span,
            ),
            "some" => Expr::Call(
                "includes".into(),
                vec![
                    Expr::Call("map".into(), vec![recv, pred], span),
                    Expr::Bool(true, span),
                ],
                span,
            ),
            "every" => Expr::Unary(
                UnOp::Not,
                Box::new(Expr::Call(
                    "includes".into(),
                    vec![
                        Expr::Call("map".into(), vec![recv, pred], span),
                        Expr::Bool(false, span),
                    ],
                    span,
                )),
                span,
            ),
            _ => unreachable!(),
        };
        Ok(Some(lowered))
    }

    /// Parse `expr is Ok | Failed | Pending | Idle` (outcome state test).
    pub(super) fn try_outcome_is(&mut self, lhs: Expr) -> R<Option<Expr>> {
        if !self.at_ident("is") {
            return Ok(None);
        }
        let is_span = self.peek().span;
        let variant = match self.peek2() {
            TokenKind::Ident(w) => match OutcomeVariant::from_name(w) {
                Some(v) => v,
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        self.next(); // `is`
        let vspan = self.next().span; // variant
        let span = Span {
            end_col: vspan.end_col,
            ..is_span
        };
        Ok(Some(Expr::OutcomeIs {
            subject: Box::new(lhs),
            variant,
            span,
        }))
    }

    /// Parse a dev-only typed hole `?` in expression position (`LLP 1218.000` D5, `1223.001` D1).
    pub(super) fn parse_typed_hole(&mut self, span: Span) -> Expr {
        self.names.vnext_mut().holes.push(span);
        Expr::Hole(span)
    }

    /// Whether the next token is a `%` unit directly touching a numeric `left`
    /// with no remainder operand following (so `50%` is a CSS percentage, not `50 % rhs`).
    pub(super) fn at_percent_unit(&self, left: &Expr) -> bool {
        let at = match left {
            Expr::Number(_, at) => *at,
            Expr::Unary(UnOp::Neg, inner, _) => match inner.as_ref() {
                Expr::Number(_, at) => *at,
                _ => return false,
            },
            _ => return false,
        };
        let next = self.peek();
        if next.kind != TokenKind::Punct("%")
            || next.span.line != at.line
            || next.span.col != at.end_col
        {
            return false;
        }
        let after = self.tokens.get(self.pos + 1).map(|t| &t.kind);
        let after2 = self.tokens.get(self.pos + 2).map(|t| &t.kind);
        match (after, after2) {
            (
                None
                | Some(
                    TokenKind::Newline
                    | TokenKind::Indent
                    | TokenKind::Dedent
                    | TokenKind::Eof
                    | TokenKind::Punct("," | ")" | "]" | "}" | ";" | "{"),
                ),
                _,
            ) => true,
            (Some(TokenKind::Ident(_)), Some(TokenKind::Punct("="))) => true,
            (Some(TokenKind::Ident(k)), Some(TokenKind::Punct("."))) => {
                names::PLATFORM_KEYS.contains(&k.as_str())
            }
            _ => false,
        }
    }

    /// Consume an optional physical unit suffix (`px`, `%`, `ms`, `s`, `deg`, `rem`, `em`, `vh`, `vw`)
    /// directly touching a numeric literal in CSS attribute / `style` position.
    pub(super) fn apply_physical_unit(&mut self, value: Expr) -> R<Expr> {
        let Expr::Number(n, at) = value else {
            return Ok(value);
        };
        if self.at_percent_unit(&value) {
            let u_span = self.next().span;
            let span = Span {
                end_col: u_span.end_col,
                ..at
            };
            return Ok(Expr::Str(format!("{}%", format_unit_number(n)), span));
        }
        let next = self.peek();
        if next.span.line != at.line || next.span.col != at.end_col {
            return Ok(value);
        }
        match &next.kind {
            TokenKind::Ident(unit) if crate::cst::is_known_unit(unit) => {
                let unit = unit.clone();
                let u_span = self.next().span;
                let span = Span {
                    end_col: u_span.end_col,
                    ..at
                };
                Ok(Expr::Str(format!("{}{unit}", format_unit_number(n)), span))
            }
            _ => Ok(value),
        }
    }

    /// Parse a duration expression in `after(...)` / `every(...)`, converting `300ms` -> `300`,
    /// `2s` -> `2000`, and refusing non-time units like `300px` with `syntax-unit-mismatch`.
    pub(super) fn parse_duration_expr(&mut self) -> R<Expr> {
        if let TokenKind::Unit(n, unit) = self.peek_kind().clone() {
            let span = self.next().span;
            return match unit {
                "ms" => Ok(Expr::Number(n, span)),
                "s" => Ok(Expr::Number(n * 1000.0, span)),
                bad => Err(SyntaxError {
                    id: "syntax-unit-mismatch",
                    message: format!(
                        "timer duration expected milliseconds (`ms`) or seconds (`s`), not `{bad}`"
                    ),
                    span,
                }),
            };
        }
        let e = self.expr()?;
        let Expr::Number(_n, at) = e else {
            return Ok(e);
        };
        let next = self.peek();
        if next.span.line != at.line || next.span.col != at.end_col {
            return Ok(e);
        }
        match &next.kind {
            TokenKind::Punct("%") => Err(SyntaxError {
                id: "syntax-unit-mismatch",
                message: "timer duration expected milliseconds (`ms`) or seconds (`s`), not `%`"
                    .into(),
                span: Span {
                    end_col: next.span.end_col,
                    ..at
                },
            }),
            _ => Ok(e),
        }
    }

    /// Parse parenthesized element arguments `tag(pos?, k=v, shorthand, /- disabled, ...)`.
    pub(super) fn parse_paren_element_args(
        &mut self,
        tag: &str,
        positional: &mut Vec<Expr>,
        attrs: &mut Vec<Attr>,
    ) -> R<()> {
        let pm = self.mark();
        self.expect_punct("(")?;
        let mut first = true;
        while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
            if self.at_slashdash() {
                let sm = self.mark();
                self.next(); // `/-`
                let _ = self.discarding(|p| {
                    let mut dp = Vec::new();
                    let mut da = Vec::new();
                    p.parse_one_paren_arg(tag, first, &mut dp, &mut da)
                })?;
                self.finish(sm, crate::cst::SyntaxKind::SlashdashItem);
                first = false;
                if !self.eat_punct(",") {
                    break;
                }
                continue;
            }
            self.parse_one_paren_arg(tag, first, positional, attrs)?;
            first = false;
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        self.finish(pm, crate::cst::SyntaxKind::ParenArgs);
        Ok(())
    }

    fn parse_one_paren_arg(
        &mut self,
        tag: &str,
        first: bool,
        positional: &mut Vec<Expr>,
        attrs: &mut Vec<Attr>,
    ) -> R<()> {
        let am = self.mark();
        let disabled = false;

        let platform = self.platform_attr_ahead();
        if let (true, _, _) | (_, TokenKind::Ident(_), TokenKind::Punct("=")) =
            (platform, self.peek_kind().clone(), self.peek2().clone())
        {
            let (raw_name, aspan) = if platform {
                self.platform_attr_name()
            } else {
                let TokenKind::Ident(name) = self.peek_kind().clone() else {
                    unreachable!()
                };
                let aspan = self.next().span;
                self.next(); // `=`
                (name, aspan)
            };
            let value = self.attr_value()?;
            let value = self.apply_physical_unit(value)?;
            self.unquoted_unit(&raw_name, &value)?;
            let name =
                if raw_name == "style" && !matches!(value, Expr::Str(..) | Expr::Template(..)) {
                    STYLE_LIST_ATTR.to_string()
                } else {
                    raw_name
                };
            self.record_extent(aspan);
            if !disabled {
                if attrs.iter().any(|a| a.name == name) {
                    return Err(SyntaxError {
                        id: "syntax-duplicate-attr",
                        message: format!("attribute `{name}` appears twice on the same element"),
                        span: aspan,
                    });
                }
                attrs.push(Attr {
                    name,
                    value,
                    span: aspan,
                    written: true,
                });
            }
        } else if first && has_positional_slot(tag) {
            let value = self.expr()?;
            if !disabled {
                positional.push(value);
            }
        } else if matches!(self.peek_kind(), TokenKind::Ident(n) if n == "autofocus")
            && matches!(self.peek2(), TokenKind::Punct("," | ")"))
        {
            let aspan = self.next().span;
            if !disabled {
                attrs.push(Attr {
                    name: "autofocus".into(),
                    value: Expr::Bool(true, aspan),
                    span: aspan,
                    written: true,
                });
            }
        } else if matches!(self.peek_kind(), TokenKind::Ident(_))
            && matches!(self.peek2(), TokenKind::Punct("," | ")"))
        {
            // Prop/attribute shorthand: `button(press=save, testId)` => `testId=testId`.
            let TokenKind::Ident(name) = self.next().kind else {
                unreachable!()
            };
            let aspan = self.tokens[self.pos - 1].span;
            if !disabled {
                if matches!(name.as_str(), "document" | "switch" | "multiple")
                    && matches!(tag, "scroll" | "input")
                {
                    positional.push(Expr::Ident(name, aspan));
                } else {
                    if attrs.iter().any(|a| a.name == name) {
                        return Err(SyntaxError {
                            id: "syntax-duplicate-attr",
                            message: format!(
                                "attribute `{name}` appears twice on the same element"
                            ),
                            span: aspan,
                        });
                    }
                    attrs.push(Attr {
                        name: name.clone(),
                        value: Expr::Ident(name, aspan),
                        span: aspan,
                        written: true,
                    });
                }
            }
        } else {
            let value = self.expr()?;
            if !disabled {
                positional.push(value);
            }
        }
        self.finish(am, crate::cst::SyntaxKind::Attr);
        Ok(())
    }

    /// Wrap `for x in xs key=k ... empty ...` into `if xs.length == 0 { empty } else { for ... }`.
    pub(super) fn wrap_for_empty(
        &self,
        list: Expr,
        each_node: Node,
        empty_body: Vec<Node>,
        span: Span,
    ) -> Node {
        Node::When {
            tag: 0,
            cond: Expr::Binary(
                BinOp::Eq,
                Box::new(Expr::Call("length".into(), vec![list], span)),
                Box::new(Expr::Number(0.0, span)),
                span,
            ),
            then: empty_body,
            otherwise: vec![each_node],
            span,
        }
    }

    /// Parse `let name = expr` inside a view block.
    pub(super) fn parse_view_let_header(&mut self, in_braces: bool) -> R<(String, Expr, Span)> {
        self.next(); // `let`
        let (name, span) = self.ident()?;
        self.expect_punct("=")?;
        let val = self.expr()?;
        if in_braces {
            self.eat_punct(";");
        } else {
            self.newline()?;
        }
        Ok((name, val, span))
    }

    /// Parse `@section` (`@header`, `@sticky`, `@grid(columns=2, ...)`, `@rows`,
    /// `@loading [when cond]`, `@error [when cond]`, `@empty`, or custom `@name`).
    pub(super) fn node_section(&mut self, in_braces: bool, out: &mut Vec<Node>) -> R<()> {
        let at_span = self.expect_punct("@")?;
        let (sec_name, name_span) = self.ident()?;
        let span = Span {
            end_col: name_span.end_col,
            ..at_span
        };
        let mut attrs = Vec::new();
        if self.at_punct("(") {
            let mut dummy_pos = Vec::new();
            self.parse_paren_element_args(&sec_name, &mut dummy_pos, &mut attrs)?;
        }
        let when = if self.at_ident("when") {
            self.next();
            Some(self.expr()?)
        } else {
            None
        };
        // Inline `for` directly after `@rows` or `@grid(...)`:
        // `@grid(columns=2) for p in items key=p.id:`
        let _ = in_braces;
        let body = if self.at_ident("for") {
            let mut inner = Vec::new();
            let fspan = self.peek().span;
            self.node_for(fspan, &mut inner)?;
            inner
        } else if self.at_punct("{") {
            return self.err(
                "syntax-legacy-brace-block",
                "braced `{ ... }` sections were retired in Contract Slate v1 (LLP 1248): use a trailing `:` and an indented body",
            );
        } else {
            self.eat_block_colon_newline()?;
            let body = self.view_block()?;
            if body.is_empty() && attrs.is_empty() && when.is_none() {
                // Slot placeholder `@header` inside a component definition!
                out.push(Node::Slot {
                    name: Some(sec_name),
                    span,
                });
                return Ok(());
            }
            body
        };
        out.push(Node::Section {
            name: sec_name,
            attrs,
            when,
            body,
            span,
        });
        Ok(())
    }

    /// Parse lexical default frame `with style(color="#FFFFFF", color-scheme="dark"):`.
    pub(super) fn node_with_style(&mut self, _in_braces: bool, out: &mut Vec<Node>) -> R<()> {
        let span = self.expect_word("with")?;
        self.expect_word("style")?;
        let mut positional = Vec::new();
        let mut attrs = Vec::new();
        self.parse_paren_element_args("view", &mut positional, &mut attrs)?;
        if self.at_punct("{") {
            return self.err(
                "syntax-legacy-brace-block",
                "braced `with style(...) { ... }` was retired in Contract Slate v1 (LLP 1248): write `with style(...):` with an indented body",
            );
        }
        self.eat_block_colon_newline()?;
        let body = self.view_block()?;
        out.push(Node::WithStyle { attrs, body, span });
        Ok(())
    }

    /// Shared element finalization (`a`/`img`/`div` alias, `button`/`link` content slot, heading lowering).
    #[inline(never)]
    pub(super) fn finalize_element(
        &mut self,
        word: String,
        paren_touching: bool,
        span: Span,
        mut positional: Vec<Expr>,
        mut attrs: Vec<Attr>,
        children: &mut Vec<Node>,
        out: &mut Vec<Node>,
    ) -> R<()> {
        let word = if word == "a"
            && !paren_touching
            && positional.is_empty()
            && attrs.is_empty()
            && children.is_empty()
        {
            word
        } else {
            canonical_html_tag(word)
        };
        if matches!(word.as_str(), "button" | "link") && positional.len() == 1 {
            if self.view_depth >= 256 {
                return self.err("syntax-view-depth", "views nest more than 256 sites deep");
            }
            children.insert(
                0,
                Node::Element {
                    tag: "text".into(),
                    positional: vec![positional.remove(0)],
                    attrs: Vec::new(),
                    children: Vec::new(),
                    span,
                    instance: 0,
                },
            );
        }
        let tag = super::view::heading_tag(word, span, &mut attrs)?;
        self.record_extent(span);
        out.push(Node::Element {
            tag,
            positional,
            attrs,
            children: std::mem::take(children),
            span,
            instance: 0,
        });
        Ok(())
    }

    /// Parse call-site arguments for `Component(a=1, testId, ...)` supporting shorthand `testId`.
    pub(super) fn parse_component_call_args(&mut self) -> R<Vec<Attr>> {
        let mut out = Vec::new();
        while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
            let disabled = if self.at_slashdash() {
                self.next();
                self.next();
                true
            } else {
                false
            };
            let (name, span) = self.field_name()?;
            let value = if self.eat_punct("=") {
                let v = self.expr()?;
                self.apply_physical_unit(v)?
            } else {
                // Prop shorthand: `ProductCard(card, testId, open)` => `card=card, ...`
                Expr::Ident(name.clone(), span)
            };
            if !disabled {
                out.push(Attr {
                    name,
                    value,
                    span,
                    written: true,
                });
            }
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        Ok(out)
    }

    /// Parse optional inline component header parameters:
    /// `component Price(price: string, compare: string = "", onOpen: action(string))`
    pub(super) fn parse_component_inline_params(&mut self, comp_name: &str) -> R<Vec<Param>> {
        if !self.eat_punct("(") {
            return Ok(Vec::new());
        }
        let mut props = Vec::new();
        while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
            // Optional `@slot?: view` named slot declaration inside inline header.
            if self.eat_punct("@") {
                let (slot_name, _) = self.ident()?;
                self.eat_punct("?");
                if self.eat_punct(":") {
                    let _ = self.ident()?;
                }
                self.names
                    .vnext_mut()
                    .named_slots
                    .entry(comp_name.to_string())
                    .or_default()
                    .push(slot_name);
                if !self.eat_punct(",") {
                    break;
                }
                continue;
            }
            let (pname, pspan) = self.ident()?;
            self.expect_punct(":")?;
            let ty = self.type_expr()?;
            self.parse_optional_refinement(RefinementTarget::Prop {
                component: comp_name.to_string(),
                prop: pname.clone(),
            })?;
            if self.eat_punct("=") {
                let default_expr = self.expr()?;
                self.names
                    .vnext_mut()
                    .prop_defaults
                    .insert((comp_name.to_string(), pname.clone()), default_expr);
            }
            props.push(Param {
                name: pname,
                ty: Some(ty),
                span: pspan,
            });
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        Ok(props)
    }

    /// Parse directional `in`, `event`, or `out` component member (`LLP 1218.000` D1).
    pub(super) fn parse_directional_member(&mut self, c: &mut Component, kw: &str) -> R<()> {
        let span = self.next().span;
        if kw == "in-out" {
            return Err(SyntaxError {
                id: "syntax-no-two-way-binding",
                message: "`in-out` two-way bindings violate single-owner state (`P12`): declare `in` prop plus an `event` callback instead".into(),
                span,
            });
        }
        match kw {
            "in" => {
                let (pname, pspan) = self.ident()?;
                self.expect_punct(":")?;
                let ty = self.type_expr()?;
                self.parse_optional_refinement(RefinementTarget::Prop {
                    component: c.name.clone(),
                    prop: pname.clone(),
                })?;
                if self.eat_punct("=") {
                    let def = self.expr()?;
                    self.names
                        .vnext_mut()
                        .prop_defaults
                        .insert((c.name.clone(), pname.clone()), def);
                }
                self.item_end()?;
                c.props.push(Param {
                    name: pname,
                    ty: Some(ty),
                    span: pspan,
                });
            }
            "event" => {
                let (ename, espan) = self.ident()?;
                self.expect_punct("(")?;
                let mut param_tys = Vec::new();
                while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
                    if matches!(self.peek_kind(), TokenKind::Ident(_))
                        && matches!(self.peek2(), TokenKind::Punct(":"))
                    {
                        self.next();
                        self.next();
                    }
                    param_tys.push(self.type_expr()?);
                    if !self.eat_punct(",") {
                        break;
                    }
                }
                self.expect_punct(")")?;
                self.item_end()?;
                c.props.push(Param {
                    name: ename,
                    ty: Some(TypeExpr::Action(Some(param_tys), espan)),
                    span: espan,
                });
            }
            "out" => {
                return Err(SyntaxError {
                    id: "syntax-no-out-member",
                    message: "`out` has been retired (`LLP 1223.001` D5): use `derive` for internal computed values, or an `event` / `action(...)` callback prop to notify a parent".into(),
                    span,
                });
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
