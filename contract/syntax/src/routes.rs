//! @ref LLP 1038 D2/D3, LLP 1209 D2 — indentation is parentage; declarative typed route syntax,
//! route-scoped typed query params, static redirects, and synchronous `when ... else redirect` guards.

use super::*;

fn syntax_err(id: &'static str, message: impl Into<String>, span: Span) -> SyntaxError {
    SyntaxError {
        id,
        message: message.into(),
        span,
    }
}

fn parse_param_kind(name: &str) -> RouteParamKindAst {
    match name {
        "string" => RouteParamKindAst::Text,
        "uint" => RouteParamKindAst::SafeUint,
        "int" => RouteParamKindAst::SafeInt,
        "bool" => RouteParamKindAst::Bool,
        other => RouteParamKindAst::Enum(other.to_owned()),
    }
}

/// Split inline `:name: type` annotations out of a quoted route pattern string
/// (e.g. `"/notes/:id: uint"` -> `("/notes/:id", [RoutePathParamDecl { name: "id", kind: SafeUint }])`).
fn normalize_typed_pattern(raw: &str, span: Span) -> R<(String, Vec<RoutePathParamDecl>)> {
    if !raw.contains(':') {
        return Ok((raw.to_owned(), Vec::new()));
    }
    let mut normalized = String::with_capacity(raw.len());
    let mut typed = Vec::new();
    let leading_slash = raw.starts_with('/');
    let mut first = true;
    for seg in raw.split('/') {
        if first && leading_slash && seg.is_empty() {
            first = false;
            continue;
        }
        first = false;
        if leading_slash || !normalized.is_empty() {
            normalized.push('/');
        }
        if let Some(rest) = seg.strip_prefix(':') {
            if let Some((param_name, raw_ty)) = rest.split_once(':') {
                let param_name = param_name.trim();
                let raw_ty = raw_ty.trim();
                if param_name.is_empty() || raw_ty.is_empty() {
                    return Err(syntax_err(
                        "syntax-route-param",
                        format!("malformed typed route parameter `{seg}`: expected `:name: type`"),
                        span,
                    ));
                }
                normalized.push(':');
                normalized.push_str(param_name);
                typed.push(RoutePathParamDecl {
                    name: param_name.to_owned(),
                    kind: parse_param_kind(raw_ty),
                    span,
                });
                continue;
            }
        }
        normalized.push_str(seg);
    }
    if normalized.is_empty() && leading_slash {
        normalized.push('/');
    }
    Ok((normalized, typed))
}

