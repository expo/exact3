//! Top-level and component-member declarations for bounded TSX.

use super::{PResult, Parser};
use crate::compile::{RouteMeta, RoutePresentation};
use crate::error::TsxError;
use crate::lexer::TokenKind;
use contract_syntax::{
    Action, Attr, Binding, Component, EnumDecl, Expr, Field, FnDecl, IdCarrier, MutationDecl,
    MutationMode, Param, Persist, Placeholder, ResourceDecl, RouteDecl, RoutesDecl, ShapeDecl,
    SourceDecl, SourceLine, SourceWord, Stmt, StyleDecl, Task, TaskKind, TypeExpr, VariantDecl,
};

impl<'a> Parser<'a> {
    pub(super) fn parse_type(&mut self) -> PResult<TypeExpr> {
        let tok = self.peek().clone();
        let mut ty = match &tok.kind {
            TokenKind::Ident(name) => {
                let name = name.clone();
                let span = tok.span;
                self.check_refused_keyword(&name, span)?;
                self.advance();
                if name == "option" || name == "Option" {
                    self.expect(TokenKind::Lt, "<")?;
                    let inner = self.parse_type()?;
                    self.expect(TokenKind::Gt, ">")?;
                    TypeExpr::Option(Box::new(inner), span)
                } else if name == "Id" && matches!(self.peek().kind, TokenKind::Lt) {
                    self.expect(TokenKind::Lt, "<")?;
                    let (entity, _) = self.expect_ident("Id entity name")?;
                    let carrier = if self.eat(TokenKind::Comma).is_some() {
                        let (c, cspan) = self.expect_ident("Id carrier")?;
                        match c.as_str() {
                            "string" => IdCarrier::String,
                            "number" => IdCarrier::Number,
                            _ => return Err(TsxError::new(
                                "tsx-invalid-id-carrier",
                                format!("unknown Id carrier `{c}`"),
                                "use `string` or `number` (or omit `Id<...>` in ordinary app code)",
                                cspan,
                            )),
                        }
                    } else {
                        IdCarrier::String
                    };
                    self.expect(TokenKind::Gt, ">")?;
                    TypeExpr::Id(entity, carrier, span)
                } else if name == "enum" && matches!(self.peek().kind, TokenKind::Lt) {
                    self.expect(TokenKind::Lt, "<")?;
                    let mut values = Vec::new();
                    while !matches!(self.peek().kind, TokenKind::Gt | TokenKind::Eof) {
                        let (val, _) = self.expect_str("enum value")?;
                        values.push(val);
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    self.expect(TokenKind::Gt, ">")?;
                    TypeExpr::Enum(values, span)
                } else {
                    let canonical = match name.as_str() {
                        "boolean" => "bool".to_owned(),
                        _ => name,
                    };
                    TypeExpr::Named(canonical, span)
                }
            }
            _ => return Err(TsxError::new(
                "tsx-expected-type",
                format!("expected type expression, found `{:?}`", tok.kind),
                "write `string`, `number`, `bool`, `option<T>`, `T[]`, or a declared shape/enum",
                tok.span,
            )),
        };
        while self.eat(TokenKind::LBracket).is_some() {
            let span = ty.span();
            self.expect(TokenKind::RBracket, "]")?;
            ty = TypeExpr::List(Box::new(ty), span);
        }
        Ok(ty)
    }

    pub(super) fn parse_shape(&mut self) -> PResult<ShapeDecl> {
        let span = self.advance().span; // `shape` or `interface`
        let (name, _) = self.expect_ident("shape name")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut fields = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (fname, fspan) = self.expect_ident("field name")?;
            self.expect(TokenKind::Colon, ":")?;
            let ty = self.parse_type()?;
            fields.push(Field {
                name: fname,
                ty,
                span: fspan,
            });
            if self.eat(TokenKind::Semi).is_none() {
                self.eat(TokenKind::Comma);
            }
        }
        self.expect(TokenKind::RBrace, "}")?;
        Ok(ShapeDecl { name, fields, span })
    }

