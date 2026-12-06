//! Contract vNext syntax parsing (`LLP 1217.000` D1, D3, D5, F1, F4):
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
            let platform = self.platform_attr_ahead() || self.namespace_attr_ahead();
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

    /// Parse optional inline component header parameters `(a: T, b: U = default,)` (`LLP 1217.000` D1/D3).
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
        // Built-in vocabulary package import (`use "exact/svg"`) or namespace import
        // (`use "./shapes.contract" as Shapes`).
        if let TokenKind::Str(path) = self.peek_kind().clone() {
            self.next();
            self.validate_use_path(&path, span)?;
            if crate::grammar::is_vocab_package(&path) {
                if self.at_ident("as") {
                    return self.err(
                        "syntax-vocab-no-alias",
                        format!(
                            "built-in vocabulary package `{path}` cannot take an `as` alias: write `use \"{path}\"`"
                        ),
                    );
                }
                self.newline()?;
                return Ok(UseDecl {
                    names: Vec::new(),
                    namespace: None,
                    path,
                    span,
                });
            }
            self.expect_word("as")?;
            let (alias, alias_span) = self.ident()?;
            if !alias.starts_with(|c: char| c.is_ascii_uppercase()) {
                return Err(SyntaxError {
                    id: "syntax-namespace-alias-case",
                    message: format!(
                        "namespace alias `{alias}` must start with an uppercase letter, as in `use \"{path}\" as {}`",
                        alias
                            .chars()
                            .next()
                            .map(|c| format!("{}{}", c.to_ascii_uppercase(), &alias[c.len_utf8()..]))
                            .unwrap_or_else(|| "Alias".into())
                    ),
                    span: alias_span,
                });
            }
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
            if self.strict_vnext {
                return Err(SyntaxError {
                    id: "syntax-legacy-use",
                    message: "unbraced `use A, B from \"...\"` is removed in Exact 3 (`P17`): write `use { A, B } from \"...\"` or `use \"...\" as Alias`".into(),
                    span,
                });
            }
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
        if path.starts_with("exact/") {
            if !crate::grammar::is_vocab_package(path) {
                return Err(SyntaxError {
                    id: "syntax-unknown-vocab-package",
                    message: format!(
                        "unknown vocabulary package `{path}`: built-in packages are {}",
                        crate::grammar::VOCAB_PACKAGES.join(", ")
                    ),
                    span,
                });
            }
            return Ok(());
        }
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

    /// Right-associative nullish coalescing `a ?? b` (`LLP 1217.000` D5 / F4).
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
                if crate::idioms::is_method(&field) || Self::is_vnext_method(&field) {
                    let below = self.last;
                    self.next();
                    self.bracket_depth += 1;
                    let call_args = self.call_args();
                    self.bracket_depth = self.bracket_depth.saturating_sub(1);
                    let call_args = call_args?;
                    self.built(below.max(self.last), fspan)?;
                    if let Some(desugared) =
                        self.desugar_method_call(chain.clone(), &field, call_args.clone(), fspan)
                    {
                        chain = desugared;
                    } else {
                        let mut args = vec![chain];
                        args.extend(call_args);
                        self.methods.push((field.clone(), fspan, self.in_block));
                        chain = Expr::Call(field, args, fspan);
                    }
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

    /// `if let var = opt` in an action statement block (`LLP 1217.000` D5).
    pub(super) fn stmt_if_let(&mut self, span: Span, action: Span) -> R<Stmt> {
        self.expect_word("let")?;
        if self.at_punct("{") {
            return self.err(
                "syntax-destructure-unsupported",
                "destructuring inside `if let` is not supported: bind a variable (`if let x = opt`) and destructure inside the block (`let { ... } = x`)",
            );
        }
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

    /// `if let var = opt` in a view block (`LLP 1217.000` D5).
    pub(super) fn node_if_let(&mut self, span: Span, out: &mut Vec<Node>) -> R<()> {
        self.expect_word("let")?;
        if self.at_punct("{") {
            return self.err(
                "syntax-destructure-unsupported",
                "destructuring inside `if let` is not supported: bind a variable (`if let x = opt`) and destructure inside the block (`let { ... } = x`)",
            );
        }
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
            pat: None,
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
            if self.at_ident("let")
                && matches!(self.peek2(), TokenKind::Ident(_) | TokenKind::Punct("{"))
            {
                self.view_let_binding(&mut out, true)?;
                break;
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

    /// Parse a pure `let name = expr` or `let { ... } = expr` binding inside a view block,
    /// lowered to a single-evaluation `Node::Match(some(expr))` wrapping the remaining siblings
    /// (`LLP 1217.000` D5 §1, `LLP 1217.004` R2/R3).
    #[inline(never)]
    pub(super) fn view_let_binding(&mut self, out: &mut Vec<Node>, allow_empty: bool) -> R<()> {
        let lspan = self.next().span;
        let (var, pat) = if self.at_punct("{") {
            let mut seen = Vec::new();
            let pat = self.parse_record_pat(0, &mut seen)?;
            let synth = self.fresh_hygienic("d");
            (synth, Some(Box::new(pat)))
        } else {
            (self.named_ident(lspan)?, None)
        };
        let ty = if self.eat_punct(":") {
            Some(self.type_expr()?)
        } else {
            None
        };
        self.expect_punct("=")?;
        let mut value = self.expr()?;
        if let Some(ty) = ty {
            value = Expr::Typed(Box::new(value), ty, lspan);
        }
        self.line_end()?;
        let mut rest = if allow_empty {
            self.view_rest_allow_empty()?
        } else {
            self.view_rest()?
        };
        if let Some(pat_ref) = pat.as_deref() {
            super::pat::rewrite_nodes_pat(&mut rest, &var, pat_ref, None);
        }
        self.record_extent(lspan);
        out.push(Node::Match {
            tag: 0,
            subject: Expr::Some(Box::new(value), lspan),
            some: (var, rest),
            none: Vec::new(),
            pat,
            span: lspan,
        });
        Ok(())
    }

    fn view_rest_allow_empty(&mut self) -> R<Vec<Node>> {
        let mut rest = Vec::new();
        while self.block_more() {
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
            if self.at_ident("let")
                && matches!(self.peek2(), TokenKind::Ident(_) | TokenKind::Punct("{"))
            {
                self.view_let_binding(&mut rest, true)?;
                break;
            }
            self.node(&mut rest)?;
        }
        Ok(rest)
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
        if self.at_ident("let") && matches!(self.peek2(), TokenKind::Punct("{")) {
            let lspan = self.next().span;
            let mut seen = Vec::new();
            let pat = self.parse_record_pat(0, &mut seen)?;
            let ty = if self.eat_punct(":") {
                Some(self.type_expr()?)
            } else {
                None
            };
            self.expect_punct("=")?;
            let mut expr = self.expr()?;
            if let Some(ty) = ty {
                expr = Expr::Typed(Box::new(expr), ty, lspan);
            }
            self.line_end()?;
            let synth = self.fresh_hygienic("d");
            let paths = pat.bound_paths();
            out.push(Stmt::Let {
                name: synth.clone(),
                expr,
                pat: Some(Box::new(pat)),
                span: lspan,
            });
            for (local, bspan, chain) in paths {
                out.push(Stmt::Let {
                    name: local,
                    expr: super::pat::build_member_chain(&synth, &chain, bspan),
                    pat: None,
                    span: bspan,
                });
            }
            return Ok(());
        }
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
            if legacy && self.strict_vnext {
                return self.err(
                    "syntax-legacy-match",
                    "legacy `case` arms in `match` are removed in Exact 3 (`P17`): write `Pattern => ...` without `case`",
                );
            }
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
                    // Prop shorthand `testId` means `testId=testId` (LLP 1217.000 D1/D3).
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

    /// Whether `field` is a bounded collection method added in Contract vNext (`LLP 1217.000` D2/D5).
    pub(super) fn is_vnext_method(field: &str) -> bool {
        matches!(
            field,
            "first"
                | "sum"
                | "sortBy"
                | "toSorted"
                | "toReversed"
                | "find"
                | "findIndex"
                | "some"
                | "every"
                | "flatMap"
                | "reduce"
                | "get"
                | "set"
                | "has"
                | "delete"
                | "keys"
                | "values"
                | "entries"
                | "add"
        )
    }

    /// Lower vNext bounded collection methods onto existing Plan stdlib/opcodes for
    /// 100% `P11` Rust/Web/Lean parity and 0 B `P9` cost on unused apps.
    pub(super) fn desugar_method_call(
        &mut self,
        recv: Expr,
        field: &str,
        args: Vec<Expr>,
        span: Span,
    ) -> Option<Expr> {
        match field {
            "first" if args.is_empty() => Some(Expr::Call("first".into(), vec![recv], span)),
            "sum" if args.is_empty() => Some(Expr::Call("sum".into(), vec![recv], span)),
            "sortBy" | "toSorted" if matches!(args.len(), 1 | 2) => {
                let mut all = vec![recv];
                all.extend(args);
                Some(Expr::Call("sortBy".into(), all, span))
            }
            "toReversed" if args.is_empty() => {
                let idx_var = self.fresh("rev_i");
                let cb = Expr::Arrow {
                    params: vec!["_".into(), idx_var.clone()],
                    param_pats: vec![None, None],
                    body: Box::new(Expr::Ident(idx_var, span)),
                    span,
                };
                Some(Expr::Call(
                    "sortBy".into(),
                    vec![recv, cb, Expr::Str("desc".into(), span)],
                    span,
                ))
            }
            "find" if args.len() == 1 => {
                let cb = args.into_iter().next().unwrap();
                let filtered = Expr::Call("filter".into(), vec![recv, cb], span);
                Some(Expr::Call("first".into(), vec![filtered], span))
            }
            "findIndex" if args.len() == 1 => {
                let cb = args.into_iter().next().unwrap();
                let mapped = Expr::Call("map".into(), vec![recv, cb], span);
                Some(Expr::Call(
                    "indexOf".into(),
                    vec![mapped, Expr::Bool(true, span)],
                    span,
                ))
            }
            "some" if args.len() == 1 => {
                let cb = args.into_iter().next().unwrap();
                let mapped = Expr::Call("map".into(), vec![recv, cb], span);
                Some(Expr::Call(
                    "includes".into(),
                    vec![mapped, Expr::Bool(true, span)],
                    span,
                ))
            }
            "every" if args.len() == 1 => {
                let cb = args.into_iter().next().unwrap();
                let mapped = Expr::Call("map".into(), vec![recv, cb], span);
                let has_false = Expr::Call(
                    "includes".into(),
                    vec![mapped, Expr::Bool(false, span)],
                    span,
                );
                Some(Expr::Unary(UnOp::Not, Box::new(has_false), span))
            }
            "flatMap" if args.len() == 1 => {
                let cb = args.into_iter().next().unwrap();
                let mapped = Expr::Call("map".into(), vec![recv, cb], span);
                Some(Expr::Call("flat".into(), vec![mapped], span))
            }
            "reduce" => {
                let mut all = Vec::with_capacity(1 + args.len());
                all.push(recv);
                all.extend(args);
                Some(Expr::Call(crate::REDUCE_CALL.into(), all, span))
            }
            "get" | "set" | "has" | "delete" | "keys" | "values" | "entries" | "add" => {
                let mut all = Vec::with_capacity(1 + args.len());
                all.push(recv);
                all.extend(args);
                Some(Expr::Call(
                    format!("{}{field}", crate::COLL_METHOD_PREFIX),
                    all,
                    span,
                ))
            }
            _ => None,
        }
    }

    /// Lower pure zero-opcode math helpers `abs(x)` and `clamp(x, lo, hi)` (`LLP 1217.000` D5).
    pub(super) fn desugar_math_call(&mut self, name: &str, args: Vec<Expr>, span: Span) -> Expr {
        match name {
            "abs" if args.len() == 1 => {
                let x = args.into_iter().next().unwrap();
                let var = self.fresh("abs");
                let neg = Expr::Binary(
                    BinOp::Lt,
                    Box::new(Expr::Ident(var.clone(), span)),
                    Box::new(Expr::Number(0.0, span)),
                    span,
                );
                let then = Expr::Unary(UnOp::Neg, Box::new(Expr::Ident(var.clone(), span)), span);
                let otherwise = Expr::Binary(
                    BinOp::Add,
                    Box::new(Expr::Ident(var.clone(), span)),
                    Box::new(Expr::Number(0.0, span)),
                    span,
                );
                Expr::Let {
                    name: var,
                    value: Box::new(x),
                    body: Box::new(Expr::Ternary(
                        Box::new(neg),
                        Box::new(then),
                        Box::new(otherwise),
                        span,
                    )),
                    authored: false,
                    pat: None,
                    span,
                }
            }
            "clamp" if args.len() == 3 => {
                let mut it = args.into_iter();
                let x = it.next().unwrap();
                let lo = it.next().unwrap();
                let hi = it.next().unwrap();
                let low_clamped = Expr::Call("max".into(), vec![x, lo], span);
                Expr::Call("min".into(), vec![low_clamped, hi], span)
            }
            "reduce" => Expr::Call(crate::REDUCE_CALL.into(), args, span),
            _ => Expr::Call(name.to_string(), args, span),
        }
    }

    /// Parse `parseJson<T>(text)` (`LLP 1217.000` D5 §1), carrying `T` in a phantom typed argument.
    #[inline(never)]
    pub(super) fn parse_json_expr(&mut self, span: Span) -> R<Expr> {
        self.expect_punct("<")?;
        let ty = self.type_expr()?;
        self.expect_punct(">")?;
        self.expect_punct("(")?;
        self.bracket_depth += 1;
        let args = self.call_args();
        self.bracket_depth = self.bracket_depth.saturating_sub(1);
        let mut args = args?;
        let carrier = Expr::Typed(
            Box::new(Expr::None(span)),
            TypeExpr::Option(Box::new(ty), span),
            span,
        );
        args.push(carrier);
        Ok(Expr::Call(crate::PARSE_JSON_CALL.into(), args, span))
    }

    /// Parse a shape-inferred record literal `{ field: expr, shorthand, }` or
    /// single leading spread `{ ...base, field: expr, shorthand }` (`LLP 1217.000` D5 §2, `LLP 1217.004` R1).
    pub(super) fn record_literal_expression(&mut self, span: Span) -> R<Expr> {
        self.bracket_depth += 1;
        let res = (|| {
            let mut fields = Vec::new();
            let mut deepest = 0usize;
            let mut has_spread = false;
            if self.at_punct("...") {
                let spread_span = self.next().span;
                let base = self.expr()?;
                deepest = deepest.max(self.last);
                fields.push(base);
                has_spread = true;
                if self.at_punct("}") {
                    return Err(SyntaxError {
                        id: "syntax-record-spread-empty",
                        message: "record spread `{ ...base }` with no field overrides is redundant: use `base` directly".into(),
                        span: spread_span,
                    });
                }
                self.expect_punct(",")?;
                if self.at_punct("}") {
                    return Err(SyntaxError {
                        id: "syntax-record-spread-empty",
                        message: "record spread `{ ...base }` with no field overrides is redundant: use `base` directly".into(),
                        span: spread_span,
                    });
                }
            }
            while !self.at_punct("}") && !matches!(self.peek_kind(), TokenKind::Eof) {
                if self.at_punct("...") {
                    return if has_spread {
                        self.err(
                            "syntax-record-multi-spread",
                            "Contract shapes are closed records and allow at most one leading `...base` spread",
                        )
                    } else {
                        self.err(
                            "syntax-record-spread-order",
                            "`...base` must appear first in a record spread: write `{ ...base, field: val }`",
                        )
                    };
                }
                let start = self.pos;
                let (name, fspan) = self.field_name()?;
                let value = if self.eat_punct(":") {
                    self.expr()?
                } else if self.at_punct(",") || self.at_punct("}") {
                    if super::names::is_reserved(&name) {
                        return Err(SyntaxError {
                            id: "syntax-keyword-as-value",
                            message: format!(
                                "`{name}` is reserved in Contract: write `{name}: value` instead of shorthand `{name}`"
                            ),
                            span: fspan,
                        });
                    }
                    let mut id = Expr::Ident(name.clone(), fspan);
                    self.record_expression(start, &mut id);
                    id
                } else {
                    self.expect_punct(":")?;
                    self.expr()?
                };
                deepest = deepest.max(self.last);
                let mut named = Expr::NamedArg(name, Box::new(value), fspan);
                self.record_expression(start, &mut named);
                fields.push(named);
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct("}")?;
            self.built(deepest, span)?;
            Ok(Expr::Call(crate::RECORD_LIT_CALL.into(), fields, span))
        })();
        self.bracket_depth = self.bracket_depth.saturating_sub(1);
        res
    }

    /// Parse a style row inside a parameterized `style Name(params)` block, allowing expressions
    /// (`LLP 1217.000` D5 §3).
    pub(super) fn style_expr_line(&mut self, owner: &str) -> R<Vec<Attr>> {
        let mut attrs = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Eof) {
            let (aname, aspan) = match (self.peek_kind().clone(), self.peek2().clone()) {
                (TokenKind::Ident(n), TokenKind::Punct("=")) => (n, self.next().span),
                (other, _) => {
                    return self.err(
                        "syntax-expected-attr",
                        format!(
                            "expected `attr = expr` in `{owner}`, found {}",
                            describe(&other)
                        ),
                    )
                }
            };
            self.next();
            self.unquoted_percent(&aname)?;
            let value = self.attr_value()?;
            self.unquoted_unit(&aname, &value)?;
            self.record_extent(aspan);
            attrs.push(Attr {
                name: aname,
                value,
                span: aspan,
                written: true,
            });
        }
        self.newline()?;
        Ok(attrs)
    }

    /// Collapsed typed vNext test steps (`LLP 1217.000` D2/D6):
    /// - `advance <ms>` / `advance settle` / `advance data` -> `Step::Clock`
    /// - `replay <seed>` -> `Step::Seed`
    /// - `world viewport=1200x800` | `world locale="fr-FR"` | `world seed=42` | `world time-zone="..."`
    pub(super) fn vnext_step(&mut self, word: &str, span: Span) -> R<Step> {
        match word {
            "advance" => {
                let arg = match self.peek_kind().clone() {
                    TokenKind::Number(n) => {
                        self.next();
                        format!("+{n}")
                    }
                    TokenKind::Ident(w) if w == "settle" || w == "data" => {
                        self.next();
                        w
                    }
                    other => {
                        return self.err(
                            "syntax-expected-step",
                            format!(
                                "`advance` takes milliseconds, `settle`, or `data`, found {}",
                                describe(&other)
                            ),
                        )
                    }
                };
                Ok(Step::Clock { arg, span })
            }
            "replay" => {
                let seed = self.step_number("a replay seed (whole number)")?;
                if seed.fract() != 0.0 || !(0.0..=4_294_967_295.0).contains(&seed) {
                    return self.err(
                        "syntax-expected-step",
                        "`replay` takes a whole seed from 0 through 4294967295",
                    );
                }
                Ok(Step::Seed { seed, span })
            }
            "world" => {
                let (key, _) = self.ident()?;
                self.expect_punct("=")?;
                match key.as_str() {
                    "viewport" => {
                        let width = self.step_number("viewport width, e.g. 1200x800")?;
                        let height = match self.peek_kind().clone() {
                            TokenKind::Ident(w)
                                if w.starts_with('x') && w[1..].parse::<u32>().is_ok() =>
                            {
                                self.next();
                                w[1..].parse::<u32>().unwrap_or_default() as f64
                            }
                            other => {
                                return self.err(
                                    "syntax-expected-step",
                                    format!(
                                        "`world viewport=` takes WxH (e.g. 1200x800), found {}",
                                        describe(&other)
                                    ),
                                )
                            }
                        };
                        Ok(Step::Size {
                            width,
                            height,
                            span,
                        })
                    }
                    "locale" => Ok(Step::Locale {
                        tag: self.str_lit("a BCP 47 locale tag")?,
                        span,
                    }),
                    "time-zone" => Ok(Step::TimeZone {
                        zone: self.str_lit("an IANA time zone")?,
                        span,
                    }),
                    "seed" => Ok(Step::Seed {
                        seed: self.step_number("a whole seed")?,
                        span,
                    }),
                    other => self.err(
                        "syntax-expected-step",
                        format!("unknown `world` key `{other}` (use `viewport`, `locale`, `time-zone`, or `seed`)"),
                    ),
                }
            }
            _ => unreachable!(),
        }
    }

    /// Parse `budget(js=0, timers=0, requests<=N, offline=true)` (`LLP 1217.000` D6).
    pub(super) fn budget_decl(&mut self) -> R<BudgetDecl> {
        let span = self.expect_word("budget")?;
        self.expect_punct("(")?;
        let mut js = None;
        let mut timers = None;
        let mut requests = None;
        let mut offline = None;
        self.bracket_depth += 1;
        let res = (|| {
            while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
                let (key, kspan) = self.ident()?;
                let is_le = self.eat_punct("<=");
                if !is_le {
                    self.expect_punct("=")?;
                }
                match key.as_str() {
                    "js" | "timers" | "requests" => {
                        let TokenKind::Number(n) = *self.peek_kind() else {
                            return self.err(
                                "syntax-budget",
                                format!("`budget` `{key}` expects a whole non-negative number"),
                            );
                        };
                        if !n.is_finite() || n.fract() != 0.0 || n < 0.0 || n > u32::MAX as f64 {
                            return self.err(
                                "syntax-budget",
                                format!("`budget` `{key}` expects a whole non-negative number"),
                            );
                        }
                        self.next();
                        let val = n as u32;
                        let slot = match key.as_str() {
                            "js" => &mut js,
                            "timers" => &mut timers,
                            _ => &mut requests,
                        };
                        if slot.is_some() {
                            return duplicate("budget constraint", &key, kspan, span);
                        }
                        *slot = Some(val);
                    }
                    "offline" => {
                        if is_le {
                            return self.err(
                                "syntax-budget",
                                "`budget` `offline` uses `=`, e.g. `offline=true`",
                            );
                        }
                        let b = match self.peek_kind() {
                            TokenKind::Ident(w) if w == "true" => true,
                            TokenKind::Ident(w) if w == "false" => false,
                            _ => {
                                return self.err(
                                    "syntax-budget",
                                    "`budget` `offline` expects `true` or `false`",
                                )
                            }
                        };
                        self.next();
                        if offline.is_some() {
                            return duplicate("budget constraint", "offline", kspan, span);
                        }
                        offline = Some(b);
                    }
                    other => {
                        return Err(SyntaxError {
                            id: "syntax-budget",
                            message: format!(
                                "unknown `budget` key `{other}` (supported: `js`, `timers`, `requests`, `offline`)"
                            ),
                            span: kspan,
                        });
                    }
                }
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
            Ok(())
        })();
        self.bracket_depth = self.bracket_depth.saturating_sub(1);
        res?;
        self.newline()?;
        Ok(BudgetDecl {
            js,
            timers,
            requests,
            offline,
            span,
        })
    }

    /// Parse `action name(params) [when cond] [expose(...)]` into `c`, desugaring unified
    /// affordance projection (`LLP 1217.000` D6) onto `c.tools` + `Tool::derive` derives.
    pub(super) fn action_into(&mut self, c: &mut Component) -> R<()> {
        let span = self.expect_word("action")?;
        let name = self.named_ident(span)?;
        let mut params = Vec::new();
        if self.eat_punct("(") {
            while !self.at_punct(")") {
                let (pname, pspan) = self.ident()?;
                if let Some(first) = params.iter().find(|p: &&Param| p.name == pname) {
                    return duplicate("action parameter", &pname, pspan, first.span);
                }
                let ty = if self.eat_punct(":") {
                    Some(self.type_expr()?)
                } else {
                    None
                };
                params.push(Param {
                    name: pname,
                    ty,
                    default: None,
                    span: pspan,
                });
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
        }
        if self.at_ident("writes") {
            return self.err(
                "syntax-writes-clause",
                format!(
                    "`{name}`'s effects are inferred from its body: delete the `writes` clause"
                ),
            );
        }
        let mut when_cond: Option<Expr> = None;
        let mut exposed: Option<crate::tool::Tool> = None;
        loop {
            if self.at_ident("when") {
                let wspan = self.next().span;
                if when_cond.is_some() {
                    return duplicate("action `when` clause", "when", wspan, span);
                }
                when_cond = Some(self.expr()?);
                continue;
            }
            if self.at_ident("expose") {
                let espan = self.next().span;
                if exposed.is_some() {
                    return duplicate("action `expose` clause", "expose", espan, span);
                }
                exposed = Some(self.parse_expose_clause(&name, espan, when_cond.clone())?);
                continue;
            }
            break;
        }
        if let (Some(cond), Some(tool)) = (&when_cond, exposed.as_mut()) {
            if tool.available.is_none() {
                tool.available = Some(cond.clone());
            }
        }
        self.newline()?;
        let (requires, mut body) = self.action_body(span)?;
        // When an action declares `when <cond>`, guard its body with `if <cond>` so UI
        // triggers and programmatic calls obey the same single availability predicate.
        if let Some(cond) = when_cond {
            body = vec![Stmt::If {
                cond,
                then: body,
                otherwise: Vec::new(),
                span,
            }];
        }
        if let Some(tool) = exposed {
            for (word, expr) in [
                ("returns", &tool.returns),
                ("fails", &tool.fails),
                ("available", &tool.available),
            ] {
                if let Some(expr) = expr {
                    c.derives.push(Binding {
                        name: crate::tool::Tool::derive(&tool.name, word),
                        expr: expr.clone(),
                        span: tool.span,
                    });
                }
            }
            c.tools.push(tool);
        }
        c.actions.push(Action {
            name,
            params,
            requires,
            body,
            span,
        });
        Ok(())
    }

    fn parse_expose_clause(
        &mut self,
        action_name: &str,
        span: Span,
        when_cond: Option<Expr>,
    ) -> R<crate::tool::Tool> {
        use crate::tool::{Consequence, Tool};
        self.expect_punct("(")?;
        let mut consequence = None;
        let mut additive = false;
        let mut idempotent = false;
        let mut closed = false;
        let mut description = None;
        let mut returns = None;
        let mut fails = None;
        let mut available = when_cond;
        let mut tool_name = action_name.to_string();
        self.bracket_depth += 1;
        let res = (|| {
            while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
                match self.peek_kind().clone() {
                    TokenKind::Str(s) => {
                        self.next();
                        description = Some(s);
                    }
                    TokenKind::Ident(w) if matches!(self.peek2(), TokenKind::Punct("=")) => {
                        self.next();
                        self.next();
                        match w.as_str() {
                            "name" => tool_name = self.str_lit("a tool name")?,
                            "description" => description = Some(self.str_lit("a description")?),
                            "returns" => returns = Some(self.expr()?),
                            "fails" => fails = Some(self.expr()?),
                            "available" | "when" => available = Some(self.expr()?),
                            other => {
                                return self.err(
                                    "syntax-expose",
                                    format!("unknown `expose` option `{other}`"),
                                )
                            }
                        }
                    }
                    TokenKind::Ident(w) => {
                        self.next();
                        match w.as_str() {
                            "reads" => consequence = Some(Consequence::Reads),
                            "writes" => consequence = Some(Consequence::Writes),
                            "destroys" => consequence = Some(Consequence::Destroys),
                            "additive" => additive = true,
                            "idempotent" => idempotent = true,
                            "closed" => closed = true,
                            other => {
                                return self.err(
                                    "syntax-expose",
                                    format!("unknown `expose` flag `{other}` (use `reads`, `writes`, `destroys`, `additive`, `idempotent`, or `closed`)"),
                                )
                            }
                        }
                    }
                    other => {
                        return self.err(
                            "syntax-expose",
                            format!("unexpected {} in `expose(...)`", describe(&other)),
                        )
                    }
                }
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
            Ok(())
        })();
        self.bracket_depth = self.bracket_depth.saturating_sub(1);
        res?;
        let consequence = consequence.ok_or(SyntaxError {
            id: "syntax-tool-consequence",
            message: "`expose(...)` needs a consequence: `reads`, `writes`, or `destroys`".into(),
            span,
        })?;
        let description = description.ok_or(SyntaxError {
            id: "syntax-tool-description",
            message: "`expose(...)` needs a description string".into(),
            span,
        })?;
        Ok(Tool {
            name: tool_name,
            consequence,
            additive,
            idempotent,
            closed,
            description,
            action: (action_name.to_string(), span),
            returns,
            fails,
            available,
            from_expose: true,
            span,
        })
    }
}
