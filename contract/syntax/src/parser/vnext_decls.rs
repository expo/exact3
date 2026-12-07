//! Contract vNext declaration & member parsers (LLP 1218.000):
//! local `fragment`, upward `chrome`, relational `query`, grouped `use { ... }`,
//! multi-line `fn` with `let`, `style ... with` / parameterized `style` /
//! `&:hover` / `@media`, `api` groups, `assert ===`, `preview`, and `app uses [...]`.

use super::*;
use crate::ast::vnext::{
    AppCapability, AppDecl, AssertDecl, ChromeDecl, FragmentDecl, ParamStyleDecl, PreviewDecl,
};

impl Parser<'_> {
    /// Parse component-local pure view fragment: `fragment name(a: T, b: U)` + indented or `{ ... }` body.
    pub(super) fn parse_fragment_member(&mut self, comp_name: &str) -> R<()> {
        let span = self.expect_word("fragment")?;
        let name = self.named_ident(span)?;
        let mut params = Vec::new();
        if self.eat_punct("(") {
            while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
                let (pname, pspan) = self.ident()?;
                let ty = if self.eat_punct(":") {
                    Some(self.type_expr()?)
                } else {
                    None
                };
                params.push(Param {
                    name: pname,
                    ty,
                    span: pspan,
                });
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
        }
        let body = if self.at_punct("{") {
            let b = self.brace_view_block()?;
            if matches!(self.peek_kind(), TokenKind::Newline) {
                self.next();
            }
            b
        } else {
            self.newline()?;
            self.view_block()?
        };
        let key = (comp_name.to_string(), name.clone());
        let vn = self.names.vnext_mut();
        if let Some(first) = vn.fragments.get(&key) {
            return duplicate("fragment", &name, span, first.span);
        }
        vn.fragments.insert(
            key,
            FragmentDecl {
                name,
                params,
                body,
                span,
            },
        );
        Ok(())
    }

    /// Parse upward pure `chrome` section inside a component (`LLP 1218.000` D4).
    pub(super) fn parse_chrome_member(&mut self, comp_name: &str) -> R<()> {
        let span = self.expect_word("chrome")?;
        self.newline()?;
        let mut chrome = ChromeDecl {
            title: None,
            tab_bar: None,
            bar: None,
            scroll_edge_primary: false,
            span,
        };
        self.block(|p| {
            let (key, kspan) = p.ident()?;
            p.expect_punct("=")?;
            match key.as_str() {
                "title" => chrome.title = Some(p.expr()?),
                "tab-bar" => chrome.tab_bar = Some(p.expr()?),
                "bar" => chrome.bar = Some(p.expr()?),
                "scroll-edge" => {
                    let (val, vspan) = p.ident()?;
                    if val != "primary" {
                        return Err(SyntaxError {
                            id: "syntax-chrome-value",
                            message: "`scroll-edge` expects `primary`".into(),
                            span: vspan,
                        });
                    }
                    chrome.scroll_edge_primary = true;
                }
                other => {
                    return Err(SyntaxError {
                        id: "syntax-chrome-field",
                        message: format!(
                            "unknown `chrome` field `{other}`: expected `title`, `tab-bar`, `bar`, or `scroll-edge`"
                        ),
                        span: kspan,
                    });
                }
            }
            p.newline()?;
            Ok(())
        })?;
        self.names
            .vnext_mut()
            .chrome
            .insert(comp_name.to_string(), chrome);
        Ok(())
    }

    /// Parse bounded relational `query name = from x in xs [where pred] [order by key [asc|desc]] [limit N]`.
    /// Lowers directly to a standard pure `derive` `Binding` (0 new Plan opcodes!).
    pub(super) fn parse_query_member(&mut self) -> R<Binding> {
        let span = self.expect_word("query")?;
        let name = self.named_ident(span)?;
        self.expect_punct("=")?;
        let mut continued = false;
        if !self.clause_ahead("from", &mut continued) {
            return self.err(
                "syntax-expected",
                "expected `from <var> in <source>` in `query`",
            );
        }
        self.next(); // `from`
        let (var, vspan) = self.ident()?;
        self.expect_word("in")?;
        let mut expr = self.expr()?;

        if self.clause_ahead("where", &mut continued) {
            let wspan = self.next().span;
            let pred = self.expr()?;
            expr = Expr::Call(
                "filter".into(),
                vec![
                    expr,
                    Expr::Arrow {
                        params: vec![var.clone()],
                        body: Box::new(pred),
                        span: wspan,
                    },
                ],
                wspan,
            );
        }
        if self.clause_ahead("order", &mut continued) {
            let ospan = self.next().span;
            self.expect_word("by")?;
            let key_expr = self.expr()?;
            let desc = if self.at_ident("desc") {
                self.next();
                true
            } else {
                if self.at_ident("asc") {
                    self.next();
                }
                false
            };
            let mut sort_args = vec![
                expr,
                Expr::Arrow {
                    params: vec![var],
                    body: Box::new(key_expr),
                    span: ospan,
                },
            ];
            if desc {
                sort_args.push(Expr::Str("desc".into(), ospan));
            }
            expr = Expr::Call("sortBy".into(), sort_args, ospan);
        }
        if self.clause_ahead("limit", &mut continued) {
            let lspan = self.next().span;
            let lim = self.expr()?;
            expr = Expr::Call(
                "slice".into(),
                vec![expr, Expr::Number(0.0, lspan), lim],
                lspan,
            );
        }
        let _ = vspan;
        self.newline()?;
        if continued && matches!(self.peek_kind(), TokenKind::Dedent) {
            self.next();
        }
        Ok(Binding { name, expr, span })
    }

    /// Parse multi-line grouped `use { A, B as C, ... } from "./file.contract"`.
    pub(super) fn parse_grouped_use_names(&mut self, span: Span) -> R<Vec<UseName>> {
        self.expect_punct("{")?;
        let mut names = Vec::new();
        while !self.at_punct("}") && !matches!(self.peek_kind(), TokenKind::Eof) {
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
        Ok(names)
    }

    /// Parse multi-line `fn` body supporting sequential `let x = expr` bindings before final expr.
    pub(super) fn parse_indented_fn_body(&mut self) -> R<Expr> {
        let mut lets: Vec<(String, Expr, Span)> = Vec::new();
        while self.at_ident("let") && matches!(self.peek2(), TokenKind::Ident(_)) {
            self.next(); // `let`
            let (lname, lspan) = self.ident()?;
            self.expect_punct("=")?;
            let val = self.expr()?;
            self.newline()?;
            lets.push((lname, val, lspan));
        }
        let mut body = self.expr()?;
        self.newline()?;
        if !matches!(self.peek_kind(), TokenKind::Dedent) {
            return self.err(
                "syntax-expected-expression",
                "a `fn`'s body is `let` bindings followed by one result expression",
            );
        }
        self.next(); // Dedent
        for (name, val, span) in lets.into_iter().rev() {
            body = Expr::Let {
                name,
                value: Box::new(val),
                body: Box::new(body),
                span,
            };
        }
        Ok(body)
    }

    /// Parse vNext `style` forms:
    /// - `style Child = Base with { ... }` or `style Child = Base with` + indented rows
    /// - `style chip(active: bool)` + indented rows (admits expressions, `&:hover { ... }`, `@media ...`)
    /// - Standard `style Name` (also admits `&:hover { ... }` and `@media (prefers-reduced-motion: reduce) { ... }`)
    pub(super) fn parse_style_vnext(&mut self, file: &mut File) -> R<()> {
        let span = self.expect_word("style")?;
        let name = self.named_ident(span)?;
        let owner = format!("style {name}");

        // Form 1: `style Child = Base with { ... }` or indented block
        if self.eat_punct("=") {
            let (base, _) = self.ident()?;
            self.expect_word("with")?;
            let (attrs, reduced_motion) = if self.at_punct("{") {
                let rows = self.parse_brace_style_rows(&owner, true)?;
                if matches!(self.peek_kind(), TokenKind::Newline) {
                    self.next();
                }
                rows
            } else {
                self.newline()?;
                self.parse_indented_style_rows(&owner, true)?
            };
            unique_attrs(&attrs, &owner)?;
            self.names.vnext_mut().param_styles.insert(
                name.clone(),
                ParamStyleDecl {
                    name,
                    base: Some(base),
                    params: Vec::new(),
                    attrs,
                    reduced_motion,
                    span,
                },
            );
            return Ok(());
        }

        // Form 2: Parameterized `style chip(active: bool)`
        if self.eat_punct("(") {
            let mut params = Vec::new();
            while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
                let (pname, pspan) = self.ident()?;
                self.expect_punct(":")?;
                let ty = self.type_expr()?;
                params.push(Param {
                    name: pname,
                    ty: Some(ty),
                    span: pspan,
                });
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
            let (attrs, reduced_motion) = if self.at_punct("{") {
                let rows = self.parse_brace_style_rows(&owner, true)?;
                if matches!(self.peek_kind(), TokenKind::Newline) {
                    self.next();
                }
                rows
            } else {
                self.newline()?;
                self.parse_indented_style_rows(&owner, true)?
            };
            unique_attrs(&attrs, &owner)?;
            self.names.vnext_mut().param_styles.insert(
                name.clone(),
                ParamStyleDecl {
                    name,
                    base: None,
                    params,
                    attrs,
                    reduced_motion,
                    span,
                },
            );
            return Ok(());
        }

        // Form 3: Standard constant `style Name` (now also supporting `&:hover { ... }`, `@media`, physical units)
        self.newline()?;
        let (attrs, reduced_motion) = self.parse_indented_style_rows(&owner, false)?;
        unique_attrs(&attrs, &owner)?;
        if !reduced_motion.is_empty() {
            self.names.vnext_mut().param_styles.insert(
                name.clone(),
                ParamStyleDecl {
                    name: name.clone(),
                    base: None,
                    params: Vec::new(),
                    attrs: attrs.clone(),
                    reduced_motion,
                    span,
                },
            );
        }
        file.styles.push(StyleDecl { name, attrs, span });
        Ok(())
    }

    fn parse_brace_style_rows(
        &mut self,
        owner: &str,
        allow_expr: bool,
    ) -> R<(Vec<Attr>, Vec<Attr>)> {
        self.expect_punct("{")?;
        let mut attrs = Vec::new();
        let mut reduced_motion = Vec::new();
        while !self.at_punct("}") && !matches!(self.peek_kind(), TokenKind::Eof) {
            while self.eat_punct(";") || self.eat_punct(",") {}
            if self.at_punct("}") {
                break;
            }
            if self.at_punct("&") && matches!(self.peek2(), TokenKind::Punct(":")) {
                self.parse_amp_state_block(owner, allow_expr, &mut attrs)?;
            } else if self.at_punct("@")
                && matches!(self.peek2(), TokenKind::Ident(w) if w == "media")
            {
                self.parse_media_style_block(owner, allow_expr, &mut reduced_motion)?;
            } else {
                let row = self.parse_one_style_row(owner, allow_expr)?;
                attrs.push(row);
            }
            self.eat_punct(";");
            self.eat_punct(",");
        }
        self.expect_punct("}")?;
        Ok((attrs, reduced_motion))
    }

    fn parse_indented_style_rows(
        &mut self,
        owner: &str,
        allow_expr: bool,
    ) -> R<(Vec<Attr>, Vec<Attr>)> {
        let mut attrs = Vec::new();
        let mut reduced_motion = Vec::new();
        self.block(|p| {
            if p.at_part() {
                p.part(&format!("`{owner}`"), !allow_expr, &mut attrs)
            } else if p.at_state() {
                p.state_part(&format!("`{owner}`"), !allow_expr, &mut attrs)
            } else if p.at_punct("&") && matches!(p.peek2(), TokenKind::Punct(":")) {
                p.parse_amp_state_block(owner, allow_expr, &mut attrs)?;
                if matches!(p.peek_kind(), TokenKind::Newline) {
                    p.next();
                }
                Ok(())
            } else if p.at_punct("@") && matches!(p.peek2(), TokenKind::Ident(w) if w == "media") {
                p.parse_media_style_block(owner, allow_expr, &mut reduced_motion)?;
                if matches!(p.peek_kind(), TokenKind::Newline) {
                    p.next();
                }
                Ok(())
            } else if allow_expr {
                while !matches!(p.peek_kind(), TokenKind::Newline | TokenKind::Eof) {
                    let row = p.parse_one_style_row(owner, true)?;
                    attrs.push(row);
                    p.eat_punct(";");
                }
                p.newline()?;
                Ok(())
            } else {
                attrs.extend(p.literal_line(owner)?);
                Ok(())
            }
        })?;
        Ok((attrs, reduced_motion))
    }

    fn parse_one_style_row(&mut self, owner: &str, allow_expr: bool) -> R<Attr> {
        let (aname, aspan) = match (self.peek_kind().clone(), self.peek2().clone()) {
            (TokenKind::Ident(n), TokenKind::Punct("=")) => (n, self.next().span),
            (TokenKind::Ident(n), TokenKind::Punct(":")) => {
                let value = match &self.tokens[(self.pos + 2).min(self.tokens.len() - 1)].kind {
                    TokenKind::Str(v) => format!("{v:?}"),
                    TokenKind::Number(v) => v.to_string(),
                    _ => "…".into(),
                };
                return self.err(
                    "syntax-expected-attr",
                    format!("`{n}:` is CSS's declaration; a line of `{owner}` is `attr=literal`: write `{n}={value}`"),
                );
            }
            (other, _) => {
                return self.err(
                    "syntax-expected-attr",
                    format!(
                        "expected `attr=value` in `{owner}`, found {}",
                        describe(&other)
                    ),
                );
            }
        };
        self.next(); // `=`
        let value = self.attr_value()?;
        let value = self.apply_physical_unit(value)?;
        self.unquoted_unit(&aname, &value)?;
        if !allow_expr {
            let timeline = matches!(aname.as_str(), "animation-timeline" | "animationTimeline")
                && matches!(value, Expr::Ident(..));
            if !timeline && !matches!(value, Expr::Number(..) | Expr::Str(..) | Expr::Bool(..)) {
                return Err(SyntaxError {
                    id: "contract-style-literal",
                    message: format!(
                        "`{aname}` in `{owner}` must be a literal: a style is constant, or add parameters `style {}(...)` for dynamic rows",
                        owner.trim_start_matches("style ")
                    ),
                    span: aspan,
                });
            }
        }
        self.record_extent(aspan);
        Ok(Attr {
            name: aname,
            value,
            span: aspan,
            written: true,
        })
    }

    fn parse_amp_state_block(
        &mut self,
        owner: &str,
        allow_expr: bool,
        attrs: &mut Vec<Attr>,
    ) -> R<()> {
        self.next(); // `&`
        let colon = self.expect_punct(":")?;
        let (state_name, sspan) = self.ident()?;
        let state = format!(":{state_name}");
        if !crate::state::STATES.contains(&state_name.as_str()) {
            return Err(SyntaxError {
                id: "syntax-state",
                message: format!(
                    "`{state}` is not a state Contract has; expected one of {}",
                    crate::state::STATES
                        .iter()
                        .map(|s| format!("`:{s}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                span: Span {
                    end_col: sspan.end_col,
                    ..colon
                },
            });
        }
        let (rows, _) = self.parse_brace_style_rows(&format!("{owner} {state}"), allow_expr)?;
        for a in rows {
            let name = crate::state::state_attr(&state, &a.name);
            attrs.push(Attr { name, ..a });
        }
        Ok(())
    }

    fn parse_media_style_block(
        &mut self,
        owner: &str,
        allow_expr: bool,
        out: &mut Vec<Attr>,
    ) -> R<()> {
        self.next(); // `@`
        self.expect_word("media")?;
        self.expect_punct("(")?;
        // Parse `(prefers-reduced-motion: reduce)` or any bounded feature pair.
        let (feat, fspan) = self.ident()?;
        self.expect_punct(":")?;
        let (val, _) = self.ident()?;
        self.expect_punct(")")?;
        if feat != "prefers-reduced-motion" || val != "reduce" {
            return Err(SyntaxError {
                id: "syntax-media-query",
                message: format!(
                    "`@media ({feat}: {val})` is not yet admitted in `style`; use `@media (prefers-reduced-motion: reduce)`"
                ),
                span: fspan,
            });
        }
        let (rows, _) = self.parse_brace_style_rows(&format!("{owner} @media"), allow_expr)?;
        out.extend(rows);
        Ok(())
    }

    /// Parse top-level `api name` shared transport group (`LLP 1217.000` D4) and lower
    /// each nested `source` into standard [`SourceDecl`] entries in `file.sources`.
    pub(super) fn parse_api_decl(&mut self, file: &mut File) -> R<()> {
        let span = self.expect_word("api")?;
        let api_name = self.named_ident(span)?;
        self.newline()?;
        let mut base_url = String::new();
        let mut shared_lines: Vec<SourceLine> = Vec::new();
        let mut endpoints: Vec<(String, Vec<Param>, TypeExpr, Vec<SourceLine>, Span)> = Vec::new();
        self.block(|p| {
            if p.at_ident("source") {
                let sspan = p.next().span;
                let ep_name = p.named_ident(sspan)?;
                p.expect_punct("(")?;
                let mut params = Vec::new();
                while !p.at_punct(")") && !matches!(p.peek_kind(), TokenKind::Eof) {
                    let (pname, pspan) = p.ident()?;
                    p.expect_punct(":")?;
                    let ty = p.type_expr()?;
                    params.push(Param {
                        name: pname,
                        ty: Some(ty),
                        span: pspan,
                    });
                    if !p.eat_punct(",") {
                        break;
                    }
                }
                p.expect_punct(")")?;
                let shape = if p.eat_punct("->") {
                    p.type_expr()?
                } else {
                    p.expect_word("as")?;
                    p.expect_word("shape")?;
                    p.type_expr()?
                };
                p.newline()?;
                let ep_lines = p.required_block(sspan, "source", |q| {
                    let (key, kspan) = q.ident()?;
                    if matches!(key.as_str(), "get" | "post" | "patch" | "put" | "delete") {
                        let TokenKind::Str(path) = q.peek_kind().clone() else {
                            return q.err(
                                "syntax-source-line",
                                format!("expected a quoted path after `{key}`"),
                            );
                        };
                        q.next();
                        if !matches!(q.peek_kind(), TokenKind::Dedent) {
                            q.newline()?;
                        }
                        Ok(SourceLine {
                            key: format!("__verb:{key}"),
                            words: vec![SourceWord::Quoted(path)],
                            span: kspan,
                        })
                    } else {
                        let mut words = Vec::new();
                        loop {
                            match q.peek_kind().clone() {
                                TokenKind::Str(s) => words.push(SourceWord::Quoted(s)),
                                TokenKind::Ident(w) => words.push(SourceWord::Bare(w)),
                                TokenKind::Number(_) => {
                                    let spelling = q.number_spelling(q.peek().span).to_owned();
                                    words.push(SourceWord::Number(spelling));
                                }
                                TokenKind::Newline | TokenKind::Eof | TokenKind::Dedent => break,
                                other => {
                                    return q.err(
                                        "syntax-source-line",
                                        format!("unexpected {} in `api` source", describe(&other)),
                                    );
                                }
                            }
                            q.next();
                        }
                        if !matches!(q.peek_kind(), TokenKind::Dedent) {
                            q.newline()?;
                        }
                        Ok(SourceLine {
                            key,
                            words,
                            span: kspan,
                        })
                    }
                })?;
                endpoints.push((ep_name, params, shape, ep_lines, sspan));
            } else {
                let (key, kspan) = p.ident()?;
                let mut words = Vec::new();
                loop {
                    match p.peek_kind().clone() {
                        TokenKind::Str(s) => words.push(SourceWord::Quoted(s)),
                        TokenKind::Ident(w) => words.push(SourceWord::Bare(w)),
                        TokenKind::Number(_) => {
                            let spelling = p.number_spelling(p.peek().span).to_owned();
                            words.push(SourceWord::Number(spelling));
                        }
                        TokenKind::Newline | TokenKind::Eof | TokenKind::Dedent => break,
                        other => {
                            return p.err(
                                "syntax-source-line",
                                format!("unexpected {} in `api` header", describe(&other)),
                            );
                        }
                    }
                    p.next();
                }
                if !matches!(p.peek_kind(), TokenKind::Dedent) {
                    p.newline()?;
                }
                if key == "url" {
                    if let Some(SourceWord::Quoted(u)) = words.first() {
                        base_url = u.trim_end_matches('/').to_string();
                    }
                } else {
                    shared_lines.push(SourceLine {
                        key,
                        words,
                        span: kspan,
                    });
                }
            }
            Ok(())
        })?;

        for (ep_name, params, shape, ep_lines, sspan) in endpoints {
            let lowered_name = format!("{api_name}__{ep_name}");
            let mut merged_lines = Vec::new();
            let mut has_url = false;
            let mut has_method = false;
            for line in ep_lines {
                if let Some(verb) = line.key.strip_prefix("__verb:") {
                    let path = match line.words.first() {
                        Some(SourceWord::Quoted(p)) => p.as_str(),
                        _ => "",
                    };
                    let full_url = if path.starts_with("http://") || path.starts_with("https://") {
                        path.to_string()
                    } else if path.starts_with('/') {
                        format!("{base_url}{path}")
                    } else if base_url.is_empty() {
                        path.to_string()
                    } else {
                        format!("{base_url}/{path}")
                    };
                    merged_lines.push(SourceLine {
                        key: "url".into(),
                        words: vec![SourceWord::Quoted(full_url)],
                        span: line.span,
                    });
                    has_url = true;
                    let upper = verb.to_ascii_uppercase();
                    if upper != "GET" {
                        merged_lines.push(SourceLine {
                            key: "method".into(),
                            words: vec![SourceWord::Quoted(upper)],
                            span: line.span,
                        });
                        has_method = true;
                    }
                } else {
                    if line.key == "url" {
                        has_url = true;
                    }
                    if line.key == "method" {
                        has_method = true;
                    }
                    merged_lines.push(line);
                }
            }
            if !has_url && !base_url.is_empty() {
                merged_lines.insert(
                    0,
                    SourceLine {
                        key: "url".into(),
                        words: vec![SourceWord::Quoted(base_url.clone())],
                        span: sspan,
                    },
                );
            }
            for sh in &shared_lines {
                if sh.key == "method" && has_method {
                    continue;
                }
                if sh.key != "header" && merged_lines.iter().any(|l| l.key == sh.key) {
                    continue;
                }
                merged_lines.push(sh.clone());
            }
            self.names
                .vnext_mut()
                .api_aliases
                .insert((api_name.clone(), ep_name), lowered_name.clone());
            self.names
                .vnext_mut()
                .source_shapes
                .insert(lowered_name.clone(), shape.clone());
            file.sources.push(SourceDecl {
                name: lowered_name,
                params,
                profile: SourceProfile::Shape,
                shape,
                lines: merged_lines,
                span: sspan,
            });
        }
        Ok(())
    }

    /// Resolve `api.endpoint` or plain `sourceName` in a `resource` or `send`.
    pub(super) fn parse_source_target(&mut self, owner: Span) -> R<String> {
        let first = self.source_ident(owner)?;
        if self.eat_punct(".") {
            let (ep, _) = self.ident()?;
            if let Some(lowered) = self
                .names
                .vnext()
                .and_then(|v| v.api_aliases.get(&(first.clone(), ep.clone())))
                .cloned()
            {
                Ok(lowered)
            } else {
                Ok(format!("{first}__{ep}"))
            }
        } else {
            Ok(first)
        }
    }

    /// Parse top-level compile-time assertion `assert lhs === rhs` or `assert expr`.
    pub(super) fn parse_assert_decl(&mut self) -> R<()> {
        let span = self.expect_word("assert")?;
        let lhs = self.expr_for_assert()?;
        let rhs = if self.at_punct("==")
            && matches!(self.peek2(), TokenKind::Punct("="))
            && self.tokens[self.pos + 1].span.line == self.peek().span.line
            && self.tokens[self.pos + 1].span.col == self.peek().span.end_col
        {
            self.next(); // `==`
            self.next(); // `=`
            Some(self.expr()?)
        } else {
            None
        };
        self.newline()?;
        self.names
            .vnext_mut()
            .asserts
            .push(AssertDecl { lhs, rhs, span });
        Ok(())
    }

    /// Parse LHS of `assert` stopping cleanly before `===` (`==` + `=`).
    fn expr_for_assert(&mut self) -> R<Expr> {
        // Parse at precedence above `==` (prec 4) so `===` isn't eaten as `==` refusal.
        let mut left = self.binary(4)?;
        // Allow ordinary `==`/`!=`/`&&`/`||` only when NOT touching `===`.
        if self.at_punct("==")
            && matches!(self.peek2(), TokenKind::Punct("="))
            && self.tokens[self.pos + 1].span.line == self.peek().span.line
            && self.tokens[self.pos + 1].span.col == self.peek().span.end_col
        {
            return Ok(left);
        }
        // Otherwise finish parsing a normal boolean expression starting from `left`.
        loop {
            let op = match self.peek_kind() {
                TokenKind::Punct("==") => BinOp::Eq,
                TokenKind::Punct("!=") => BinOp::Ne,
                TokenKind::Punct("&&") => BinOp::And,
                TokenKind::Ident(w) if w == "and" => BinOp::And,
                TokenKind::Punct("||") => BinOp::Or,
                TokenKind::Ident(w) if w == "or" => BinOp::Or,
                _ => break,
            };
            self.next();
            let right = self.binary(4)?;
            let sp = left.span();
            left = Expr::Binary(op, Box::new(left), Box::new(right), sp);
        }
        Ok(left)
    }

    /// Parse top-level source-resident preview:
    /// `preview "Cart · Empty" (scheme="dark", text-scale=1.5)` + indented or `{ ... }` body.
    pub(super) fn parse_preview_decl(&mut self) -> R<()> {
        let span = self.expect_word("preview")?;
        let TokenKind::Str(name) = self.peek_kind().clone() else {
            return self.err(
                "syntax-expected",
                "expected a quoted preview name, e.g. `preview \"Cart · Empty\"`",
            );
        };
        self.next();
        let mut options = Vec::new();
        if self.at_punct("(") {
            let mut dummy = Vec::new();
            self.parse_paren_element_args("preview", &mut dummy, &mut options)?;
        }
        let body = if self.at_punct("{") {
            let b = self.brace_view_block()?;
            if matches!(self.peek_kind(), TokenKind::Newline) {
                self.next();
            }
            b
        } else {
            self.newline()?;
            self.view_block()?
        };
        self.names.vnext_mut().previews.push(PreviewDecl {
            name,
            options,
            body,
            span,
        });
        Ok(())
    }

    /// Parse top-level capability-closed header:
    /// `app Notes uses [http("https://notes.example"), routes, timers]`
    pub(super) fn parse_app_decl(&mut self) -> R<()> {
        let span = self.expect_word("app")?;
        let root = self.named_ident(span)?;
        let mut capabilities = Vec::new();
        if self.at_ident("uses") {
            self.next();
            self.expect_punct("[")?;
            while !self.at_punct("]") && !matches!(self.peek_kind(), TokenKind::Eof) {
                let (cap, cspan) = self.ident()?;
                match cap.as_str() {
                    "http" => {
                        self.expect_punct("(")?;
                        let TokenKind::Str(origin) = self.peek_kind().clone() else {
                            return self.err(
                                "syntax-expected",
                                "`http(...)` expects a quoted origin URL, e.g. `http(\"https://notes.example\")`",
                            );
                        };
                        self.next();
                        self.expect_punct(")")?;
                        capabilities.push(AppCapability::Http(origin, cspan));
                    }
                    "routes" => capabilities.push(AppCapability::Routes(cspan)),
                    "timers" => capabilities.push(AppCapability::Timers(cspan)),
                    "storage" => capabilities.push(AppCapability::Storage(cspan)),
                    other => capabilities.push(AppCapability::Named(other.to_string(), cspan)),
                }
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct("]")?;
        }
        self.newline()?;
        let vn = self.names.vnext_mut();
        if let Some(first) = &vn.app {
            return duplicate("app", &root, span, first.span);
        }
        vn.app = Some(AppDecl {
            root,
            capabilities,
            span,
        });
        Ok(())
    }
}