impl Parser<'_> {
    pub(super) fn routes_decl(&mut self) -> R<RoutesDecl> {
        let span = self.expect_word("routes")?;
        let slot = self.named_ident(span)?;
        let mut fields = Vec::new();
        self.attr_line(&mut Vec::new(), &mut fields, true, None)?;
        let mut rows = Vec::new();
        let mut redirects = Vec::new();
        self.block_or_brace(|p| p.route_or_redirect_line(None, &mut rows, &mut redirects))?;
        Ok(RoutesDecl {
            slot,
            fields,
            rows,
            redirects,
            span,
        })
    }

    fn parse_route_query_params(&mut self, query_params: &mut Vec<RouteQueryParamDecl>) -> R<()> {
        if self.peek_kind() != &TokenKind::Punct("?") {
            return Ok(());
        }
        self.next();
        loop {
            let qspan = self.peek().span;
            let qname = self.named_ident(qspan)?;
            let kind = if self.peek_kind() == &TokenKind::Punct(":") {
                self.next();
                let ty_word = self.named_ident(qspan)?;
                parse_param_kind(&ty_word)
            } else {
                RouteParamKindAst::Text
            };
            let mut identity = false;
            if self.at_ident("identity") {
                self.next();
                identity = true;
            }
            let default_value = if self.peek_kind() == &TokenKind::Punct("=") {
                self.next();
                Some(self.parse_query_default(qspan)?)
            } else {
                None
            };
            if !identity && self.at_ident("identity") {
                self.next();
                identity = true;
            }
            query_params.push(RouteQueryParamDecl {
                name: qname,
                kind,
                default_value,
                identity,
                span: qspan,
            });
            if self.peek_kind() == &TokenKind::Punct("&") {
                self.next();
            } else {
                break;
            }
        }
        Ok(())
    }

    fn parse_route_guard_line(&mut self, row: &mut RouteDecl) -> R<()> {
        let span = self.peek().span;
        self.next();
        let condition = self.expr()?;
        if !self.at_ident("else") {
            return Err(syntax_err(
                "syntax-route-guard",
                "expected `else redirect <targetRoute>` after `when <condition>`",
                self.peek().span,
            ));
        }
        self.next();
        if !self.at_ident("redirect") {
            return Err(syntax_err(
                "syntax-route-guard",
                "expected `redirect <targetRoute>` after `else` in route guard",
                self.peek().span,
            ));
        }
        self.next();
        let redirect_to = self.named_ident(span)?;
        self.item_end()?;
        if row.guard.is_some() {
            return Err(syntax_err(
                "syntax-route-guard",
                "a route may declare at most one `when ... else redirect` guard",
                span,
            ));
        }
        row.guard = Some(RouteGuardDecl {
            condition,
            redirect_to,
            span,
        });
        Ok(())
    }

    fn route_or_redirect_line(
        &mut self,
        parent: Option<usize>,
        rows: &mut Vec<RouteDecl>,
        redirects: &mut Vec<RouteRedirectDecl>,
    ) -> R<()> {
        if self.at_ident("redirect") {
            let span = self.peek().span;
            self.next();
            let raw_from = self.str_lit("a redirect source pattern")?;
            let (from_pattern, typed_params) = normalize_typed_pattern(&raw_from, span)?;
            if self.peek_kind() == &TokenKind::Punct("->") {
                self.next();
            } else {
                return Err(syntax_err(
                    "syntax-route-redirect",
                    "expected `-> <targetRoute>` after redirect pattern",
                    self.peek().span,
                ));
            }
            let to_route = self.named_ident(span)?;
            let mut status = 302u32;
            let mut attrs = Vec::new();
            self.attr_line(&mut Vec::new(), &mut attrs, true, None)?;
            for a in attrs {
                if a.name == "status" {
                    if let Expr::Number(n, _) = a.value {
                        status = n as u32;
                    } else {
                        return Err(syntax_err(
                            "syntax-route-redirect",
                            "`status=` on `redirect` takes an HTTP status number (301, 302, 307, 308)",
                            a.span,
                        ));
                    }
                } else {
                    return Err(syntax_err(
                        "syntax-route-redirect",
                        format!("unknown field `{}` on `redirect`", a.name),
                        a.span,
                    ));
                }
            }
            self.item_end()?;
            redirects.push(RouteRedirectDecl {
                from_pattern,
                typed_params,
                to_route,
                status,
                span,
            });
            return Ok(());
        }

        let span = self.peek().span;
        let tab = self.at_ident("tab");
        if tab {
            self.next();
        }
        let name = self.named_ident(span)?;
        let notfound = name == "notfound" && !tab;
        let (pattern, path_params) = if notfound {
            (String::new(), Vec::new())
        } else {
            let raw = self.str_lit("a route pattern")?;
            normalize_typed_pattern(&raw, span)?
        };
        // Optional route-scoped typed query params: `?edit: bool = false & sort: string = "relevance"`
        let mut query_params = Vec::new();
        self.parse_route_query_params(&mut query_params)?;
        // Optional presentation / split modifiers (`split`, `modal`, `fullscreen`,
        // `modal-on-compact`, or `modalOnCompact`). Reject duplicate `split` or duplicate
        // presentation modifiers in syntax while letting `split modal` reach type-checking
        // (`route-split-modal`, `LLP 1212.000` D2, `LLP 1212.002` D1).
        let mut split = false;
        let mut presentation: Option<String> = None;
        loop {
            match (self.peek_kind(), self.peek2()) {
                (TokenKind::Ident(w), k2) if w == "split" && k2 != &TokenKind::Punct("=") => {
                    if split {
                        return Err(syntax_err(
                            "syntax-route-presentation",
                            format!("duplicate `split` modifier on route `{name}`"),
                            self.peek().span,
                        ));
                    }
                    split = true;
                    self.next();
                }
                (TokenKind::Ident(w), k2)
                    if matches!(
                        w.as_str(),
                        "modal" | "fullscreen" | "modal-on-compact" | "modalOnCompact"
                    ) && k2 != &TokenKind::Punct("=") =>
                {
                    let word = if w == "modalOnCompact" {
                        "modal-on-compact".to_owned()
                    } else {
                        w.clone()
                    };
                    if let Some(prev) = &presentation {
                        return Err(syntax_err(
                            "syntax-route-presentation",
                            format!(
                                "route `{name}` cannot combine presentation `{prev}` with `{word}`"
                            ),
                            self.peek().span,
                        ));
                    }
                    presentation = Some(word);
                    self.next();
                }
                _ => break,
            }
        }
        // Optional screen component binding (UpperCamelCase identifier, not `name=value`).
        let component = match (self.peek_kind(), self.peek2()) {
            (TokenKind::Ident(w), k2)
                if w.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    && k2 != &TokenKind::Punct("=") =>
            {
                Some(self.named_ident(span)?)
            }
            _ => None,
        };
        // @ref LLP 1048.003 D5 — `name=value` policy and route fields, as attributes.
        // Also accept an UpperCamelCase screen component written AFTER `render=build` / `pages=...`
        // (e.g. `article "/articles/:slug" render=build pages=... ArticlePage`, `LLP 1235` D1/D5).
        let mut fields = Vec::new();
        let mut positionals = Vec::new();
        self.attr_line(&mut positionals, &mut fields, false, None)?;
        let mut component = component;
        for pos in positionals {
            if component.is_none() {
                if let Expr::Ident(ref name, _) = pos {
                    if name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                        component = Some(name.clone());
                        continue;
                    }
                }
            }
            return Err(syntax_err(
                "syntax-expected",
                "unexpected positional expression on route line; expected `name=value` attributes or a screen component name",
                pos.span(),
            ));
        }
        let index = rows.len();
        rows.push(RouteDecl {
            name,
            pattern,
            parent,
            tab,
            notfound,
            split,
            presentation,
            component,
            path_params,
            query_params,
            guard: None,
            fields,
            span,
        });
        // Optional leading clauses (`?query`, `name=value`, `when ... else redirect`)
        // strictly before any child routes or `redirect` rows (`LLP 1212.002` D1, `1223.000` D2).
        let mut saw_child = false;
        let parse_child = |p: &mut Self| -> R<()> {
            let line_span = p.peek().span;
            if p.peek_kind() == &TokenKind::Punct("?") {
                if saw_child {
                    return Err(syntax_err(
                        "syntax-route-clause-order",
                        "indented `?query` clauses must appear before child routes",
                        line_span,
                    ));
                }
                p.parse_route_query_params(&mut rows[index].query_params)?;
                p.item_end()?;
                return Ok(());
            }
            if matches!(
                (p.peek_kind(), p.peek2()),
                (TokenKind::Ident(_), TokenKind::Punct("="))
            ) {
                if saw_child {
                    return Err(syntax_err(
                        "syntax-route-clause-order",
                        "indented `field=value` route clauses must appear before child routes",
                        line_span,
                    ));
                }
                let mut extra = Vec::new();
                p.attr_line(&mut Vec::new(), &mut extra, true, None)?;
                p.item_end()?;
                for a in extra {
                    if rows[index].fields.iter().any(|prev| prev.name == a.name) {
                        return Err(syntax_err(
                            "syntax-duplicate-attr",
                            format!(
                                "duplicate `{}=` attribute on route `{}`",
                                a.name, rows[index].name
                            ),
                            a.span,
                        ));
                    }
                    rows[index].fields.push(a);
                }
                return Ok(());
            }
            if p.at_ident("when") {
                if saw_child {
                    return Err(syntax_err(
                        "syntax-route-clause-order",
                        "route `when` guards must appear before child routes",
                        line_span,
                    ));
                }
                return p.parse_route_guard_line(&mut rows[index]);
            }
            saw_child = true;
            p.route_or_redirect_line(Some(index), rows, redirects)
        };
        if self.at_punct("{") {
            self.block_or_brace(parse_child)?;
        } else {
            self.eat_block_colon();
            self.item_end()?;
            if matches!(self.peek_kind(), TokenKind::Indent) {
                self.block(parse_child)?;
            }
        }
        Ok(())
    }

    fn parse_query_default(&mut self, span: Span) -> R<String> {
        match self.peek_kind().clone() {
            TokenKind::Str(s) => {
                self.next();
                Ok(s)
            }
            TokenKind::Number(n) => {
                self.next();
                Ok(if n.fract() == 0.0 {
                    format!("{}", n as i64)
                } else {
                    n.to_string()
                })
            }
            TokenKind::Punct("-") => {
                self.next();
                if let TokenKind::Number(n) = self.peek_kind().clone() {
                    self.next();
                    Ok(if n.fract() == 0.0 {
                        format!("-{}", n as i64)
                    } else {
                        format!("-{n}")
                    })
                } else {
                    Err(syntax_err(
                        "syntax-route-query",
                        "expected a numeric default after `-`",
                        span,
                    ))
                }
            }
            TokenKind::Ident(w) => {
                self.next();
                Ok(w)
            }
            _ => Err(syntax_err(
                "syntax-route-query",
                "expected a literal default value (`\"...\"`, number, `true`, `false`, or enum variant)",
                span,
            )),
        }
    }
}
