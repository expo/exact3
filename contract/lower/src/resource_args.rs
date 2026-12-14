//! A resource's arguments and `with` context, and, over a list (LLP 1017.000
//! P4c), its list and key: the arguments and the key read
//! the element as their one parameter, which the runner passes each
//! element's request.

use super::{LowerError, Lowerer};
use contract_syntax::{Component, Expr, OwnedRow};
use contract_types::{Ref, Scope, Ty};

impl Lowerer<'_> {
    pub(crate) fn resource_args(
        &mut self,
        root: &Component,
        scope: &Scope,
        owned: &[OwnedRow],
        has_account_partition: bool,
    ) -> Result<(), LowerError> {
        for (i, r) in root.resources.iter().enumerate() {
            if r.keep {
                let declared = self.b.plan().fetch_named(&r.source).is_some();
                if !(r.source == "exactSurface" || declared) || r.transient {
                    return Err(LowerError { id: "lower-resource-keep", message: "`keep` is only for an exactSurface reader or a resource of a source declared in Contract, and cannot combine with `transient`".into(), span: r.span });
                }
                if declared {
                    self.keep_identity(root, scope, r, has_account_partition)?;
                }
                self.b.set_resource_keep(self.resources[i]);
            }
            let mut inner = scope.clone();
            if let Some(each) = &r.each {
                if exact_plan::runner_owned_source(&r.source) {
                    return Err(LowerError {
                        id: "lower-resource-for-source",
                        message: format!(
                            "`{}` is the runner's, one answer for the app: a resource over a list asks a data source for each element",
                            r.source
                        ),
                        span: r.span,
                    });
                }
                let list = self.expr_code(&each.list, scope, 0)?;
                let item = match contract_types::infer(&each.list, scope, &self.types.shapes) {
                    Ok(Ty::List(t) | Ty::BoundedList(t, _)) => *t,
                    _ => Ty::Unknown,
                };
                inner.push(vec![(each.item.clone(), Ref::Param(0), item)]);
                let element = Expr::Ident(each.item.clone(), each.span);
                let key = self.expr_code(each.key.as_ref().unwrap_or(&element), &inner, 0)?;
                self.b.set_resource_each(self.resources[i], list, key);
            }
            let cursor = r
                .pages
                .as_ref()
                .map(|pages| {
                    if exact_plan::host_owned_source(&r.source) {
                        return crate::err(
                            "lower-pages-source",
                            format!(
                                "`{}` reports a host fact. Use a source that accepts a cursor.",
                                r.source
                            ),
                            pages.span,
                        );
                    }
                    let token = self
                        .types
                        .shapes
                        .page_cursor(pages)
                        .map_err(|e| LowerError {
                            id: e.id,
                            message: e.message,
                            span: e.span,
                        })?;
                    inner = scope.page_args(pages, &token);
                    Ok::<_, LowerError>(token)
                })
                .transpose()?;
            let declared_params = self.source_params.get(r.source.as_str()).cloned();
            let mut args = Vec::new();
            for (ai, a) in r.args.iter().enumerate() {
                let mut asm = exact_plan::asm::Asm::new();
                let mut locals = 0u16;
                let have = crate::expr::compile(self, &mut asm, a, &inner, &mut locals)?;
                if let Some(want) = declared_params.as_ref().and_then(|ps| ps.get(ai)) {
                    crate::tagged_enums::coerce_id(&mut asm, &have, want);
                }
                args.push(self.b.code(asm));
            }
            let range = self.b.args(&args);
            self.b.set_resource_args(self.resources[i], range);
            // @ref LLP 1161.002 D1 — read in the root's scope, as the arguments are.
            if let Some(gate) = &r.gate {
                let gate_scope = if r.pages.is_some() { scope } else { &inner };
                let code = self.expr_code(gate, gate_scope, 0)?;
                // @ref LLP 1191 S4b — and what mounts its owning instance.
                let shown = owned.iter().find(|o| o.name == r.name);
                match shown.and_then(|o| o.shown.as_ref()) {
                    Some(mounts) => {
                        let mounts = self.expr_code(mounts, gate_scope, 0)?;
                        self.b.set_resource_mount(self.resources[i], code, mounts);
                    }
                    None => self.b.set_resource_gate(self.resources[i], code),
                }
            }
            if let (Some(pages), Some(cursor)) = (&r.pages, cursor) {
                self.lower_pages(self.resources[i], &r.name, pages, &cursor, scope)?;
            }
            // @ref LLP 1027.005 D6 — declare first, install the full argument
            // list, then count its context tail. No `with` keeps the default 0.
            if let Some(identity) = r.identity {
                let context = u16::try_from(r.args.len() - identity).map_err(|_| LowerError {
                    id: "lower-resource-context",
                    message: "a resource supports at most 65535 request context values".into(),
                    span: r.span,
                })?;
                self.b.set_resource_context(self.resources[i], context);
            }
        }
        Ok(())
    }

    /// A declared source's `keep` (LLP 1162.000 D2, LLP 1172.009 step 3). A request that names a
    /// secret is admitted only when the app declares an account partition (`partition account
    /// keep-sealed`), which keys kept answers per signed-in account; it is not over a list; and
    /// everything the launch feeds the request (its arguments, each `with` parameter, its gate) is
    /// a literal, the router, or a derive or pure function of those (plus `exactAccount()` in the
    /// gate of an account-partitioned app), so the next launch computes the same request before any
    /// network answer lands.
    fn keep_identity(
        &self,
        root: &Component,
        scope: &Scope,
        r: &contract_syntax::ResourceDecl,
        has_account_partition: bool,
    ) -> Result<(), LowerError> {
        let refuse = |id, why: String| LowerError {
            id,
            message: format!("`{}` cannot say `keep`: {why}", r.name),
            span: r.span,
        };
        if let Some(secret) = self.source_secrets.get(&r.source) {
            if !has_account_partition {
                return Err(refuse("lower-resource-keep-secret", format!("its request names the secret `{secret}`. This slice keeps only answers any launch of this app may see; an answer fetched with a secret needs account keying (LLP 1172.009 step 3). Remove `keep`")));
            }
        }
        if let Some(fetch) = self.b.plan().fetch_named(&r.source) {
            let plan = self.b.plan();
            let method = plan.str(fetch.method);
            let body_kind = plan.str(fetch.body);
            let read_only = method == "GET"
                || (method == "POST"
                    && body_kind == "graphql"
                    && exact_plan::launch_set::is_readonly_graphql_document(
                        plan.str(fetch.document),
                    ))
                || (method == "POST"
                    && body_kind == "json"
                    && self
                        .resolve_literal_query_param(fetch, r)
                        .is_some_and(exact_plan::launch_set::is_readonly_graphql_document));
            if !read_only {
                return Err(refuse(
                    "lower-resource-keep-method",
                    format!(
                        "its source `{}` uses `{method}` without a read-only GraphQL query document; `keep` is only for read-only requests (`GET` or query-only GraphQL `POST`, LLP 1240.002 D4). Remove `keep`",
                        r.source
                    ),
                ));
            }
        }
        let identity = |why: String| {
            refuse("lower-resource-keep-identity", format!("{why}. A kept answer is shown at the next launch only for the request that launch sends, which it computes before any answer lands"))
        };
        if r.each.is_some() {
            return Err(identity("it asks once for each element of a list, which the launch knows only once the list answers".into()));
        }
        let mut walk = LaunchWalk {
            root,
            scope,
            router: self.b.plan().router,
            slots: &self.slots,
            fns: &self.fns,
            shapes: &self.types.shapes,
            seen: vec![false; root.derives.len()],
            bound: Vec::new(),
            fn_depth: 0,
            allow_account_resource: false,
        };
        for expr in &r.args {
            walk.expr(expr).map_err(identity)?;
        }
        if let Some(gate) = &r.gate {
            walk.allow_account_resource = has_account_partition;
            walk.expr(gate).map_err(identity)?;
        }
        Ok(())
    }

    /// Resolves a literal string `query` parameter on a `POST` `body json` source (including
    /// zero-arg pure helper functions like `homeDocument()`), matching `LaunchSet::derive`.
    fn resolve_literal_query_param<'s>(
        &'s self,
        fetch: &exact_plan::FetchesRow,
        r: &'s contract_syntax::ResourceDecl,
    ) -> Option<&'s str> {
        let plan = self.b.plan();
        let query_idx = plan
            .fetch_parts(fetch.params)
            .position(|(name, _)| name == "query")?;
        let mut expr = r.args.get(query_idx)?;
        for _ in 0..8 {
            match expr {
                Expr::Str(s, _) => return Some(s.as_str()),
                Expr::Typed(inner, ..) | Expr::NamedArg(_, inner, _) => expr = inner,
                Expr::Call(name, args, _) if args.is_empty() => {
                    let (_, body) = self.fns.get(name.as_str())?;
                    expr = body;
                }
                _ => return None,
            }
        }
        None
    }
}

