//! Span-insensitive [`SlateModule`] AST equality and opaque raw-block comparison
//! (`LLP 1230.000` D2, `E_FMT_AST_DRIFT`).

use crate::cst::*;
use contract_hir_api::{ModuleId, Span};

impl SlateModule {
    /// Returns `true` iff `self` (parsed from `self_src`) and `other` (parsed from `other_src`)
    /// represent the exact same Slate AST ignoring source spans AND identical normalized content
    /// inside every opaque raw-span block (`test`, `property`, media blocks).
    pub fn ast_eq_ignoring_spans(&self, other: &Self, self_src: &str, other_src: &str) -> bool {
        if self.tests.len() != other.tests.len()
            || self.properties.len() != other.properties.len()
            || self.opaque_blocks.len() != other.opaque_blocks.len()
        {
            return false;
        }
        for (a, b) in self.tests.iter().zip(&other.tests) {
            if a.name != b.name
                || normalize_raw_block(slice_span(self_src, a.raw_span))
                    != normalize_raw_block(slice_span(other_src, b.raw_span))
            {
                return false;
            }
        }
        for (a, b) in self.properties.iter().zip(&other.properties) {
            if a.kind != b.kind
                || normalize_raw_block(slice_span(self_src, a.raw_span))
                    != normalize_raw_block(slice_span(other_src, b.raw_span))
            {
                return false;
            }
        }
        for (a, b) in self.opaque_blocks.iter().zip(&other.opaque_blocks) {
            if normalize_raw_block(slice_span(self_src, *a))
                != normalize_raw_block(slice_span(other_src, *b))
            {
                return false;
            }
        }
        strip_module_spans(self) == strip_module_spans(other)
    }
}

fn slice_span(src: &str, span: Span) -> &str {
    let start = (span.start as usize).min(src.len());
    let end = (span.end as usize).min(src.len()).max(start);
    &src[start..end]
}

fn normalize_raw_block(raw: &str) -> String {
    let lf = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = lf
        .split('\n')
        .map(|l| l.trim_end_matches([' ', '\t']))
        .collect();
    let mut joined = lines.join("\n");
    while joined.ends_with('\n') {
        joined.pop();
    }
    joined
}

fn z() -> Span {
    Span::default()
}

fn strip_module_spans(m: &SlateModule) -> SlateModule {
    SlateModule {
        module: ModuleId(0),
        uses: m
            .uses
            .iter()
            .map(|u| UseDecl {
                names: u.names.clone(),
                aliases: u.aliases.clone(),
                path: u.path.clone(),
                span: z(),
            })
            .collect(),
        types: m
            .types
            .iter()
            .map(|t| TypeDecl {
                exported: t.exported,
                name: t.name.clone(),
                body: t.body.clone(),
                span: z(),
            })
            .collect(),
        enums: m
            .enums
            .iter()
            .map(|e| EnumDecl {
                exported: e.exported,
                name: e.name.clone(),
                variants: e.variants.clone(),
                span: z(),
            })
            .collect(),
        routes: m
            .routes
            .iter()
            .map(|r| RoutesDecl {
                name: r.name.clone(),
                items: r.items.iter().map(strip_route_item).collect(),
                span: z(),
            })
            .collect(),
        apis: m
            .apis
            .iter()
            .map(|a| ApiDecl {
                name: a.name.clone(),
                url: a.url.clone(),
                method: a.method.clone(),
                headers: a.headers.clone(),
                body_json: a.body_json,
                sources: a.sources.iter().map(strip_source).collect(),
                span: z(),
            })
            .collect(),
        sources: m.sources.iter().map(strip_source).collect(),
        collections: m
            .collections
            .iter()
            .map(|c| CollectionDecl {
                name: c.name.clone(),
                row_type: c.row_type.clone(),
                key_field: c.key_field.clone(),
                origin: c.origin,
                order: c.order.clone(),
                partition_account: c.partition_account,
                keep_sealed: c.keep_sealed,
                span: z(),
            })
            .collect(),
        styles: m.styles.iter().map(strip_style).collect(),
        tokens: m
            .tokens
            .iter()
            .map(|(k, e, _)| (k.clone(), strip_expr(e), z()))
            .collect(),
        theme: m
            .theme
            .iter()
            .map(|(k, e, _)| (k.clone(), strip_expr(e), z()))
            .collect(),
        pure_fns: m.pure_fns.iter().map(strip_def).collect(),
        components: m.components.iter().map(strip_component).collect(),
        asserts: m
            .asserts
            .iter()
            .map(|a| AssertDecl {
                expr: strip_expr(&a.expr),
                span: z(),
            })
            .collect(),
        previews: m
            .previews
            .iter()
            .map(|p| PreviewDecl {
                name: p.name.clone(),
                options: p.options.iter().map(strip_view_attr).collect(),
                provides: p
                    .provides
                    .iter()
                    .map(|(k, e, _)| (k.clone(), strip_expr(e), z()))
                    .collect(),
                body: p.body.iter().map(strip_view_node).collect(),
                span: z(),
            })
            .collect(),
        tests: m
            .tests
            .iter()
            .map(|t| TestDecl {
                name: t.name.clone(),
                raw_span: z(),
                span: z(),
            })
            .collect(),
        properties: m
            .properties
            .iter()
            .map(|p| PropertyDecl {
                kind: p.kind.clone(),
                raw_span: z(),
                span: z(),
            })
            .collect(),
        opaque_blocks: vec![z(); m.opaque_blocks.len()],
    }
}

