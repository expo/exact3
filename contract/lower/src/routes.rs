//! @ref LLP 1038 D2/D3, LLP 1209 D2, LLP 1210.002 D2/D3 — declarative `routes`
//! table, policy fields, and compiler-synthesized navigation IR bindings.

use super::*;
use contract_syntax::{BinOp, RouteDecl, RoutesDecl, TemplatePart};

/// Compiled metadata from the app's `routes` declaration, used during lowering
/// to synthesize `PropId::NavigationKey`, `PropId::NavigationBack`,
/// `PropId::NavigationPresentation`, and `PropId::NavigationScroll` directly
/// into the Plan IR without manual view-tree attributes.
#[derive(Clone, Debug)]
pub(crate) struct RouteMeta {
    /// Router slot name (`routes <slot>`).
    pub(crate) slot: String,
    /// Optional Back control id (`routes <slot> back="id"`), empty when omitted.
    pub(crate) back: String,
    /// Whether the root element is a navigation root (view contains a stack
    /// walk, `navigate=` handler, or explicit `back=` field).
    pub(crate) has_stack: bool,
    /// `(route_name, presentation)` pairs for routes declared `modal`/`fullscreen`.
    pub(crate) presentations: Vec<(String, String)>,
    /// `(route_name, scroll_expr)` pairs for routes declaring `scroll="id"` or ``scroll=`prefix-${id}` ``.
    pub(crate) scrolls: Vec<(String, Expr)>,
    /// True when every declared non-notfound route has `modal` presentation.
    pub(crate) all_modal: bool,
    /// Number of declared non-notfound routes.
    pub(crate) route_count: usize,
}

/// Static knowledge of a route screen's `scroll=` target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScrollSpec<'a> {
    /// No `scroll=` declared for this route (hosts use the shallowest scroller).
    Unspecified,
    /// Static literal `scroll="id"`.
    Literal(&'a str),
    /// Dynamic template ``scroll=`...${id}` `` (not resolvable statically).
    Dynamic,
}

impl RouteMeta {
    /// Build metadata from `file.routes` and the expanded root view.
    pub(crate) fn from_file(file: &File, root_view: &[Node]) -> Result<Option<Self>, LowerError> {
        let Some(routes) = &file.routes else {
            return Ok(None);
        };
        let mut back = String::new();
        let mut has_back_field = false;
        for field in &routes.fields {
            match field.name.as_str() {
                "back" => {
                    let Expr::Str(id, _) = &field.value else {
                        return err(
                            "lower-route-field",
                            "`back=` on `routes` takes a string literal control id",
                            field.span,
                        );
                    };
                    back = id.clone();
                    has_back_field = true;
                }
                "shell" => {}
                other => {
                    return err(
                        "lower-route-field",
                        format!("`routes` has no field `{other}`: it takes `back=` and `shell=`"),
                        field.span,
                    );
                }
            }
        }
        let mut presentations = Vec::new();
        let mut scrolls = Vec::new();
        for row in &routes.rows {
            if let Some(pres) = &row.presentation {
                presentations.push((row.name.clone(), pres.clone()));
            }
            for field in &row.fields {
                if field.name == "scroll" {
                    match &field.value {
                        Expr::Str(id, _) => {
                            if !id.is_empty() {
                                scrolls.push((row.name.clone(), field.value.clone()));
                            }
                        }
                        Expr::Template(..) => {
                            scrolls.push((row.name.clone(), field.value.clone()));
                        }
                        _ => {
                            return err(
                                "lower-route-field",
                                format!(
                                    "`scroll=` on route `{}` takes a string or template element id",
                                    row.name
                                ),
                                field.span,
                            );
                        }
                    }
                }
            }
        }
        let root_has_navigate = matches!(
            root_view.first(),
            Some(Node::Element { attrs, .. })
                if attrs.iter().any(|a| matches!(a.name.as_str(), "navigate" | "historyswipe" | "navigationHistory"))
        );
        let has_stack = has_back_field
            || root_has_navigate
            || routes.rows.iter().any(|r| r.component.is_some())
            || view_has_stack(root_view, &routes.slot);
        let non_nf: Vec<_> = routes.rows.iter().filter(|r| !r.notfound).collect();
        let route_count = non_nf.len();
        let all_modal = !non_nf.is_empty()
            && non_nf
                .iter()
                .all(|r| r.presentation.as_deref() == Some("modal"));
        Ok(Some(Self {
            slot: routes.slot.clone(),
            back,
            has_stack,
            presentations,
            scrolls,
            all_modal,
            route_count,
        }))
    }