/// The functions a kept request's inputs may call: each a pure function of its arguments, so
/// what it gives at boot is what the settlement gives. The clock, geometry and structure reads,
/// locale formats, shared files and the router's moves are not on it.
const PURE: [&str; 43] = [
    "length",
    "isEmpty",
    "toString",
    "floor",
    "max",
    "min",
    "stack",
    "top",
    "depth",
    "params",
    "searchParam",
    "encodeURIComponent",
    "encodeRouteSegment",
    "includes",
    "trim",
    "first",
    "map",
    "filter",
    "join",
    "at",
    "startsWith",
    "endsWith",
    "slice",
    "replaceAll",
    "escapeHtml",
    "toLowerCase",
    "concat",
    "indexOf",
    "split",
    "parseNumber",
    "ceil",
    "round",
    "calendarDiff",
    "toFixed",
    "formatDecimal",
    "sin",
    "cos",
    "sum",
    "sortBy",
    "toUpperCase",
    "range",
    "flat",
    "fragment",
];

/// The allow list over what a kept request reads: anything not on it is refused by name.
struct LaunchWalk<'a> {
    root: &'a Component,
    scope: &'a Scope,
    router: Option<exact_plan::SlotsId>,
    slots: &'a [exact_plan::SlotsId],
    fns: &'a std::collections::BTreeMap<&'a str, (&'a contract_syntax::FnDecl, &'a Expr)>,
    shapes: &'a contract_types::Shapes,
    seen: Vec<bool>,
    /// Names an arrow, a `let` or a `match` arm binds, innermost last.
    bound: Vec<String>,
    fn_depth: usize,
    /// Whether an `exactAccount()` resource may be read (in the `when` gate of an
    /// account-partitioned `keep` resource, `LLP 1172.009` step 3).
    allow_account_resource: bool,
}