fn strip_route_item(r: &RouteItem) -> RouteItem {
    match r {
        RouteItem::Route {
            is_tab,
            name,
            pattern,
            target,
            render,
            presentation,
            children,
            ..
        } => RouteItem::Route {
            is_tab: *is_tab,
            name: name.clone(),
            pattern: pattern.clone(),
            target: target.as_ref().map(strip_route_target),
            render: render.clone(),
            presentation: presentation.clone(),
            children: children.iter().map(strip_route_item).collect(),
            span: z(),
        },
        RouteItem::Redirect { from, to, .. } => RouteItem::Redirect {
            from: from.clone(),
            to: to.clone(),
            span: z(),
        },
        RouteItem::NotFound {
            target,
            render,
            presentation,
            ..
        } => RouteItem::NotFound {
            target: target.as_ref().map(strip_route_target),
            render: render.clone(),
            presentation: presentation.clone(),
            span: z(),
        },
    }
}

fn strip_route_target(t: &RouteTarget) -> RouteTarget {
    RouteTarget {
        component: t.component.clone(),
        args: t
            .args
            .iter()
            .map(|(k, v)| (k.clone(), v.as_ref().map(strip_expr)))
            .collect(),
    }
}

fn strip_source(s: &SourceDecl) -> SourceDecl {
    SourceDecl {
        name: s.name.clone(),
        params: s.params.clone(),
        ret: s.ret.clone(),
        url: s.url.clone(),
        method: s.method.clone(),
        headers: s.headers.clone(),
        body_json: s.body_json,
        graphql: s.graphql.clone(),
        pointer: s.pointer.clone(),
        remote_profile: s.remote_profile.clone(),
        span: z(),
    }
}

fn strip_style(st: &StyleDecl) -> StyleDecl {
    StyleDecl {
        exported: st.exported,
        name: st.name.clone(),
        params: st.params.clone(),
        extends: st.extends.clone(),
        props: st
            .props
            .iter()
            .map(|(k, e, _)| (k.clone(), strip_expr(e), z()))
            .collect(),
        states: st
            .states
            .iter()
            .map(|(sn, ps)| {
                (
                    sn.clone(),
                    ps.iter()
                        .map(|(k, e, _)| (k.clone(), strip_expr(e), z()))
                        .collect(),
                )
            })
            .collect(),
        when_blocks: st
            .when_blocks
            .iter()
            .map(|(c, ps)| {
                (
                    strip_expr(c),
                    ps.iter()
                        .map(|(k, e, _)| (k.clone(), strip_expr(e), z()))
                        .collect(),
                )
            })
            .collect(),
        span: z(),
    }
}