    pub(super) fn parse_enum(&mut self) -> PResult<EnumDecl> {
        let span = self.advance().span; // `enum`
        let (name, _) = self.expect_ident("enum name")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut variants = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (vname, vspan) = self.expect_ident("enum variant")?;
            let mut fields = Vec::new();
            if self.eat(TokenKind::LParen).is_some() {
                while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                    let (fname, fspan) = self.expect_ident("variant field name")?;
                    self.expect(TokenKind::Colon, ":")?;
                    let ty = self.parse_type()?;
                    fields.push(Field {
                        name: fname,
                        ty,
                        span: fspan,
                    });
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, ")")?;
            }
            variants.push(VariantDecl {
                name: vname,
                fields,
                span: vspan,
            });
            if self.eat(TokenKind::Comma).is_none() {
                self.eat(TokenKind::Semi);
            }
        }
        self.expect(TokenKind::RBrace, "}")?;
        Ok(EnumDecl {
            name,
            variants,
            span,
        })
    }

    pub(super) fn parse_params(&mut self, require_types: bool) -> PResult<(Vec<Param>, bool)> {
        self.expect(TokenKind::LParen, "(")?;
        let mut params = Vec::new();
        let mut has_slot = false;
        while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
            if matches!(self.peek().kind, TokenKind::DotDotDot) {
                let span = self.peek().span;
                return Err(TsxError::new(
                    "tsx-no-dynamic-spread",
                    "rest/spread parameters `...` are outside the static bounded-TSX subset",
                    "declare every prop or parameter explicitly with its static type",
                    span,
                ));
            }
            let (name, span) = self.expect_ident("parameter name")?;
            let optional = self.eat(TokenKind::Question).is_some();
            let ty = if self.eat(TokenKind::Colon).is_some() {
                if name == "children" && self.at_ident("Slot") {
                    self.advance();
                    has_slot = true;
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                    continue;
                }
                Some(self.parse_type()?)
            } else if require_types {
                return Err(TsxError::new(
                    "tsx-missing-type",
                    format!("parameter `{name}` requires a static type annotation"),
                    format!("annotate `{name}: string` (or its declared type)"),
                    span,
                ));
            } else {
                None
            };
            let _ = optional;
            params.push(Param { name, ty, span });
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        self.expect(TokenKind::RParen, ")")?;
        Ok((params, has_slot))
    }

    pub(super) fn parse_source(&mut self) -> PResult<SourceDecl> {
        let span = self.advance().span; // `source`
        let (name, _) = self.expect_ident("source name")?;
        let (params, _) = self.parse_params(true)?;
        if self.eat_ident("as").is_some() {
            self.eat_ident("shape");
        } else {
            self.expect(TokenKind::Colon, ":")?;
        }
        let shape = self.parse_type()?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut lines = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (key, lspan) = self.expect_ident("source directive")?;
            self.eat(TokenKind::Colon);
            let mut words = Vec::new();
            while !matches!(
                self.peek().kind,
                TokenKind::Semi | TokenKind::RBrace | TokenKind::Eof
            ) {
                let tok = self.advance();
                match tok.kind {
                    TokenKind::Str(s) => words.push(SourceWord::Quoted(s)),
                    TokenKind::Ident(s) => words.push(SourceWord::Bare(s)),
                    TokenKind::Number(_, raw) => words.push(SourceWord::Number(raw)),
                    other => {
                        return Err(TsxError::new(
                            "tsx-invalid-source-word",
                            format!("unexpected token `{other:?}` in `source` line `{key}`"),
                            "use a string literal, bare keyword, or number",
                            tok.span,
                        ))
                    }
                }
            }
            self.eat_semi();
            lines.push(SourceLine {
                key,
                words,
                span: lspan,
            });
        }
        self.expect(TokenKind::RBrace, "}")?;
        Ok(SourceDecl {
            name,
            params,
            shape,
            lines,
            span,
        })
    }

    pub(super) fn parse_style(&mut self) -> PResult<StyleDecl> {
        let span = self.advance().span; // `style`
        let (name, _) = self.expect_ident("style name")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut attrs = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (raw_name, aspan) = self.parse_hyphenated_ident("style attribute")?;
            let canonical = super::jsx::canonical_attr_name(&raw_name);
            if self.eat(TokenKind::Colon).is_none() {
                self.expect(TokenKind::Eq, "=")?;
            }
            let value = self.parse_expr()?;
            self.eat_semi();
            self.eat(TokenKind::Comma);
            attrs.push(Attr {
                name: canonical,
                value,
                span: aspan,
                written: true,
            });
        }
        self.expect(TokenKind::RBrace, "}")?;
        Ok(StyleDecl { name, attrs, span })
    }

    pub(super) fn parse_fn(&mut self) -> PResult<FnDecl> {
        let span = self.advance().span; // `fn`
        let (name, _) = self.expect_ident("function name")?;
        let (params, _) = self.parse_params(true)?;
        self.expect(TokenKind::Colon, ":")?;
        let ret = self.parse_type()?;
        let body = if self.eat(TokenKind::Eq).is_some() {
            let expr = self.parse_expr()?;
            self.eat_semi();
            expr
        } else {
            self.expect(TokenKind::LBrace, "{")?;
            self.eat_ident("return");
            let expr = self.parse_expr()?;
            self.eat_semi();
            self.expect(TokenKind::RBrace, "}")?;
            expr
        };
        Ok(FnDecl {
            name,
            params,
            ret,
            body,
            span,
        })
    }

    pub(super) fn parse_routes(&mut self) -> PResult<RoutesDecl> {
        let span = self.advance().span; // `routes`
        let (slot, _) = self.expect_ident("router slot name")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut rows = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            self.parse_route_row(None, &mut rows)?;
        }
        self.expect(TokenKind::RBrace, "}")?;
        Ok(RoutesDecl { slot, rows, span })
    }

    fn parse_route_row(&mut self, parent: Option<usize>, rows: &mut Vec<RouteDecl>) -> PResult<()> {
        let span = self.peek().span;
        let tab = self.eat_ident("tab").is_some();
        let mut presentation = RoutePresentation::Push;
        if self.eat_ident("sheet").is_some() {
            presentation = RoutePresentation::Sheet;
        } else if self.eat_ident("fullScreen").is_some() {
            presentation = RoutePresentation::FullScreen;
        }
        let (name, _) = self.expect_ident("route name")?;
        let notfound = name == "notfound" && !tab;
        let pattern = if notfound {
            String::new()
        } else {
            self.expect_str("route pattern")?.0
        };
        let mut fields = Vec::new();
        let mut back_guarded = false;
        let mut redirect = None;
        while !matches!(
            self.peek().kind,
            TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace | TokenKind::Eof
        ) {
            let (fname, fspan) = self.expect_ident("route option")?;
            if fname == "backGuarded" {
                if self.eat(TokenKind::Eq).is_some() {
                    let expr = self.parse_expr()?;
                    back_guarded = !matches!(expr, Expr::Bool(false, _));
                } else {
                    back_guarded = true;
                }
                continue;
            }
            if fname == "sheet" {
                presentation = RoutePresentation::Sheet;
                continue;
            }
            if fname == "fullScreen" {
                presentation = RoutePresentation::FullScreen;
                continue;
            }
            if fname == "redirect" {
                self.expect(TokenKind::Eq, "=")?;
                redirect = Some(self.expect_str("redirect target")?.0);
                continue;
            }
            self.expect(TokenKind::Eq, "=")?;
            let value = self.parse_expr()?;
            fields.push(Attr {
                name: fname,
                value,
                span: fspan,
                written: true,
            });
        }
        let index = rows.len();
        self.route_meta.push(RouteMeta {
            name: name.clone(),
            presentation,
            back_guarded,
            redirect,
        });
        rows.push(RouteDecl {
            name,
            pattern,
            parent,
            tab,
            notfound,
            fields,
            span,
        });
        if self.eat(TokenKind::LBrace).is_some() {
            while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                self.parse_route_row(Some(index), rows)?;
            }
            self.expect(TokenKind::RBrace, "}")?;
        } else {
            self.eat_semi();
        }
        Ok(())
    }

    pub(super) fn parse_component(&mut self) -> PResult<Component> {
        let span = self.advance().span; // `component` or `function`
        let (name, _) = self.expect_ident("component name")?;
        let (props, mut slot) = if matches!(self.peek().kind, TokenKind::LParen) {
            self.parse_params(true)?
        } else {
            (Vec::new(), false)
        };
        if self.eat_ident("slot").is_some() {
            slot = true;
        }
        self.expect(TokenKind::LBrace, "{")?;
        let mut comp = Component {
            name,
            props,
            slot,
            span,
            ..Component::default()
        };
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let tok = self.peek().clone();
            match &tok.kind {
                TokenKind::Ident(word) => match word.as_str() {
                    "slot" => {
                        self.advance();
                        comp.slot = true;
                        self.eat_semi();
                    }
                    "inject" => {
                        self.advance();
                        let (iname, ispan) = self.expect_ident("inject name")?;
                        self.expect(TokenKind::Colon, ":")?;
                        let ty = self.parse_type()?;
                        comp.injects.push(Param {
                            name: iname,
                            ty: Some(ty),
                            span: ispan,
                        });
                        self.eat_semi();
                    }
                    "provide" => {
                        let pspan = self.advance().span;
                        let (pname, nspan) = self.expect_ident("provide name")?;
                        let expr = if self.eat(TokenKind::Eq).is_some() {
                            self.parse_expr()?
                        } else {
                            Expr::Ident(pname.clone(), nspan)
                        };
                        comp.provides.push(Binding {
                            name: pname,
                            expr,
                            span: pspan,
                        });
                        self.eat_semi();
                    }
                    "state" => {
                        let sspan = self.advance().span;
                        let (sname, _) = self.expect_ident("state name")?;
                        self.expect(TokenKind::Eq, "=")?;
                        let expr = self.parse_expr()?;
                        if let Some(pspan) = self.eat_ident("persist") {
                            comp.persist.push(Persist {
                                name: sname.clone(),
                                span: pspan,
                            });
                        }
                        comp.states.push(Binding {
                            name: sname,
                            expr,
                            span: sspan,
                        });
                        self.eat_semi();
                    }
                    "derive" => {
                        let dspan = self.advance().span;
                        let (dname, _) = self.expect_ident("derive name")?;
                        self.expect(TokenKind::Eq, "=")?;
                        let expr = self.parse_expr()?;
                        comp.derives.push(Binding {
                            name: dname,
                            expr,
                            span: dspan,
                        });
                        self.eat_semi();
                    }
                    "resource" => {
                        let res = self.parse_resource()?;
                        comp.resources.push(res);
                    }
                    "mutation" => {
                        let mut_decl = self.parse_mutation()?;
                        comp.mutations.push(mut_decl);
                    }
                    "action" => {
                        let action = self.parse_action()?;
                        comp.actions.push(action);
                    }
                    "task" => {
                        let task = self.parse_task()?;
                        comp.tasks.push(task);
                    }
                    "return" => {
                        self.advance();
                        let paren = self.eat(TokenKind::LParen).is_some();
                        let nodes = self.parse_jsx_root()?;
                        if paren {
                            self.expect(TokenKind::RParen, ")")?;
                        }
                        self.eat_semi();
                        comp.view = nodes;
                    }
                    "view" => {
                        self.advance();
                        self.expect(TokenKind::LBrace, "{")?;
                        comp.view = self.parse_jsx_root()?;
                        self.expect(TokenKind::RBrace, "}")?;
                    }
                    other => {
                        self.check_refused_keyword(other, tok.span)?;
                        return Err(TsxError::new(
                            "tsx-unexpected-member",
                            format!("unexpected component member `{other}`"),
                            "use `state`, `derive`, `resource`, `mutation`, `action`, `task`, `slot`, `inject`, `provide`, or `return (<...>)`",
                            tok.span,
                        ));
                    }
                },
                _ => {
                    return Err(TsxError::new(
                        "tsx-unexpected-token",
                        format!("unexpected token `{:?}` in component body", tok.kind),
                        "declare a component member or `return (<...>);`",
                        tok.span,
                    ))
                }
            }
        }
        self.expect(TokenKind::RBrace, "}")?;
        Ok(comp)
    }

    fn parse_resource(&mut self) -> PResult<ResourceDecl> {
        let span = self.advance().span; // `resource`
        let (name, _) = self.expect_ident("resource name")?;
        self.expect(TokenKind::Eq, "=")?;
        let (source, _) = self.expect_ident("data source name")?;
        self.expect(TokenKind::LParen, "(")?;
        let mut args = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
            args.push(self.parse_expr()?);
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        self.expect(TokenKind::RParen, ")")?;
        let mut gate = None;
        if self.eat_ident("when").is_some() {
            gate = Some(self.parse_expr()?);
        }
        if self.eat_ident("as").is_some() {
            self.eat_ident("shape");
        } else {
            self.expect(TokenKind::Colon, ":")?;
        }
        let shape = self.parse_type()?;
        let mut placeholder = None;
        if let Some(espan) = self.eat_ident("else") {
            let (psource, _) = self.expect_ident("placeholder source name")?;
            self.expect(TokenKind::LParen, "(")?;
            let mut pargs = Vec::new();
            while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                pargs.push(self.parse_expr()?);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
            }
            self.expect(TokenKind::RParen, ")")?;
            placeholder = Some(Placeholder {
                source: psource,
                args: pargs,
                span: espan,
            });
        }
        let mut keep = false;
        let mut transient = false;
        loop {
            if self.eat_ident("keep").is_some() {
                keep = true;
            } else if self.eat_ident("transient").is_some() {
                transient = true;
            } else {
                break;
            }
        }
        self.eat_semi();
        Ok(ResourceDecl {
            name,
            source,
            args,
            identity: None,
            shape,
            placeholder,
            each: None,
            transient,
            keep,
            gate,
            span,
        })
    }

    fn parse_mutation(&mut self) -> PResult<MutationDecl> {
        let span = self.advance().span; // `mutation`
        let (name, _) = self.expect_ident("mutation name")?;
        if self.eat_ident("as").is_some() {
            self.eat_ident("shape");
        } else {
            self.expect(TokenKind::Colon, ":")?;
        }
        let shape = self.parse_type()?;
        let mut mode = MutationMode::Newest;
        let mut refreshes = Vec::new();
        let mut then = None;
        loop {
            if self.eat_ident("queue").is_some() {
                mode = MutationMode::Queue;
            } else if self.eat_ident("parallel").is_some() {
                mode = MutationMode::Parallel;
            } else if self.eat_ident("refreshes").is_some() {
                loop {
                    let (rname, rspan) = self.expect_ident("refreshed resource")?;
                    refreshes.push((rname, rspan));
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
            } else if self.eat_ident("then").is_some() {
                let (aname, aspan) = self.expect_ident("then action")?;
                then = Some((aname, aspan));
            } else {
                break;
            }
        }
        self.eat_semi();
        Ok(MutationDecl {
            name,
            shape,
            mode,
            refreshes,
            then,
            span,
        })
    }

    fn parse_action(&mut self) -> PResult<Action> {
        let span = self.advance().span; // `action`
        let (name, _) = self.expect_ident("action name")?;
        let (params, _) = if matches!(self.peek().kind, TokenKind::LParen) {
            self.parse_params(false)?
        } else {
            (Vec::new(), false)
        };
        self.expect(TokenKind::LBrace, "{")?;
        let prev = self.in_action;
        self.in_action = true;
        let body = self.parse_stmt_block();
        self.in_action = prev;
        let body = body?;
        self.expect(TokenKind::RBrace, "}")?;
        Ok(Action {
            name,
            params,
            requires: Vec::new(),
            body,
            span,
        })
    }

    fn parse_stmt_block(&mut self) -> PResult<Vec<Stmt>> {
        let mut stmts = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            stmts.push(self.parse_stmt()?);
        }
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> PResult<Stmt> {
        let tok = self.peek().clone();
        match &tok.kind {
            TokenKind::Ident(word) => match word.as_str() {
                "let" | "const" => {
                    self.advance();
                    let (name, span) = self.expect_ident("local binding name")?;
                    self.expect(TokenKind::Eq, "=")?;
                    let expr = self.parse_expr()?;
                    self.eat_semi();
                    Ok(Stmt::Let { name, expr, span })
                }
                "send" => {
                    let span = self.advance().span;
                    let (target, _) = self.expect_ident("mutation name")?;
                    self.expect(TokenKind::Eq, "=")?;
                    let (source, _) = self.expect_ident("source name")?;
                    self.expect(TokenKind::LParen, "(")?;
                    let mut args = Vec::new();
                    while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                        args.push(self.parse_expr()?);
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen, ")")?;
                    self.eat_semi();
                    Ok(Stmt::Send {
                        target,
                        source,
                        args,
                        span,
                    })
                }
                "refresh" => {
                    let span = self.advance().span;
                    let (target, _) = self.expect_ident("resource name")?;
                    self.eat_semi();
                    Ok(Stmt::Refresh { target, span })
                }
                "if" => {
                    let span = self.advance().span;
                    let paren = self.eat(TokenKind::LParen).is_some();
                    let cond = self.parse_expr()?;
                    if paren {
                        self.expect(TokenKind::RParen, ")")?;
                    }
                    self.expect(TokenKind::LBrace, "{")?;
                    let then = self.parse_stmt_block()?;
                    self.expect(TokenKind::RBrace, "}")?;
                    let otherwise = if self.eat_ident("else").is_some() {
                        if self.at_ident("if") {
                            vec![self.parse_stmt()?]
                        } else {
                            self.expect(TokenKind::LBrace, "{")?;
                            let body = self.parse_stmt_block()?;
                            self.expect(TokenKind::RBrace, "}")?;
                            body
                        }
                    } else {
                        Vec::new()
                    };
                    Ok(Stmt::If {
                        cond,
                        then,
                        otherwise,
                        span,
                    })
                }
                "match" => {
                    let span = self.advance().span;
                    let paren = self.eat(TokenKind::LParen).is_some();
                    let subject = self.parse_expr()?;
                    if paren {
                        self.expect(TokenKind::RParen, ")")?;
                    }
                    self.expect(TokenKind::LBrace, "{")?;
                    let mut some = None;
                    let mut none = None;
                    while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                        self.eat_ident("case");
                        let (arm_name, arm_span) = self.expect_ident("match case")?;
                        if arm_name == "some" {
                            self.expect(TokenKind::LParen, "(")?;
                            let (var, _) = self.expect_ident("some binding")?;
                            self.expect(TokenKind::RParen, ")")?;
                            self.eat(TokenKind::FatArrow);
                            self.expect(TokenKind::LBrace, "{")?;
                            let body = self.parse_stmt_block()?;
                            self.expect(TokenKind::RBrace, "}")?;
                            some = Some((var, body));
                        } else if arm_name == "none" {
                            self.eat(TokenKind::FatArrow);
                            self.expect(TokenKind::LBrace, "{")?;
                            let body = self.parse_stmt_block()?;
                            self.expect(TokenKind::RBrace, "}")?;
                            none = Some(body);
                        } else {
                            return Err(TsxError::new(
                                "tsx-invalid-stmt-match",
                                format!("statement `match` expects `case some(x)` and `case none`, found `{arm_name}`"),
                                "write `case some(x) => { ... }` and `case none => { ... }`",
                                arm_span,
                            ));
                        }
                    }
                    self.expect(TokenKind::RBrace, "}")?;
                    Ok(Stmt::Match {
                        subject,
                        some: some.unwrap_or_else(|| ("_".to_owned(), Vec::new())),
                        none: none.unwrap_or_default(),
                        span,
                    })
                }
                other => {
                    self.check_refused_keyword(other, tok.span)?;
                    let (name, span) = self.expect_ident("statement target")?;
                    if self.eat(TokenKind::Eq).is_some() {
                        let expr = self.parse_expr()?;
                        self.eat_semi();
                        Ok(Stmt::Assign {
                            target: name,
                            expr,
                            span,
                        })
                    } else if self.eat(TokenKind::LParen).is_some() {
                        if name == "old" {
                            return Err(TsxError::new(
                                "tsx-no-old-form",
                                "`old(...)` is not part of Exact's settled Q9 action semantics (LLP 1172.013 Q9)",
                                "bind the snapshot value with `let prev = slot;` before assigning `slot = ...`",
                                span,
                            ));
                        }
                        let mut args = Vec::new();
                        while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                            args.push(self.parse_expr()?);
                            if self.eat(TokenKind::Comma).is_none() {
                                break;
                            }
                        }
                        self.expect(TokenKind::RParen, ")")?;
                        self.eat_semi();
                        Ok(Stmt::Command { name, args, span })
                    } else {
                        Err(TsxError::new(
                            "tsx-expected-stmt",
                            format!("expected `=` or `(` after `{name}` in action statement"),
                            format!("write `{name} = expr;` or `{name}(args);`"),
                            span,
                        ))
                    }
                }
            },
            _ => Err(TsxError::new(
                "tsx-unexpected-stmt",
                format!("unexpected token `{:?}` in action body", tok.kind),
                "write `let`, state assignment, `send`, `refresh`, `if`, `match`, or a host command",
                tok.span,
            )),
        }
    }

    fn parse_task(&mut self) -> PResult<Task> {
        let span = self.advance().span; // `task`
        let (name, _) = self.expect_ident("task name")?;
        let mut gate = None;
        let mut key = None;
        if self.eat_ident("mount").is_some() {
            // mount schedule
        } else if self.eat_ident("when").is_some() {
            gate = Some(self.parse_expr()?);
        }
        if self.eat_ident("key").is_some() {
            self.expect(TokenKind::Eq, "=")?;
            key = Some(self.parse_expr()?);
        }
        let (sched, sched_span) =
            self.expect_ident("task schedule (`every`, `after`, `change`)")?;
        self.expect(TokenKind::LParen, "(")?;
        let (kind, timer) = match sched.as_str() {
            "every" => {
                if self.eat_ident("frame").is_some() {
                    self.expect(TokenKind::Comma, ",")?;
                    let (act, _) = self.expect_ident("task action")?;
                    (
                        TaskKind::Frame,
                        (Expr::Number(0.0, sched_span), act, sched_span),
                    )
                } else {
                    let ms = self.parse_expr()?;
                    self.expect(TokenKind::Comma, ",")?;
                    let (act, _) = self.expect_ident("task action")?;
                    (TaskKind::Every, (ms, act, sched_span))
                }
            }
            "after" => {
                let ms = self.parse_expr()?;
                self.expect(TokenKind::Comma, ",")?;
                let (act, _) = self.expect_ident("task action")?;
                (TaskKind::After, (ms, act, sched_span))
            }
            "change" => {
                let (act, _) = self.expect_ident("task action")?;
                (
                    TaskKind::Change,
                    (Expr::Number(0.0, sched_span), act, sched_span),
                )
            }
            _ => {
                return Err(TsxError::new(
                    "tsx-invalid-task",
                    format!("unknown task schedule `{sched}`"),
                    "use `every(ms, action)`, `after(ms, action)`, or `change(action)`",
                    sched_span,
                ))
            }
        };
        self.expect(TokenKind::RParen, ")")?;
        self.eat_semi();
        Ok(Task {
            name,
            kind,
            gate,
            key,
            timer,
            options: Vec::new(),
            span,
        })
    }
}