    /// Whether the route screen currently being lowered is a modal sheet.
    pub(crate) fn is_modal(&self, arm_route: Option<&str>) -> bool {
        let Some(name) = arm_route else {
            return self.all_modal;
        };
        self.presentations
            .iter()
            .any(|(r, p)| r == name && p == "modal")
    }

    /// Static scroll target status for `arm_route`.
    pub(crate) fn scroll_spec(&self, arm_route: Option<&str>) -> ScrollSpec<'_> {
        let found = if let Some(name) = arm_route {
            self.scrolls.iter().find(|(r, _)| r == name).map(|(_, e)| e)
        } else if self.route_count > 0 && self.scrolls.len() >= self.route_count {
            let first = &self.scrolls[0].1;
            if self.scrolls.iter().all(|(_, e)| e == first) {
                Some(first)
            } else {
                return ScrollSpec::Dynamic;
            }
        } else if !self.scrolls.is_empty() {
            return ScrollSpec::Dynamic;
        } else {
            None
        };
        match found {
            None => ScrollSpec::Unspecified,
            Some(Expr::Str(id, _)) => ScrollSpec::Literal(id.as_str()),
            Some(_) => ScrollSpec::Dynamic,
        }
    }

    /// Synthesize the expression for `PropId::NavigationPresentation`, if any.
    pub(crate) fn presentation_expr(
        &self,
        entry_var: &str,
        arm_route: Option<&str>,
        span: Span,
    ) -> Option<Expr> {
        if let Some(name) = arm_route {
            let pres = self
                .presentations
                .iter()
                .find(|(r, _)| r == name)
                .map(|(_, p)| p.clone())?;
            return Some(Expr::Str(pres, span));
        }
        let pairs: Vec<(String, Expr)> = self
            .presentations
            .iter()
            .map(|(r, p)| (r.clone(), Expr::Str(p.clone(), span)))
            .collect();
        route_dispatch_expr(entry_var, &pairs, span)
    }

    /// Synthesize the expression for `PropId::NavigationScroll`, if any.
    pub(crate) fn scroll_expr(
        &self,
        entry_var: &str,
        arm_route: Option<&str>,
        span: Span,
    ) -> Option<Expr> {
        if let Some(name) = arm_route {
            let expr = self
                .scrolls
                .iter()
                .find(|(r, _)| r == name)
                .map(|(_, e)| resolve_scroll_expr(e, entry_var, span))?;
            return Some(expr);
        }
        let pairs: Vec<(String, Expr)> = self
            .scrolls
            .iter()
            .map(|(r, e)| (r.clone(), resolve_scroll_expr(e, entry_var, span)))
            .collect();
        route_dispatch_expr(entry_var, &pairs, span)
    }
}

/// Replace `id` inside a route's `scroll=` template with `<entry_var>.id`.
fn resolve_scroll_expr(expr: &Expr, entry_var: &str, span: Span) -> Expr {
    match expr {
        Expr::Str(s, _) => Expr::Str(s.clone(), span),
        Expr::Template(parts, _) => Expr::Template(
            parts
                .iter()
                .map(|p| match p {
                    TemplatePart::Text(s) => TemplatePart::Text(s.clone()),
                    TemplatePart::Expr(Expr::Ident(name, _)) if name == "id" => {
                        TemplatePart::Expr(Expr::Member(
                            Box::new(Expr::Ident(entry_var.into(), span)),
                            "id".into(),
                            span,
                        ))
                    }
                    TemplatePart::Expr(other) => TemplatePart::Expr(other.clone()),
                })
                .collect(),
            span,
        ),
        other => other.clone(),
    }
}