fn strip_component(c: &ComponentDecl) -> ComponentDecl {
    ComponentDecl {
        exported: c.exported,
        name: c.name.clone(),
        props: c
            .props
            .iter()
            .map(|p| PropParam {
                name: p.name.clone(),
                ty: p.ty.clone(),
                default: p.default.as_ref().map(strip_expr),
                span: z(),
            })
            .collect(),
        states: c
            .states
            .iter()
            .map(|s| StateDecl {
                home: s.home,
                name: s.name.clone(),
                key: s.key.clone(),
                ty: s.ty.clone(),
                init: strip_expr(&s.init),
                persist: s.persist,
                span: z(),
            })
            .collect(),
        derives: c
            .derives
            .iter()
            .map(|d| DeriveDecl {
                name: d.name.clone(),
                ty: d.ty.clone(),
                expr: strip_expr(&d.expr),
                span: z(),
            })
            .collect(),
        loads: c
            .loads
            .iter()
            .map(|l| LoadDecl {
                name: l.name.clone(),
                ty: l.ty.clone(),
                source: l.source.clone(),
                args: l.args.iter().map(strip_expr).collect(),
                for_each: l
                    .for_each
                    .as_ref()
                    .map(|(item, list)| (item.clone(), strip_expr(list))),
                when_gate: l.when_gate.as_ref().map(strip_expr),
                remote_profile: l.remote_profile.clone(),
                fallback: l.fallback.as_ref().map(strip_expr),
                keep: l.keep,
                span: z(),
            })
            .collect(),
        sends: c
            .sends
            .iter()
            .map(|s| SendDecl {
                name: s.name.clone(),
                params: s.params.clone(),
                ty: s.ty.clone(),
                source: s.source.clone(),
                args: s.args.iter().map(strip_expr).collect(),
                policy: s.policy,
                queue_key: s.queue_key.as_ref().map(strip_expr),
                refreshes: s.refreshes.clone(),
                then_action: s.then_action.clone(),
                optimistic: s
                    .optimistic
                    .iter()
                    .map(|(k, e, _)| (k.clone(), strip_expr(e), z()))
                    .collect(),
                span: z(),
            })
            .collect(),
        provides: c
            .provides
            .iter()
            .map(|(k, e, _)| (k.clone(), strip_expr(e), z()))
            .collect(),
        injects: c
            .injects
            .iter()
            .map(|(k, t, _)| (k.clone(), t.clone(), z()))
            .collect(),
        slots: c.slots.iter().map(|(n, _)| (n.clone(), z())).collect(),
        chrome_entries: c
            .chrome_entries
            .iter()
            .map(|(k, e, _)| (k.clone(), strip_expr(e), z()))
            .collect(),
        tasks: c
            .tasks
            .iter()
            .map(|t| TaskDecl {
                name: t.name.clone(),
                mount: t.mount,
                when_gate: t.when_gate.as_ref().map(strip_expr),
                key: t.key.as_ref().map(strip_expr),
                stmts: t
                    .stmts
                    .iter()
                    .map(|(v, args, _)| (v.clone(), args.iter().map(strip_expr).collect(), z()))
                    .collect(),
                span: z(),
            })
            .collect(),
        defs: c.defs.iter().map(strip_def).collect(),
        ons: c
            .ons
            .iter()
            .map(|o| OnDecl {
                target: o.target.clone(),
                kind: o.kind.clone(),
                params: o.params.clone(),
                body: o.body.iter().map(strip_stmt).collect(),
                span: z(),
            })
            .collect(),
        fragments: c
            .fragments
            .iter()
            .map(|f| FragmentDecl {
                name: f.name.clone(),
                params: f.params.clone(),
                view: f.view.iter().map(strip_view_node).collect(),
                span: z(),
            })
            .collect(),
        styles: c.styles.iter().map(strip_style).collect(),
        view: c.view.iter().map(strip_view_node).collect(),
        span: z(),
    }
}

