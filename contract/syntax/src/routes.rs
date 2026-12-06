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
        self.newline()?;
        let mut rows = Vec::new();
        let mut redirects = Vec::new();
        self.block(|p| p.route_or_redirect_line(None, &mut rows, &mut redirects))?;
        Ok(RoutesDecl {
            slot,
            fields,
            rows,
            redirects,
            span,
        })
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
            self.newline()?;
            redirects.push(RouteRedirectDecl {
                from_pattern,
                typed_params,
                to_route,
                status,
                span,
            });
            return Ok(());
        }

        if let Some(parent_idx) = parent {
            if self.at_ident("when") {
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
                self.newline()?;
                if rows[parent_idx].guard.is_some() {
                    return Err(syntax_err(
                        "syntax-route-guard",
                        "a route may declare at most one `when ... else redirect` guard",
                        span,
                    ));
                }
                rows[parent_idx].guard = Some(RouteGuardDecl {
                    condition,
                    redirect_to,
                    span,
                });
                return Ok(());
            }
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
        if self.peek_kind() == &TokenKind::Punct("?") {
            self.next();
            loop {
                let qspan = self.peek().span;
                let qname = self.named_ident(qspan)?;
                let kind = if self.peek_kind() == &TokenKind::Punct(":") {
                    self.next();
                    let (ty_word, ty_span) = self.parse_qualified_type_name()?;
                    self.names.names.insert(qspan, ty_span);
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
        }
        // Optional presentation keyword (`modal`, `fullscreen`, `modal-on-compact`, or `modalOnCompact`),
        // only when not `name=value`.
        let presentation = match (self.peek_kind(), self.peek2()) {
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
                self.next();
                Some(word)
            }
            _ => None,
        };
        // Optional screen component binding (UpperCamelCase identifier, optionally qualified
        // `Ns.Screen`, not `name=value`).
        let component = match (self.peek_kind(), self.peek2()) {
            (TokenKind::Ident(w), k2)
                if w.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    && k2 != &TokenKind::Punct("=") =>
            {
                let (comp_name, comp_span) = self.parse_qualified_type_name()?;
                self.names.names.insert(span, comp_span);
                Some(comp_name)
            }
            _ => None,
        };
        // @ref LLP 1048.003 D5 — `name=value` policy and route fields, as attributes.
        let mut fields = Vec::new();
        self.attr_line(&mut Vec::new(), &mut fields, true, None)?;
        self.newline()?;
        let index = rows.len();
        rows.push(RouteDecl {
            name,
            pattern,
            parent,
            tab,
            notfound,
            presentation,
            component,
            path_params,
            query_params,
            guard: None,
            fields,
            span,
        });
        self.block(|p| p.route_or_redirect_line(Some(index), rows, redirects))?;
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
