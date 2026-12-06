//! Contract vNext syntax parsing (`LLP 1216.000` D1, D3, D5, F1, F4):
//! - Option A′ parenthesized element calls `tag(pos, k=v, shorthand)` + `link("Text", ...)`
//! - Inline component header parameters with defaults `component C(a: T = def)`
//! - Multi-line grouped `use { A, B as C } from "..."` and namespace `use "..." as Alias`
//! - Unified brace-free `match` (`Pattern [| Pattern] [if guard] => expr | block`)
//! - `if let x = opt` in statements and views, and explicit `empty` view node
//! - Optional chaining `?.` and nullish coalescing `??`

use super::*;

/// Tags whose `P15` table row admits positional content in slot 0 inside `tag(...)`.
const POSITIONAL_SLOT_TAGS: &[&str] = &[
    "text", "h1", "h2", "h3", "h4", "h5", "h6", "button", "link", "image", "icon", "label",
    "option", "scroll", "svg", "input", "video", "audio",
];

impl Parser<'_> {
    /// Allocate a parser-local unique synthetic binding name for desugared constructs.
    pub(super) fn fresh(&mut self, prefix: &str) -> String {
        let id = self.synth;
        self.synth += 1;
        format!("__{prefix}_{id}")
    }

    /// Whether the next token is `(` directly touching `tag_span` (Option A′ call syntax).
    pub(super) fn at_paren_element_call(&self, tag_span: Span) -> bool {
        self.at_punct("(")
            && self.peek().span.line == tag_span.line
            && self.peek().span.col == tag_span.end_col
    }

    /// Parse `tag(pos, k=v, shorthand, ios.k=v,)` after `word` has been consumed and `(` is next.
    pub(super) fn parse_paren_element_args(
        &mut self,
        word: &str,
        tag_span: Span,
        positional: &mut Vec<Expr>,
        attrs: &mut Vec<Attr>,
    ) -> R<()> {
        self.expect_punct("(")?;
        self.bracket_depth += 1;
        let res = self.parse_paren_element_args_inner(word, tag_span, positional, attrs);
        self.bracket_depth = self.bracket_depth.saturating_sub(1);
        res
    }

    fn parse_paren_element_args_inner(
        &mut self,
        word: &str,
        tag_span: Span,
        positional: &mut Vec<Expr>,
        attrs: &mut Vec<Attr>,
    ) -> R<()> {
        let mut index = 0usize;
        let allows_positional = POSITIONAL_SLOT_TAGS.contains(&word);
        while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
            let platform = self.platform_attr_ahead();
            if platform
                || (matches!(self.peek_kind(), TokenKind::Ident(_))
                    && matches!(self.peek2(), TokenKind::Punct("=")))
            {
                let (name, aspan) = if platform {
                    self.platform_attr_name()
                } else {
                    let TokenKind::Ident(name) = self.peek_kind().clone() else {
                        unreachable!()
                    };
                    let aspan = self.next().span;
                    self.next();
                    (name, aspan)
                };
                self.unquoted_percent(&name)?;
                let start = self.pos;
                let value = self.attr_value().map_err(|error| {
                    self.view_write_error(error, Some((word, tag_span)), start, attrs.is_empty())
                })?;
                self.unquoted_unit(&name, &value)?;
                self.record_extent(aspan);
                if attrs.iter().any(|a: &Attr| a.name == name) {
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
            } else if index == 0
                && allows_positional
                && !(matches!(self.peek_kind(), TokenKind::Ident(n) if n == "autofocus")
                    && matches!(self.peek2(), TokenKind::Punct("," | ")")))
            {
                let start = self.pos;
                let value = self.expr().map_err(|error| {
                    self.view_write_error(
                        error,
                        Some((word, tag_span)),
                        start,
                        positional.is_empty(),
                    )
                })?;
                positional.push(value);
            } else if matches!(self.peek_kind(), TokenKind::Ident(_))
                && matches!(self.peek2(), TokenKind::Punct("," | ")"))
            {
                let start = self.pos;
                let (name, aspan) = self.ident()?;
                if name == "autofocus" {
                    return Err(SyntaxError {
                        id: "syntax-boolean-flag",
                        message:
                            "boolean flags inside `(...)` take an explicit value: write `autofocus=true`"
                                .into(),
                        span: aspan,
                    });
                }
                if attrs.iter().any(|a: &Attr| a.name == name) {
                    return Err(SyntaxError {
                        id: "syntax-duplicate-attr",
                        message: format!("attribute `{name}` appears twice on the same element"),
                        span: aspan,
                    });
                }
                let mut value = Expr::Ident(name.clone(), aspan);
                self.record_expression(start, &mut value);
                self.record_extent(aspan);
                attrs.push(Attr {
                    name,
                    value,
                    span: aspan,
                    written: true,
                });
            } else {
                let start = self.pos;
                let value = self.expr().map_err(|error| {
                    self.view_write_error(
                        error,
                        Some((word, tag_span)),
                        start,
                        positional.is_empty(),
                    )
                })?;
                positional.push(value);
            }
            index += 1;
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        Ok(())
    }

    /// Parse optional inline component header parameters `(a: T, b: U = default,)` (`LLP 1216.000` D1/D3).
    pub(super) fn parse_component_header_params(&mut self) -> R<Vec<Param>> {
        if !self.eat_punct("(") {
            return Ok(Vec::new());
        }
        self.bracket_depth += 1;
        let res = (|| {
            let mut params: Vec<Param> = Vec::new();
            while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
                let (name, span) = self.ident()?;
                if let Some(first) = params.iter().find(|p| p.name == name) {
                    return duplicate("prop", &name, span, first.span);
                }
                self.expect_punct(":")?;
                let ty = self.type_expr()?;
                let default = if self.eat_punct("=") {
                    Some(self.expr()?)
                } else {
                    None
                };
                params.push(Param {
                    name,
                    ty: Some(ty),
                    default,
                    span,
                });
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
            Ok(params)
        })();
        self.bracket_depth = self.bracket_depth.saturating_sub(1);
        res
    }

    /// Parse `use` declarations including grouped multi-line `use { A, B as C } from "..."`
    /// and namespace `use "..." as Alias`, while explicitly refusing `use *`.
    pub(super) fn use_decl_vnext(&mut self) -> R<UseDecl> {
        let span = self.expect_word("use")?;
        if self.at_punct("*") {
            return self.err(
                "syntax-no-wildcard-import",
                "Contract forbids wildcard imports (`use *`): list names with `use { A, B } from \"...\"` or qualify with `use \"...\" as Alias`",
            );
        }
        // Namespace import: `use "./shapes.contract" as Shapes`.
        if let TokenKind::Str(path) = self.peek_kind().clone() {
            self.next();
            self.validate_use_path(&path, span)?;
            self.expect_word("as")?;
            let (alias, alias_span) = self.ident()?;
            self.names.names.insert(span, alias_span);
            self.newline()?;
            return Ok(UseDecl {
                names: Vec::new(),
                namespace: Some(alias),
                path,
                span,
            });
        }
        let mut names = Vec::new();
        if self.eat_punct("{") {
            self.bracket_depth += 1;
            let res = (|| -> R<()> {
                while !self.at_punct("}") && !matches!(self.peek_kind(), TokenKind::Eof) {
                    if self.at_punct("*") {
                        return self.err(
                            "syntax-no-wildcard-import",
                            "Contract forbids wildcard imports (`*`): name each imported symbol explicitly",
                        );
                    }
                    let (name, name_span) = self.ident()?;
                    if names.is_empty() {
                        self.names.names.insert(span, name_span);
                    }
                    let alias = if self.at_ident("as") {
                        self.next();
                        Some(self.ident()?.0)
                    } else {
                        None
                    };
                    names.push(UseName {
                        name,
                        alias,
                        span: name_span,
                    });
                    if !self.eat_punct(",") {
                        break;
                    }
                }
                self.expect_punct("}")?;
                Ok(())
            })();
            self.bracket_depth = self.bracket_depth.saturating_sub(1);
            res?;
            if names.is_empty() {
                return Err(SyntaxError {
                    id: "syntax-expected",
                    message: "grouped `use { ... }` must name at least one symbol".into(),
                    span,
                });
            }
        } else {
            loop {
                let (name, name_span) = self.ident()?;
                if names.is_empty() {
                    self.names.names.insert(span, name_span);
                }
                let alias = if self.at_ident("as") {
                    self.next();
                    Some(self.ident()?.0)
                } else {
                    None
                };
                names.push(UseName {
                    name,
                    alias,
                    span: name_span,
                });
                if !self.eat_punct(",") {
                    break;
                }
            }
        }
        self.expect_word("from")?;
        let path = match self.peek_kind().clone() {
            TokenKind::Str(s) => {
                self.next();
                s
            }
            other => {
                return self.err(
                    "syntax-expected-path",
                    format!("expected a file path in quotes, found {}", describe(&other)),
                )
            }
        };
        self.validate_use_path(&path, span)?;
        self.newline()?;
        Ok(UseDecl {
            names,
            namespace: None,
            path,
            span,
        })
    }

    fn validate_use_path(&self, path: &str, span: Span) -> R<()> {
        let relative = path.starts_with("./") || path.starts_with("../");
        let other = [".ts", ".tsx", ".js", ".mjs", ".cjs", ".json"]
            .iter()
            .any(|ext| path.ends_with(ext));
        if (relative && !path.ends_with(".contract")) || other {
            return Err(SyntaxError {
                id: "contract-no-imports",
                message: format!("`use … from \"{path}\"` is not admitted: only a `.contract` file may be used — data comes from the app's Rust data source and formatting from the stdlib roster (LLP 1004 D4)"),
                span,
            });
        }
        Ok(())
    }

    /// Right-associative nullish coalescing `a ?? b` (`LLP 1216.000` D5 / F4).
    /// Lowers directly to `Expr::Match` so `T? ?? T -> T` and `T? ?? T? -> T?`
    /// with zero new opcodes and full `P11` parity.
    pub(super) fn coalesce(&mut self) -> R<Expr> {
        let start = self.pos;
        let left = self.binary(0)?;
        if self.eat_punct("??") {
            let below = self.last;
            let span = left.span();
            let right = self.coalesce()?;
            self.built(below.max(self.last), span)?;
            let var = self.fresh("c");
            let mut expr = Expr::Match {
                subject: Box::new(left),
                var: var.clone(),
                some: Box::new(Expr::Ident(var, span)),
                none: Box::new(right),
                span,
            };
            self.record_expression(start, &mut expr);
            return Ok(expr);
        }
        Ok(left)
    }

    /// Parse optional chain segment(s) after `?.` (`a?.b`, `a?.b.c`, `a?.trim()`).
    pub(super) fn optional_chain(&mut self, base: Expr, start: usize, opt_span: Span) -> R<Expr> {
        let var = self.fresh("opt");
        let mut chain = Expr::Ident(var.clone(), opt_span);
        let base_depth = self.last;
        // First member/method right after `?.`, plus any immediately chained `.` accesses
        // so `a?.b.c` short-circuits cleanly if `a` is `none`.
        let mut first = true;
        loop {
            if !first && !self.eat_punct(".") {
                break;
            }
            first = false;
            let (field, fspan) = self.field_name()?;
            let next = self.peek().span;
            if self.at_punct("(")
                && next.line == fspan.line
                && next.col == fspan.col + field.chars().count() as u32
            {
                if crate::idioms::is_method(&field) {
                    let below = self.last;
                    self.next();
                    let mut args = vec![chain];
                    args.extend(self.call_args()?);
                    self.built(below.max(self.last), fspan)?;
                    self.methods.push((field.clone(), fspan, self.in_block));
                    chain = Expr::Call(field, args, fspan);
                    continue;
                }
                return Err(SyntaxError {
                    id: "syntax-method-call",
                    message: format!(
                        "`.{field}(…)` is a method call: {}",
                        crate::idioms::method_fix(&field)
                    ),
                    span: fspan,
                });
            }
            self.built(self.last, fspan)?;
            chain = if field == "length" {
                self.methods.push((field.clone(), fspan, self.in_block));
                Expr::Call(field, vec![chain], fspan)
            } else {
                Expr::Member(Box::new(chain), field, fspan)
            };
        }
        self.built(base_depth.max(self.last), opt_span)?;
        let mut expr = Expr::Match {
            subject: Box::new(base),
            var,
            some: Box::new(chain),
            none: Box::new(Expr::None(opt_span)),
            span: opt_span,
        };
        self.record_expression(start, &mut expr);
        Ok(expr)
    }

    /// `if let var = opt` in an action statement block (`LLP 1216.000` D5).
    pub(super) fn stmt_if_let(&mut self, span: Span, action: Span) -> R<Stmt> {
        self.expect_word("let")?;
        let var = self.named_ident(span)?;
        self.expect_punct("=")?;
        let subject = self.expr()?;
        self.newline()?;
        let some_body = self.required_stmt_block(span, "if let", action)?;
        let mut none_body = Vec::new();
        if self.at_ident("else") {
            self.next();
            if self.at_ident("if") {
                self.stmt_into(action, &mut none_body)?;
            } else {
                self.after_else("if let")?;
                none_body = self.required_stmt_block(span, "else", action)?;
            }
        }
        Ok(Stmt::Match {
            subject,
            some: (var, some_body),
            none: none_body,
            span,
        })
    }

    /// `if let var = opt` in a view block (`LLP 1216.000` D5).
    pub(super) fn node_if_let(&mut self, span: Span, out: &mut Vec<Node>) -> R<()> {
        self.expect_word("let")?;
        let var = self.named_ident(span)?;
        self.expect_punct("=")?;
        let subject = self.expr()?;
        self.newline()?;
        let some_body = self.view_block_allow_empty(span, "if let")?;
        let mut otherwise = Vec::new();
        if self.at_ident("else") {
            self.next();
            if self.at_ident("if") {
                self.node(&mut otherwise)?;
            } else {
                self.after_else("if let")?;
                otherwise = self.view_block_allow_empty(span, "else")?;
            }
        }
        self.record_extent(span);
        out.push(Node::Match {
            tag: 0,
            subject,
            some: (var, some_body),
            none: otherwise,
            span,
        });
        Ok(())
    }

    /// Parse a view block that requires a body, permitting `empty` as a valid zero-node body.
    pub(super) fn view_block_allow_empty(&mut self, span: Span, construct: &str) -> R<Vec<Node>> {
        if !matches!(self.peek_kind(), TokenKind::Indent) {
            return Err(SyntaxError {
                id: "syntax-empty-block",
                message: format!("`{construct}` needs a non-empty indented body (write `empty` for no view nodes)"),
                span,
            });
        }
        self.next();
        let mut out = Vec::new();
        let mut saw_item = false;
        while self.block_more() {
            saw_item = true;
            if self.at_ident("empty")
                && matches!(
                    self.peek2(),
                    TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
                )
            {
                self.next();
                self.newline()?;
                continue;
            }
            self.node(&mut out)?;
        }
        if !saw_item {
            return Err(SyntaxError {
                id: "syntax-empty-block",
                message: format!("`{construct}` needs a non-empty indented body (write `empty` for no view nodes)"),
                span,
            });
        }
        Ok(out)
    }

    pub(super) fn stmt_block(&mut self, action: Span) -> R<Vec<Stmt>> {
        if !matches!(self.peek_kind(), TokenKind::Indent) {
            return Ok(Vec::new());
        }
        self.next();
        let mut out = Vec::new();
        while self.block_more() {
            self.stmt_into(action, &mut out)?;
        }
        Ok(out)
    }

    pub(super) fn required_stmt_block(
        &mut self,
        span: Span,
        construct: &str,
        action: Span,
    ) -> R<Vec<Stmt>> {
        let body = self.stmt_block(action)?;
        if body.is_empty() {
            return Err(SyntaxError {
                id: "syntax-empty-block",
                message: format!("`{construct}` needs a non-empty indented body"),
                span,
            });
        }
        Ok(body)
    }

    pub(super) fn stmt_into(&mut self, action: Span, out: &mut Vec<Stmt>) -> R<()> {
        if self.at_ident("if") && matches!(self.peek2(), TokenKind::Ident(w) if w == "let") {
            let span = self.expect_word("if")?;
            out.push(self.stmt_if_let(span, action)?);
            return Ok(());
        }
        if self.at_ident("match") {
            let span = self.expect_word("match")?;
            let subject = self.expr()?;
            self.newline()?;
            let legacy = matches!(self.peek_kind(), TokenKind::Indent)
                && matches!(self.peek2(), TokenKind::Ident(w) if w == "case");
            if !legacy && matches!(self.peek_kind(), TokenKind::Indent) {
                let stmts = self.match_stmt_indented(subject, span, action)?;
                out.extend(stmts);
                return Ok(());
            }
            let mut some = None;
            let mut none = None;
            self.block(|p| {
                let case_span = p.expect_word("case")?;
                if p.at_ident("some") {
                    if some.is_some() {
                        return duplicate("match arm", "some", case_span, span);
                    }
                    p.next();
                    p.expect_punct("(")?;
                    let var = p.named_ident(span)?;
                    p.expect_punct(")")?;
                    p.case_end(Some(&var), "statements")?;
                    some = Some((var, p.stmt_block(action)?));
                } else {
                    p.case_word("none")?;
                    if none.is_some() {
                        return duplicate("match arm", "none", case_span, span);
                    }
                    p.case_end(None, "statements")?;
                    none = Some(p.stmt_block(action)?);
                }
                Ok(())
            })?;
            let some = some.ok_or(SyntaxError {
                id: "contract-match-arms",
                message: "`match` needs `case some(x)`".into(),
                span,
            })?;
            let none = none.ok_or(SyntaxError {
                id: "contract-match-arms",
                message: "`match` needs `case none`".into(),
                span,
            })?;
            out.push(Stmt::Match {
                subject,
                some,
                none,
                span,
            });
            return Ok(());
        }
        out.push(self.stmt(action)?);
        Ok(())
    }

    pub(super) fn named_args(&mut self) -> R<Vec<Attr>> {
        self.bracket_depth += 1;
        let res = (|| {
            let mut out = Vec::new();
            while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
                let start = self.pos;
                let (name, span) = self.field_name()?;
                let value = if self.eat_punct("=") {
                    self.expr()?
                } else if self.at_punct(",") || self.at_punct(")") {
                    // Prop shorthand `testId` means `testId=testId` (LLP 1216.000 D1/D3).
                    let mut v = Expr::Ident(name.clone(), span);
                    self.record_expression(start, &mut v);
                    v
                } else {
                    self.expect_punct("=")?;
                    self.expr()?
                };
                out.push(Attr {
                    name,
                    value,
                    span,
                    written: true,
                });
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
            Ok(out)
        })();
        self.bracket_depth = self.bracket_depth.saturating_sub(1);
        res
    }
}