fn strip_def(d: &DefDecl) -> DefDecl {
    DefDecl {
        exported: d.exported,
        is_fn: d.is_fn,
        name: d.name.clone(),
        params: d.params.clone(),
        ret: d.ret.clone(),
        when_guard: d.when_guard.as_ref().map(strip_expr),
        body: d.body.iter().map(strip_stmt).collect(),
        span: z(),
    }
}

fn strip_pat(p: &MatchPattern) -> MatchPattern {
    match p {
        MatchPattern::Wildcard(_) => MatchPattern::Wildcard(z()),
        MatchPattern::Str(s, _) => MatchPattern::Str(s.clone(), z()),
        MatchPattern::StrOr(v, _) => MatchPattern::StrOr(v.clone(), z()),
        MatchPattern::Int(n, _) => MatchPattern::Int(*n, z()),
        MatchPattern::Bool(b, _) => MatchPattern::Bool(*b, z()),
        MatchPattern::Null(_) => MatchPattern::Null(z()),
        MatchPattern::Outcome { tag, binders, .. } => MatchPattern::Outcome {
            tag: tag.clone(),
            binders: binders.clone(),
            span: z(),
        },
        MatchPattern::Variant {
            qualifier,
            name,
            args,
            ..
        } => MatchPattern::Variant {
            qualifier: qualifier.clone(),
            name: name.clone(),
            args: args.iter().map(strip_pat).collect(),
            span: z(),
        },
        MatchPattern::Ident(s, _) => MatchPattern::Ident(s.clone(), z()),
    }
}

fn strip_stmt(s: &Stmt) -> Stmt {
    match s {
        Stmt::Let { name, ty, expr, .. } => Stmt::Let {
            name: name.clone(),
            ty: ty.clone(),
            expr: strip_expr(expr),
            span: z(),
        },
        Stmt::Assign { target, expr, .. } => Stmt::Assign {
            target: target.clone(),
            expr: strip_expr(expr),
            span: z(),
        },
        Stmt::If {
            cond,
            then_body,
            elif_branches,
            else_body,
            ..
        } => Stmt::If {
            cond: strip_expr(cond),
            then_body: then_body.iter().map(strip_stmt).collect(),
            elif_branches: elif_branches
                .iter()
                .map(|(c, b)| (strip_expr(c), b.iter().map(strip_stmt).collect()))
                .collect(),
            else_body: else_body.iter().map(strip_stmt).collect(),
            span: z(),
        },
        Stmt::IfLet {
            name,
            expr,
            then_body,
            else_body,
            ..
        } => Stmt::IfLet {
            name: name.clone(),
            expr: strip_expr(expr),
            then_body: then_body.iter().map(strip_stmt).collect(),
            else_body: else_body.iter().map(strip_stmt).collect(),
            span: z(),
        },
        Stmt::Match { subject, arms, .. } => Stmt::Match {
            subject: strip_expr(subject),
            arms: arms
                .iter()
                .map(|(p, b)| (strip_pat(p), b.iter().map(strip_stmt).collect()))
                .collect(),
            span: z(),
        },
        Stmt::Return { expr, .. } => Stmt::Return {
            expr: expr.as_ref().map(strip_expr),
            span: z(),
        },
        Stmt::Send {
            slot, source, args, ..
        } => Stmt::Send {
            slot: slot.clone(),
            source: source.clone(),
            args: args.iter().map(strip_expr).collect(),
            span: z(),
        },
        Stmt::Emit { event, args, .. } => Stmt::Emit {
            event: event.clone(),
            args: args.iter().map(strip_expr).collect(),
            span: z(),
        },
        Stmt::Go {
            target,
            args,
            replace,
            ..
        } => Stmt::Go {
            target: target.clone(),
            args: args.iter().map(strip_expr).collect(),
            replace: *replace,
            span: z(),
        },
        Stmt::Back { .. } => Stmt::Back { span: z() },
        Stmt::Reload { target, .. } => Stmt::Reload {
            target: target.clone(),
            span: z(),
        },
        Stmt::Reset { target, .. } => Stmt::Reset {
            target: target.clone(),
            span: z(),
        },
        Stmt::Focus { anchor, .. } => Stmt::Focus {
            anchor: anchor.clone(),
            span: z(),
        },
        Stmt::Abort { .. } => Stmt::Abort { span: z() },
        Stmt::Expr { expr, .. } => Stmt::Expr {
            expr: strip_expr(expr),
            span: z(),
        },
    }
}