/// Build `entry.name == "r1" ? v1 : ... : ""`.
fn route_dispatch_expr(entry_var: &str, pairs: &[(String, Expr)], span: Span) -> Option<Expr> {
    if pairs.is_empty() {
        return None;
    }
    let mut expr = Expr::Str(String::new(), span);
    for (route, value) in pairs.iter().rev() {
        let cond = Expr::Binary(
            BinOp::Eq,
            Box::new(Expr::Member(
                Box::new(Expr::Ident(entry_var.into(), span)),
                "name".into(),
                span,
            )),
            Box::new(Expr::Str(route.clone(), span)),
            span,
        );
        expr = Expr::Ternary(
            Box::new(cond),
            Box::new(value.clone()),
            Box::new(expr),
            span,
        );
    }
    Some(expr)
}

/// Build `` `${top(<slot>).id}` `` for the navigation root's `PropId::NavigationKey`.
pub(crate) fn top_id_expr(slot: &str, span: Span) -> Expr {
    Expr::Template(
        vec![TemplatePart::Expr(Expr::Member(
            Box::new(Expr::Call(
                "top".into(),
                vec![Expr::Ident(slot.into(), span)],
                span,
            )),
            "id".into(),
            span,
        ))],
        span,
    )
}

/// Build `` `${<entry_var>.id}` `` for a route screen's `PropId::NavigationKey`.
pub(crate) fn entry_id_expr(entry_var: &str, span: Span) -> Expr {
    Expr::Template(
        vec![TemplatePart::Expr(Expr::Member(
            Box::new(Expr::Ident(entry_var.into(), span)),
            "id".into(),
            span,
        ))],
        span,
    )
}

/// Whether `list` is `stack(<slot>)` or `<tab>.stack`.
pub(crate) fn is_stack_list(list: &Expr, slot: &str) -> bool {
    match list {
        Expr::Call(f, args, _) => {
            f == "stack" && matches!(args.as_slice(), [Expr::Ident(name, _)] if name == slot)
        }
        Expr::Member(_, field, _) => field == "stack",
        _ => false,
    }
}

/// Whether any node in `nodes` is a stack `for` (`for e in stack(slot)` or `t.stack`).
pub(crate) fn view_has_stack(nodes: &[Node], slot: &str) -> bool {
    nodes.iter().any(|n| match n {
        Node::Each { list, body, .. } => is_stack_list(list, slot) || view_has_stack(body, slot),
        Node::Use { .. } | Node::Children { .. } => false,
        node => node
            .child_lists()
            .into_iter()
            .any(|kids| view_has_stack(kids, slot)),
    })
}

/// If `cond` is `<var>.name == "<route>"`, return `Some("<route>")`.
pub(crate) fn route_arm_match(cond: &Expr) -> Option<String> {
    let Expr::Binary(BinOp::Eq, l, r, _) = cond else {
        return None;
    };
    match (&**l, &**r) {
        (Expr::Member(_, field, _), Expr::Str(name, _)) if field == "name" => Some(name.clone()),
        (Expr::Str(name, _), Expr::Member(_, field, _)) if field == "name" => Some(name.clone()),
        _ => None,
    }
}

/// @ref LLP 1116.006 D2 — the attribute marking a box as the split's own placeholder.
pub(crate) fn split_placeholder(attrs: &[Attr]) -> Option<&Attr> {
    attrs.iter().find(|a| {
        a.name == "navigationSplit" && matches!(&a.value, Expr::Str(s, _) if s == "placeholder")
    })
}

/// @ref LLP 1116.007 D5 — a route screen whose scroll is a grouped list gets
/// the grouped page's ground unless its author set `background-color`.
pub(crate) fn grouped_page(
    is_route: bool,
    attrs: &[Attr],
    children: &[Node],
    scroll_spec: ScrollSpec<'_>,
    span: Span,
) -> Option<Vec<Attr>> {
    let scroll_id = match scroll_spec {
        ScrollSpec::Unspecified => None,
        ScrollSpec::Literal(id) => Some(id),
        ScrollSpec::Dynamic => return None,
    };
    if !is_route
        || attrs.iter().any(|a| a.name == "background-color")
        || !scrolls_a_grouped_list(children, scroll_id)
    {
        return None;
    }
    let role = Attr {
        name: "background-color".into(),
        value: Expr::Str(crate::metrics::grouped("page-ground"), span),
        span,
        written: crate::IMPLIED,
    };
    Some([&[role][..], attrs].concat())
}