impl LaunchWalk<'_> {
    fn within(&mut self, names: &[String], body: &Expr) -> Result<(), String> {
        self.bound.extend(names.iter().cloned());
        let walked = self.expr(body);
        self.bound.truncate(self.bound.len() - names.len());
        walked
    }

    fn expr(&mut self, expr: &Expr) -> Result<(), String> {
        use contract_syntax::TemplatePart;
        match expr {
            Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(..) => Ok(()),
            Expr::Template(parts, _) => parts.iter().try_for_each(|p| match p {
                TemplatePart::Text(_) => Ok(()),
                TemplatePart::Expr(e) => self.expr(e),
            }),
            Expr::List(items, _) | Expr::EnumVariant { args: items, .. } => {
                items.iter().try_for_each(|e| self.expr(e))
            }
            Expr::RecordUpdate { base, fields, .. } => {
                self.expr(base)?;
                fields.iter().try_for_each(|e| self.expr(e))
            }
            Expr::Some(e, _)
            | Expr::Member(e, ..)
            | Expr::NamedArg(_, e, _)
            | Expr::Unary(_, e, _)
            | Expr::ParseId { expr: e, .. }
            | Expr::Typed(e, ..) => self.expr(e),
            Expr::Binary(_, a, b, _) => self.expr(a).and_then(|_| self.expr(b)),
            Expr::Ternary(a, b, c, _) => [a, b, c].into_iter().try_for_each(|e| self.expr(e)),
            Expr::Match { subject, var, some, none, .. } => {
                self.expr(subject)?;
                self.within(std::slice::from_ref(var), some)?;
                self.expr(none)
            }
            Expr::EnumMatch {
                subject,
                outcome,
                arms,
                ..
            } => {
                self.expr(subject)?;
                if let Some(o) = outcome {
                    if let Some(g) = &o.gate {
                        self.expr(g)?;
                    }
                }
                arms.iter()
                    .try_for_each(|arm| self.within(arm.pattern.bindings(), &arm.body))
            }
            Expr::OutcomeIs { subject, .. } => self.expr(subject),
            Expr::Hole(_) => Ok(()),
            Expr::Arrow { params, body, .. } => self.within(params, body),
            Expr::Let { name, value, body, .. } => {
                self.expr(value)?;
                self.within(std::slice::from_ref(name), body)
            }
            Expr::Call(name, args, _) => {
                if PURE.contains(&name.as_str())
                    || contract_types::records::is_record_call(name.as_str(), self.shapes)
                {
                    args.iter().try_for_each(|e| self.expr(e))
                } else if let Some((decl, body)) = self.fns.get(name.as_str()).copied() {
                    if self.fn_depth >= 8 {
                        return Err(format!(
                            "its request calls `{name}()` past the pure helper expansion limit"
                        ));
                    }
                    args.iter().try_for_each(|e| self.expr(e))?;
                    let params: Vec<String> = decl.params.iter().map(|p| p.name.clone()).collect();
                    self.fn_depth += 1;
                    let walked = self.within(&params, body);
                    self.fn_depth -= 1;
                    walked
                } else {
                    Err(format!("its request reads `{name}()`, which is not a pure function of literals and the router"))
                }
            }
            Expr::Ident(name, _) if self.bound.contains(name) => Ok(()),
            Expr::Ident(name, _) => match self.scope.lookup(name.as_str()).map(|(at, _)| at) {
                Some(Ref::Derive(d)) if self.seen[d as usize] => Ok(()),
                Some(Ref::Derive(d)) => {
                    self.seen[d as usize] = true;
                    let root = self.root;
                    self.expr(&root.derives[d as usize].expr)
                }
                Some(Ref::Slot(s)) if self.router == Some(self.slots[s as usize]) => Ok(()),
                Some(Ref::Slot(_)) => Err(format!("its request reads the state `{name}`, which is not the router")),
                Some(Ref::Resource(r))
                    if self.allow_account_resource
                        && self
                            .root
                            .resources
                            .get(r as usize)
                            .is_some_and(|res| res.source == "exactAccount") =>
                {
                    Ok(())
                }
                Some(Ref::Resource(_) | Ref::Mutation(_)) => Err(format!("its request reads `{name}`, another answer")),
                _ => Err(format!("its request reads `{name}`, which is not a literal, the router or a derive of them")),
            },
        }
    }
}
