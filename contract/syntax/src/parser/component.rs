//! A component and its sections. When the parser recovers, a refused
//! member (a `state`, `derive`, `resource`, `mutation`, `action`, `task` or
//! `sequence`) is recorded and skipped, and the component keeps the rest, so
//! later passes still check it; what they report because the member is
//! missing is left out (`Parser::hidden`). A component whose view is refused is refused
//! whole: without its view, later passes would refuse the component itself.

use super::*;
use crate::members::MembersLine;

impl Parser<'_> {
    pub(super) fn app_decl(&mut self) -> R<Component> {
        let from = self.hidden.len();
        let c = self.component_body("app")?;
        if c.members.lines.is_empty() {
            let last = self.tokens[..self.pos]
                .iter()
                .rev()
                .find(|t| {
                    !matches!(
                        t.kind,
                        TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent | TokenKind::Eof
                    )
                })
                .map_or(c.span.line, |t| t.span.line);
            for h in &mut self.hidden[from..] {
                h.lines = Some((c.span.line, last));
            }
        }
        Ok(c)
    }

    pub(super) fn component(&mut self) -> R<Component> {
        let from = self.hidden.len();
        let c = self.component_body("component")?;
        // A component whose `members` lines name other files has members
        // read there too, so its refused members' names are not scoped.
        if c.members.lines.is_empty() {
            let last = self.tokens[..self.pos]
                .iter()
                .rev()
                .find(|t| {
                    !matches!(
                        t.kind,
                        TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent | TokenKind::Eof
                    )
                })
                .map_or(c.span.line, |t| t.span.line);
            for h in &mut self.hidden[from..] {
                h.lines = Some((c.span.line, last));
            }
        }
        Ok(c)
    }

    /// A members file's `members Name` block (LLP 1091.002 D2): a
    /// component's body holding members only.
    pub(super) fn members_block(&mut self) -> R<Component> {
        self.component_body("members")
    }

    fn component_body(&mut self, keyword: &'static str) -> R<Component> {
        let block = keyword == "members";
        let span = self.expect_word(keyword)?;
        // Reset with each top-level declaration.
        self.in_block = block;
        let name = self.named_ident(span)?;
        let header_props = if !block {
            self.parse_component_header_params()?
        } else {
            Vec::new()
        };
        let has_header_props = !header_props.is_empty();
        self.newline()?;
        let mut c = Component {
            name,
            props: header_props,
            injects: Vec::new(),
            provides: Vec::new(),
            slot: false,
            states: Vec::new(),
            persist: Vec::new(),
            derives: Vec::new(),
            resources: Vec::new(),
            mutations: Vec::new(),
            actions: Vec::new(),
            tasks: Vec::new(),
            sequences: Vec::new(),
            tools: Vec::new(),
            budgets: Vec::new(),
            requires: Vec::new(),
            properties: Vec::new(),
            view: Vec::new(),
            params: Default::default(),
            anatomy: Default::default(),
            members: Default::default(),
            span,
        };
        if !matches!(self.peek_kind(), TokenKind::Indent) {
            return self.err("syntax-empty-component", "a component needs a body");
        }
        let mut sections: Vec<(String, Span)> = Vec::new();
        self.next();
        loop {
            match self.peek_kind().clone() {
                TokenKind::Dedent => {
                    self.next();
                    break;
                }
                TokenKind::Eof => break,
                TokenKind::Newline => {
                    self.next();
                }
                TokenKind::Ident(w) => {
                    let once = matches!(
                        w.as_str(),
                        "props" | "inject" | "provide" | "slot" | "view" | "params" | "parts"
                    );
                    if block && (once || w == "members") {
                        return self.err(
                            "syntax-members-section",
                            format!(
                                "a `members` block holds `state`, `derive`, `resource`, \
                                 `mutation`, `action`, `task` and `sequence`; write `{w}` in \
                                 the component's own body (LLP 1091.002 D3)"
                            ),
                        );
                    }
                    if once {
                        let section_span = self.peek().span;
                        if let Some((_, first)) = sections.iter().find(|(name, _)| name == &w) {
                            return duplicate("component section", &w, section_span, *first);
                        }
                        sections.push((w.clone(), section_span));
                    }
                    match w.as_str() {
                        "props" | "inject" => {
                            if w == "props" && self.strict_vnext {
                                return self.err(
                                    "syntax-legacy-props",
                                    "standalone `props` section is removed in Exact 3 (`P17`): declare parameters inline as `component Name(prop: Type)`",
                                );
                            }
                            if w == "props" && has_header_props {
                                return self.err(
                                    "syntax-duplicate-declaration",
                                    "component already declares inline header parameters; remove either the header `(...)` or the `props` section",
                                );
                            }
                            self.next();
                            self.newline()?;
                            let list = self.block(|p| {
                                let (name, span) = p.ident()?;
                                p.expect_punct(":")?;
                                let ty = p.type_expr()?;
                                let default = if w == "props" && p.eat_punct("=") {
                                    Some(p.expr()?)
                                } else if p.at_punct("=") {
                                    return p.err(
                                        "syntax-expected-newline",
                                        format!("an inject has no default: a component above `provide`s `{name}`"),
                                    );
                                } else {
                                    None
                                };
                                p.newline()?;
                                Ok(Param {
                                    name,
                                    ty: Some(ty),
                                    default,
                                    span,
                                })
                            })?;
                            if w == "props" {
                                c.props = list;
                            } else {
                                c.injects = list;
                            }
                        }
                        // @ref LLP 1035.005.000 D9 — one binding per line; a
                        // bare name provides the in-scope value of that name.
                        "provide" => {
                            self.next();
                            self.newline()?;
                            let mut provides = Vec::new();
                            let mut names = std::collections::HashMap::new();
                            for b in self.block(|p| {
                                let start = p.pos;
                                let (name, span) = p.ident()?;
                                let expr = if p.eat_punct("=") {
                                    p.expr()?
                                } else {
                                    let mut read = Expr::Ident(name.clone(), span);
                                    p.record_expression(start, &mut read);
                                    read
                                };
                                p.newline()?;
                                Ok(Binding { name, expr, span })
                            })? {
                                if let Some(first) = names.insert(b.name.clone(), b.span) {
                                    return duplicate("provided name", &b.name, b.span, first);
                                }
                                provides.push(b);
                            }
                            c.provides = provides;
                        }
                        "slot" => {
                            self.next();
                            self.newline()?;
                            c.slot = true;
                        }
                        // @ref LLP 1091.002 D1 — the loader splices the
                        // file's members in where this line stands.
                        "members" => {
                            let span = self.next().span;
                            let TokenKind::Str(path) = self.peek_kind().clone() else {
                                return self.err(
                                    "syntax-expected-path",
                                    "expected the members file's path in quotes, like \
                                     `members \"./composer.contract\"`",
                                );
                            };
                            self.next();
                            self.newline()?;
                            let at = crate::members::Splice::after(&c);
                            c.members.lines.push(MembersLine { path, at, span });
                        }
                        "params" => c.params.list = self.params_section()?,
                        "parts" => c.anatomy.parts = self.parts_section()?,
                        "view" => {
                            self.next();
                            self.newline()?;
                            c.view = self.view_block()?;
                            // `part=` is the anatomy's, never a node's (LLP 1139 D2).
                            c.anatomy.marks = crate::anatomy::take_marks(&mut c.view);
                        }
                        "always" | "after" | "never" | "check" => {
                            c.properties.push(self.property_decl()?);
                        }
                        "budget" => {
                            c.budgets.push(self.budget_decl()?);
                        }
                        "requires" => {
                            c.requires.push(self.requires_clause()?);
                        }
                        "state" | "derive" | "resource" | "mutation" | "action" | "task"
                        | "sequence" | "tool" => {
                            let start = self.pos;
                            if let Err(e) = self.member(&mut c, &w) {
                                if !self.recover {
                                    return Err(e);
                                }
                                if let Some(TokenKind::Ident(name)) =
                                    self.tokens.get(start + 1).map(|t| &t.kind)
                                {
                                    self.hidden.push(Hidden {
                                        name: name.clone(),
                                        kind: w.clone(),
                                        component: Some(c.name.clone()),
                                        lines: None,
                                    });
                                }
                                self.recovered.push(e);
                                self.skip_member(start);
                            }
                        }
                        // @ref LLP 1035.005.000 D8 — accepted assertion text
                        // that compiled to nothing promised more than a comment.
                        "contract" => {
                            return self.err(
                                "syntax-contract-block",
                                "a component's `contract` section is not part of Contract: \
                                 write the assertions as `test` blocks in `app.test.contract` \
                                 (LLP 1017 P7)",
                            )
                        }
                        "timer" | "interval" => {
                            let end = self.tokens[self.pos..]
                                .iter()
                                .position(|t| t.kind == TokenKind::Newline)
                                .map_or(self.tokens.len(), |n| self.pos + n);
                            return self.err(
                                "syntax-unknown-section",
                                names::timer_hint(&w, &self.tokens[self.pos + 1..end]),
                            );
                        }
                        other => {
                            return self.err(
                                "syntax-unknown-section",
                                format!("unknown section `{other}`{}", names::section_hint(other)),
                            )
                        }
                    }
                }
                // A one-line declaration continued on an indented line (a
                // resource's `else` under it).
                TokenKind::Indent
                    if matches!(self.peek2(), TokenKind::Ident(w)
                        if matches!(w.as_str(), "else" | "then" | "refreshes" | "as")) =>
                {
                    let TokenKind::Ident(w) = self.peek2().clone() else {
                        unreachable!()
                    };
                    let example = if w == "else" {
                        " (like `resource tasks = loadTasks() as shape Task[] else empty()`)"
                    } else {
                        ""
                    };
                    return self.err(
                        "syntax-expected-section",
                        format!(
                            "`{w} …` is indented under the line above, and a declaration is one \
                             line: join them{example}"
                        ),
                    );
                }
                other => {
                    if let Some(e) = self.continued_expression("syntax-expected-section") {
                        return e;
                    }
                    return self.err(
                        "syntax-expected-section",
                        format!("expected a section, found {}", describe(&other)),
                    );
                }
            }
        }
        Ok(c)
    }

    /// One member of a component's body, added to `c`.
    fn member(&mut self, c: &mut Component, w: &str) -> R<()> {
        match w {
            "state" | "derive" => {
                let t = self.next();
                let name = self.named_ident(t.span)?;
                // @ref LLP 1116.015 D2 — `state x: T = …` declares the type.
                let declared = if w == "state" && self.eat_punct(":") {
                    Some(self.type_expr()?)
                } else {
                    self.type_annotation(w, &name, ":")?;
                    None
                };
                self.expect_punct("=")?;
                let expr = if w == "derive"
                    && matches!(self.peek_kind(), TokenKind::Newline)
                    && matches!(self.peek2(), TokenKind::Indent)
                {
                    self.next();
                    self.expr_block(t.span)?
                } else {
                    self.on_its_line(w)?;
                    self.expr()?
                };
                let none = matches!(expr, Expr::None(_));
                self.type_annotation(w, &name, if none { "as none" } else { "as" })?;
                let persist = self.persist_word(w, &name)?;
                self.line_end()?;
                if let Some(span) = persist {
                    c.persist.push(Persist {
                        name: name.clone(),
                        span,
                    });
                }
                let expr = match declared {
                    Some(ty) => Expr::Typed(Box::new(expr), ty, t.span),
                    None => expr,
                };
                let b = Binding {
                    name,
                    expr,
                    span: t.span,
                };
                if w == "state" {
                    c.states.push(b)
                } else {
                    c.derives.push(b)
                }
            }
            "resource" => c.resources.push(self.resource()?),
            "mutation" => {
                let (m, synths) = self.mutation()?;
                c.mutations.push(m);
                c.actions.extend(synths);
            }
            "action" => self.action_into(c)?,
            "task" => {
                let (t, synth) = self.task()?;
                c.tasks.push(t);
                if let Some(a) = synth {
                    c.actions.push(a);
                }
            }
            "tool" => {
                if self.strict_vnext {
                    return self.err(
                        "syntax-legacy-tool",
                        "standalone `tool` is removed in Exact 3 (`P17`): write `action <name> [when <cond>] expose(...)` instead",
                    );
                }
                self.tool(c)?;
            }
            _ => c.sequences.push(self.sequence()?),
        }
        Ok(())
    }

    /// Past a refused member that began at token `start`: to the next token
    /// that begins a line at the member's own depth, or to the `Dedent` that
    /// closes the component, never before where the refusal stopped.
    fn skip_member(&mut self, start: usize) {
        let failed = self.pos;
        let mut depth = 0usize;
        let mut i = start;
        while i < self.tokens.len() {
            match self.tokens[i].kind {
                TokenKind::Eof => break,
                TokenKind::Indent => depth += 1,
                TokenKind::Dedent if depth == 0 => break,
                TokenKind::Dedent => depth -= 1,
                TokenKind::Newline => {}
                _ if depth == 0
                    && i > start
                    && i >= failed
                    && matches!(
                        self.tokens[i - 1].kind,
                        TokenKind::Newline | TokenKind::Dedent
                    ) =>
                {
                    break
                }
                _ => {}
            }
            i += 1;
        }
        self.pos = i;
    }

    pub(super) fn push_component_decl(&mut self, file: &mut File, is_app: bool) -> R<()> {
        let component = if is_app {
            self.app_decl()?
        } else {
            self.component()?
        };
        if is_app {
            if let Some(first) = file.explicit_app {
                return duplicate("app", &component.name, component.span, first);
            }
            file.explicit_app = Some(component.span);
        }
        if let Some(first) = file
            .components
            .iter()
            .find(|prior| prior.name == component.name)
        {
            return duplicate("component", &component.name, component.span, first.span);
        }
        if is_app {
            file.components.insert(0, component);
        } else {
            file.components.push(component);
        }
        Ok(())
    }

    pub(super) fn refused(&mut self, start: usize, file: &File) {
        let line: Vec<&TokenKind> = self.tokens[start..]
            .iter()
            .map(|t| &t.kind)
            .take_while(|k| !matches!(k, TokenKind::Newline | TokenKind::Indent | TokenKind::Eof))
            .collect();
        let word = |kind: &str, k: &TokenKind| match k {
            TokenKind::Ident(w) => Some(Hidden {
                name: w.clone(),
                kind: kind.into(),
                component: None,
                lines: None,
            }),
            _ => None,
        };
        match line.as_slice() {
            [TokenKind::Ident(k), rest @ ..] if k == "use" => self.hidden.extend(
                rest.iter()
                    .take_while(|t| !matches!(t, TokenKind::Ident(w) if w == "from"))
                    .filter_map(|t| word(k, t))
                    .filter(|w| w.name != "as"),
            ),
            [TokenKind::Ident(k), name, ..] => {
                if (k == "component" || k == "app") && file.components.is_empty() {
                    self.first_refused = true;
                }
                self.hidden.extend(word(k, name));
            }
            _ => {}
        }
    }

    pub(super) fn skip_to_declaration(&mut self) {
        while !matches!(self.peek_kind(), TokenKind::Eof) {
            let at_line_start = self.pos > 0
                && matches!(
                    self.tokens[self.pos - 1].kind,
                    TokenKind::Newline | TokenKind::Dedent
                );
            if at_line_start
                && self.peek().span.col == 1
                && matches!(self.peek_kind(), TokenKind::Ident(_))
            {
                return;
            }
            self.next();
        }
    }
}