fn strip_view_attr(a: &ViewAttr) -> ViewAttr {
    ViewAttr {
        name: a.name.clone(),
        value: strip_expr(&a.value),
        span: z(),
    }
}

fn strip_view_node(n: &ViewNode) -> ViewNode {
    match n {
        ViewNode::Element {
            tag,
            anchor,
            attrs,
            inline_content,
            children,
            ..
        } => ViewNode::Element {
            tag: tag.clone(),
            anchor: anchor.clone(),
            attrs: attrs.iter().map(strip_view_attr).collect(),
            inline_content: inline_content.as_ref().map(strip_expr),
            children: children.iter().map(strip_view_node).collect(),
            span: z(),
        },
        ViewNode::ComponentUse {
            name,
            anchor,
            attrs,
            children,
            ..
        } => ViewNode::ComponentUse {
            name: name.clone(),
            anchor: anchor.clone(),
            attrs: attrs.iter().map(strip_view_attr).collect(),
            children: children.iter().map(strip_view_node).collect(),
            span: z(),
        },
        ViewNode::If {
            cond,
            then_children,
            elif_branches,
            else_children,
            ..
        } => ViewNode::If {
            cond: strip_expr(cond),
            then_children: then_children.iter().map(strip_view_node).collect(),
            elif_branches: elif_branches
                .iter()
                .map(|(c, b)| (strip_expr(c), b.iter().map(strip_view_node).collect()))
                .collect(),
            else_children: else_children.iter().map(strip_view_node).collect(),
            span: z(),
        },
        ViewNode::IfLet {
            name,
            expr,
            then_children,
            else_children,
            ..
        } => ViewNode::IfLet {
            name: name.clone(),
            expr: strip_expr(expr),
            then_children: then_children.iter().map(strip_view_node).collect(),
            else_children: else_children.iter().map(strip_view_node).collect(),
            span: z(),
        },
        ViewNode::Match { subject, arms, .. } => ViewNode::Match {
            subject: strip_expr(subject),
            arms: arms
                .iter()
                .map(|(p, b)| (strip_pat(p), b.iter().map(strip_view_node).collect()))
                .collect(),
            span: z(),
        },
        ViewNode::For {
            item,
            index,
            list,
            key,
            body,
            empty,
            ..
        } => ViewNode::For {
            item: item.clone(),
            index: index.clone(),
            list: strip_expr(list),
            key: key.as_ref().map(strip_expr),
            body: body.iter().map(strip_view_node).collect(),
            empty: empty.iter().map(strip_view_node).collect(),
            span: z(),
        },
        ViewNode::SlotOutlet {
            name,
            params,
            fallback,
            ..
        } => ViewNode::SlotOutlet {
            name: name.clone(),
            params: params
                .iter()
                .map(|(k, e)| (k.clone(), strip_expr(e)))
                .collect(),
            fallback: fallback.iter().map(strip_view_node).collect(),
            span: z(),
        },
        ViewNode::SlotFill {
            name,
            binders,
            inline_expr,
            body,
            ..
        } => ViewNode::SlotFill {
            name: name.clone(),
            binders: binders.clone(),
            inline_expr: inline_expr.as_ref().map(strip_expr),
            body: body.iter().map(strip_view_node).collect(),
            span: z(),
        },
        ViewNode::Chrome { name, body, .. } => ViewNode::Chrome {
            name: name.clone(),
            body: body.iter().map(strip_view_node).collect(),
            span: z(),
        },
        ViewNode::WithStyle { attrs, body, .. } => ViewNode::WithStyle {
            attrs: attrs.iter().map(strip_view_attr).collect(),
            body: body.iter().map(strip_view_node).collect(),
            span: z(),
        },
        ViewNode::Let { name, expr, .. } => ViewNode::Let {
            name: name.clone(),
            expr: strip_expr(expr),
            span: z(),
        },
        ViewNode::Hole(_) => ViewNode::Hole(z()),
    }
}