/// @ref LLP 1116.009 D3 — a modal sheet route gets `-exact-background` unless
/// its author set `background-color`.
pub(crate) fn sheet_page(is_modal: bool, attrs: &[Attr], span: Span) -> Option<Vec<Attr>> {
    if !is_modal || attrs.iter().any(|a| a.name == "background-color") {
        return None;
    }
    let role = Attr {
        name: "background-color".into(),
        value: Expr::Str("-exact-background".into(), span),
        span,
        written: crate::IMPLIED,
    };
    Some([&[role][..], attrs].concat())
}

impl Lowerer<'_> {
    pub(super) fn declare_routes(&mut self, file: &File) {
        let Some(routes) = &file.routes else { return };
        let names: std::collections::BTreeSet<_> = contract_types::routes::query_calls(file)
            .into_iter()
            .filter_map(|e| match e {
                Expr::Call(_, args, _) => match args.get(1) {
                    Some(Expr::Str(name, _)) => Some(name.as_str()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        for name in names {
            self.b.query_param(name);
        }
        for row in &routes.rows {
            let id = self.b.route(
                &row.name,
                &row.pattern,
                row.parent.map(|p| exact_plan::RoutesId(p as u32)),
                row.tab,
                row.notfound,
            );
            match route_policy(row) {
                Ok((render, activate, paint)) => {
                    self.b.set_route_policy(id, render, activate, paint)
                }
                Err(e) => self.errors.push(e),
            }
            // @ref LLP 1048.000 D2 — the source listing its pages, and its
            // arguments (values, as types checked).
            let pages = row.fields.iter().find(|f| f.name == "pages");
            if let Some(Expr::Call(source, args, _)) = pages.map(|f| &f.value) {
                let args: Vec<Value> = args
                    .iter()
                    .map(|arg| match arg {
                        Expr::Number(n, _) => Value::Number(*n),
                        Expr::Str(s, _) => Value::str(s),
                        Expr::Bool(b, _) => Value::Bool(*b),
                        _ => Value::Unit,
                    })
                    .collect();
                self.b.set_route_pages(id, source, &args);
            }
        }
        // @ref LLP 1116.009 D2 — the `notfound` the compiler writes: the
        // table `contract_types::routes` checked, in the plan.
        if crate::notfound::needs_implicit_notfound(file) {
            self.b.route("notfound", "", None, false, true);
        }
        // expand inserted this root slot before all authored/lifted states.
        self.b.set_router(self.slots[0]);
    }

    pub(crate) fn path_expr(
        &self,
        args: &[Expr],
        span: Span,
        scope: &Scope,
    ) -> Result<Expr, LowerError> {
        contract_types::routes::expand_path(args, span, scope, &self.types.shapes).map_err(|e| {
            LowerError {
                id: e.id,
                message: e.message,
                span: e.span,
            }
        })
    }
}

/// A route's policy fields (LLP 1048.003 D5): `render=client|build|cached|
/// request`, undeclared `client`; `activate=idle|never|interaction`, inferred when
/// undeclared; `paint=settled|boot` (LLP 1048.005), undeclared `settled`;
/// `pages=source()` and `scroll="id"`.
fn route_policy(
    row: &RouteDecl,
) -> Result<
    (
        exact_plan::RenderPolicy,
        exact_plan::ActivatePolicy,
        exact_plan::PaintPolicy,
    ),
    LowerError,
> {
    use exact_plan::{ActivatePolicy, PaintPolicy, RenderPolicy};
    let mut render = RenderPolicy::Client;
    let mut activate = ActivatePolicy::Inferred;
    let mut paint = PaintPolicy::Settled;
    for field in &row.fields {
        let word = match &field.value {
            Expr::Ident(word, _) => word.as_str(),
            _ => "",
        };
        let refusal = match (field.name.as_str(), word) {
            ("render", "client") => {
                render = RenderPolicy::Client;
                continue;
            }
            ("render", "build") => {
                render = RenderPolicy::Build;
                continue;
            }
            ("render", "cached") => {
                render = RenderPolicy::Cached;
                continue;
            }
            ("render", "request") => {
                render = RenderPolicy::Request;
                continue;
            }
            ("activate", "idle") => {
                activate = ActivatePolicy::Idle;
                continue;
            }
            ("activate", "never") => {
                activate = ActivatePolicy::Never;
                continue;
            }
            ("activate", "interaction") => {
                activate = ActivatePolicy::Interaction;
                continue;
            }
            ("paint", "settled") => {
                paint = PaintPolicy::Settled;
                continue;
            }
            ("paint", "boot") => {
                paint = PaintPolicy::Boot;
                continue;
            }
            // Checked by types (`pages=`) or `RouteMeta::from_file` (`scroll=`).
            ("pages" | "scroll", _) => continue,
            ("render", _) => "`render` is a word: client, build, cached or request".to_owned(),
            ("activate", _) => "`activate` is a word: idle, never or interaction".to_owned(),
            ("paint", _) => "`paint` is a word: settled or boot".to_owned(),
            (other, _) => format!(
                "a route has no field `{other}`: it takes `render=`, `activate=`, `paint=`, `pages=` and `scroll=`"
            ),
        };
        return err(
            "lower-route-field",
            format!("{refusal} (route `{}`)", row.name),
            field.span,
        );
    }
    let listed = row.fields.iter().any(|f| f.name == "pages");
    if render == RenderPolicy::Build
        && !listed
        && row.pattern.split('/').any(|s| s.starts_with(':'))
    {
        return err(
            "lower-route-field",
            format!(
                "route `{}` has parameters, so it renders at build only the pages `pages=source()` lists",
                row.name
            ),
            row.span,
        );
    }
    if listed && render == RenderPolicy::Client {
        return err(
            "lower-route-field",
            format!(
                "route `{}` renders on the client, so it has no pages to list: `pages=` goes with `render=build`, `cached` or `request`",
                row.name
            ),
            row.span,
        );
    }
    if paint == PaintPolicy::Boot && !matches!(render, RenderPolicy::Cached | RenderPolicy::Request)
    {
        return err(
            "lower-route-field",
            format!(
                "route `{}` is not rendered per request, so it has no boot document to paint first: `paint=boot` goes with `render=cached` or `request`",
                row.name
            ),
            row.span,
        );
    }
    Ok((render, activate, paint))
}

/// Validate `navigationBar`, `navigationInitialDetent`, and `navigationSplit="placeholder"` on a box.
pub(crate) fn check_route_attrs(
    is_nav_root: bool,
    is_route: bool,
    attrs: &[Attr],
) -> Result<(), LowerError> {
    if !is_route {
        if let Some(a) = attrs.iter().find(|a| a.name == "navigationBar") {
            let on = if is_nav_root {
                "the navigation root"
            } else {
                "an element outside a route screen"
            };
            return err(
                "lower-route-bar",
                format!("`navigationBar` on {on} is ignored; it belongs to a route screen element"),
                a.span,
            );
        }
    }
    if let Some(a) = attrs
        .iter()
        .rev()
        .find(|a| a.name == "navigationInitialDetent")
    {
        if !is_route {
            return err(
                "lower-attr-value",
                "`navigationInitialDetent` is read only on a route screen, beside its `navigationDetent`: move both onto the sheet's route",
                a.span,
            );
        }
        if matches!(&a.value, Expr::Str(word, _) if !word.is_empty() && !crate::vocab::detent_word(word))
        {
            return err(
                "lower-attr-value",
                "`navigationInitialDetent` takes one word of the route's `navigationDetent`, the height its sheet opens at",
                a.span,
            );
        }
        let detents = attrs.iter().rev().find(|a| a.name == "navigationDetent");
        let heights = match detents.map(|a| &a.value) {
            Some(Expr::Str(s, _)) if !s.trim().is_empty() => Some((s.as_str(), true)),
            Some(Expr::Str(..)) | None => Some(("large", false)),
            Some(_) => None,
        };
        if let (Expr::Str(word, _), Some((heights, written))) = (&a.value, heights) {
            if !word.is_empty() && !heights.split(' ').any(|w| w == word) {
                let said = if written {
                    format!("`navigationDetent=\"{heights}\"`")
                } else {
                    "`large` alone, as the route says no `navigationDetent`".into()
                };
                return err(
                    "lower-attr-value",
                    format!("`navigationInitialDetent=\"{word}\"` is not one of this sheet's heights, {said}; it names the one of them the sheet opens at"),
                    a.span,
                );
            }
        }
    }
    if let Some(a) = split_placeholder(attrs).filter(|_| is_route) {
        return err(
            "lower-attr-value",
            "`navigationSplit=\"placeholder\"` marks a box inside the stack's root route, which a wide window shows in the detail pane while nothing is selected; on a route it would hide the route. Put it on a box in the route (docs/recipes/navigation-stack.md)",
            a.span,
        );
    }
    Ok(())
}

/// Whether a route's content scroller is a grouped list (`list appearance="auto"`,
/// `listStyle` `inset-grouped` or `grouped`).
fn scrolls_a_grouped_list(children: &[Node], named: Option<&str>) -> bool {
    type El<'a> = (&'a str, &'a [Attr], &'a [Node]);
    fn level<'a>(nodes: &'a [Node], out: &mut Vec<El<'a>>) {
        for node in nodes {
            match node {
                Node::Element {
                    tag,
                    attrs,
                    children,
                    ..
                } => out.push((tag, attrs, children)),
                Node::Use { .. } => {}
                node => {
                    for list in node.child_lists() {
                        level(list, out);
                    }
                }
            }
        }
    }
    let grouped = |(tag, attrs, _): &El| {
        matches!(
            crate::grouped::style(tag, attrs),
            Ok(Some("inset-grouped" | "grouped"))
        )
    };
    if let Some(name) = named {
        let (mut carriers, mut all, mut stack) = (Vec::new(), Vec::new(), Vec::new());
        level(children, &mut stack);
        while let Some(el) = stack.pop() {
            all.push(el);
            level(el.2, &mut stack);
        }
        for el in all {
            match el.1.iter().rev().find(|a| a.name == "id").map(|a| &a.value) {
                Some(Expr::Str(id, _)) if id == name => carriers.push(el),
                Some(Expr::Str(..)) | None => {}
                Some(_) => return false,
            }
        }
        return !carriers.is_empty() && carriers.iter().all(grouped);
    }
    let mut wave = Vec::new();
    level(children, &mut wave);
    for _ in 0..8 {
        let mut next = Vec::new();
        for el in wave {
            let (tag, attrs, kids) = el;
            let scrolls = matches!(tag, "scroll" | "list");
            let doubt = attrs.iter().any(|a| {
                matches!(a.name.as_str(), "class" | "className" | "style")
                    || a.name.starts_with("ua:")
            });
            if scrolls && !doubt {
                let y = crate::overflow::Overflow::of(attrs, "scroll").scrolls_y();
                if y == Some(true) {
                    return grouped(&el);
                }
                if y.is_none() {
                    return false;
                }
            } else if scrolls || doubt {
                return false;
            }
            level(kids, &mut next);
        }
        if next.is_empty() {
            break;
        }
        wave = next;
    }
    false
}

/// Optional `back` id declared on `routes`.
pub(crate) fn declared_back(routes: Option<&RoutesDecl>) -> Option<&str> {
    routes?
        .fields
        .iter()
        .rev()
        .find(|f| f.name == "back")
        .and_then(|f| match &f.value {
            Expr::Str(s, _) if !s.is_empty() => Some(s.as_str()),
            _ => None,
        })
}