fn strip_expr(e: &Expr) -> Expr {
    match e {
        Expr::Int(n, _) => Expr::Int(*n, z()),
        Expr::Float(f, _) => Expr::Float(*f, z()),
        Expr::UnitLit(s, _) => Expr::UnitLit(s.clone(), z()),
        Expr::Bool(b, _) => Expr::Bool(*b, z()),
        Expr::Str(s, _) => Expr::Str(s.clone(), z()),
        Expr::Interpolated(ps, _) => Expr::Interpolated(ps.iter().map(strip_expr).collect(), z()),
        Expr::HexColor(s, _) => Expr::HexColor(s.clone(), z()),
        Expr::Anchor(s, _) => Expr::Anchor(s.clone(), z()),
        Expr::Null(_) => Expr::Null(z()),
        Expr::Ident(s, _) => Expr::Ident(s.clone(), z()),
        Expr::Hole(_) => Expr::Hole(z()),
        Expr::Unary { op, expr, .. } => Expr::Unary {
            op: *op,
            expr: Box::new(strip_expr(expr)),
            span: z(),
        },
        Expr::Binary {
            op, left, right, ..
        } => Expr::Binary {
            op: *op,
            left: Box::new(strip_expr(left)),
            right: Box::new(strip_expr(right)),
            span: z(),
        },
        Expr::Coalesce { left, right, .. } => Expr::Coalesce {
            left: Box::new(strip_expr(left)),
            right: Box::new(strip_expr(right)),
            span: z(),
        },
        Expr::Ternary { cond, yes, no, .. } => Expr::Ternary {
            cond: Box::new(strip_expr(cond)),
            yes: Box::new(strip_expr(yes)),
            no: Box::new(strip_expr(no)),
            span: z(),
        },
        Expr::Field {
            base,
            field,
            optional,
            ..
        } => Expr::Field {
            base: Box::new(strip_expr(base)),
            field: field.clone(),
            optional: *optional,
            span: z(),
        },
        Expr::Index { base, index, .. } => Expr::Index {
            base: Box::new(strip_expr(base)),
            index: Box::new(strip_expr(index)),
            span: z(),
        },
        Expr::Call { callee, args, .. } => Expr::Call {
            callee: Box::new(strip_expr(callee)),
            args: args.iter().map(strip_expr).collect(),
            span: z(),
        },
        Expr::NamedArg { name, value, .. } => Expr::NamedArg {
            name: name.clone(),
            value: Box::new(strip_expr(value)),
            span: z(),
        },
        Expr::With { base, fields, .. } => Expr::With {
            base: Box::new(strip_expr(base)),
            fields: fields
                .iter()
                .map(|(k, v)| (k.clone(), strip_expr(v)))
                .collect(),
            span: z(),
        },
        Expr::Match { subject, arms, .. } => Expr::Match {
            subject: Box::new(strip_expr(subject)),
            arms: arms
                .iter()
                .map(|(p, e)| (strip_pat(p), strip_expr(e)))
                .collect(),
            span: z(),
        },
        Expr::Lambda { params, body, .. } => Expr::Lambda {
            params: params.clone(),
            body: Box::new(strip_expr(body)),
            span: z(),
        },
        Expr::Record { fields, .. } => Expr::Record {
            fields: fields
                .iter()
                .map(|(k, v)| (k.clone(), strip_expr(v)))
                .collect(),
            span: z(),
        },
        Expr::List { items, .. } => Expr::List {
            items: items.iter().map(strip_expr).collect(),
            span: z(),
        },
    }
}
