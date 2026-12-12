//! Read-only single-pass file reference summary for module scoping (`LLP 1243.000` D2.3).
//!
//! Collects local bindings (outside and inside `members`), call names, and data/module
//! sources directly from `&File` without cloning the AST.

use crate::ast::*;
use std::collections::HashSet;

/// Read-only reference summary of a parsed [`File`].
#[derive(Debug, Clone, Default)]
pub struct FileRefSummary {
    /// Local bindings outside `file.members` (excluding synthetic `members.props`/`members.outer`).
    pub bound: HashSet<String>,
    /// Local bindings inside `file.members` (excluding synthetic `members.props`/`members.outer`).
    pub members_bound: HashSet<String>,
    /// Every name called as `name(…)`.
    pub called: HashSet<String>,
    /// Every source named by a resource, send, command, placeholder, or route `pages=`.
    pub sources: HashSet<String>,
}

/// Summarize `file` in a single read-only walk without cloning `file`.
pub fn summary(file: &File) -> FileRefSummary {
    let mut out = FileRefSummary::default();
    for style in &file.styles {
        out.bound
            .extend(style.params.iter().map(|p| p.name.clone()));
        collect_attrs(&style.attrs, false, &mut out.bound, &mut out.called);
        collect_attrs(
            &style.reduced_motion,
            false,
            &mut out.bound,
            &mut out.called,
        );
    }
    for decoration in &file.decorations {
        collect_attrs(&decoration.attrs, false, &mut out.bound, &mut out.called);
    }
    for atom in &file.atoms {
        collect_attrs(&atom.attrs, false, &mut out.bound, &mut out.called);
    }
    for k in &file.keyframes {
        for frame in &k.frames {
            collect_attrs(&frame.attrs, false, &mut out.bound, &mut out.called);
        }
    }
    for f in &file.fns {
        out.bound.extend(f.params.iter().map(|p| p.name.clone()));
        collect_expr(&f.body, &mut out.bound, &mut out.called);
    }
    if let Some(routes) = &file.routes {
        for row in &routes.rows {
            for field in &row.fields {
                match (&*field.name, &field.value) {
                    ("pages", Expr::Call(source, args, _))
                        if !file.fns.iter().any(|f| f.name == *source)
                            && !file.shapes.iter().any(|s| s.name == *source)
                            && !file.enums.iter().any(|e| e.name == *source) =>
                    {
                        out.sources.insert(source.clone());
                        for arg in args {
                            collect_expr(arg, &mut out.bound, &mut out.called);
                        }
                    }
                    _ => collect_expr(&field.value, &mut out.bound, &mut out.called),
                }
            }
        }
    }
    for test in &file.tests {
        for step in &test.steps {
            if let Step::ExpectState { value, .. } = step {
                collect_expr(value, &mut out.bound, &mut out.called);
            }
        }
    }
    for prop in &file.properties {
        collect_property(prop, &mut out.bound, &mut out.called);
    }
    let vnext = file.names.vnext();
    for c in &file.components {
        collect_component(c, vnext, &mut out.bound, &mut out.called, &mut out.sources);
    }
    if let Some(block) = &file.members {
        collect_component(
            block,
            vnext,
            &mut out.members_bound,
            &mut out.called,
            &mut out.sources,
        );
    }
    if let Some(vn) = vnext {
        for expr in vn.prop_defaults.values() {
            collect_expr(expr, &mut out.bound, &mut out.called);
        }
        for a in &vn.asserts {
            collect_expr(&a.lhs, &mut out.bound, &mut out.called);
            if let Some(rhs) = &a.rhs {
                collect_expr(rhs, &mut out.bound, &mut out.called);
            }
        }
        for sc in &vn.assert_scenarios {
            for arg in &sc.args {
                collect_expr(&arg.value, &mut out.bound, &mut out.called);
            }
            for step in &sc.steps {
                match step {
                    crate::ast::vnext::AssertStep::Do { args, .. } => {
                        for arg in args {
                            collect_expr(arg, &mut out.bound, &mut out.called);
                        }
                    }
                    crate::ast::vnext::AssertStep::Expect { lhs, rhs, .. } => {
                        collect_expr(lhs, &mut out.bound, &mut out.called);
                        if let Some(r) = rhs {
                            collect_expr(r, &mut out.bound, &mut out.called);
                        }
                    }
                }
            }
        }
        for p in &vn.previews {
            for opt in &p.options {
                collect_expr(&opt.value, &mut out.bound, &mut out.called);
            }
            for b in &p.provides {
                collect_expr(&b.expr, &mut out.bound, &mut out.called);
            }
            collect_nodes(&p.body, &mut out.bound, &mut out.called);
        }
    }
    out
}

fn collect_component(
    c: &Component,
    vnext: Option<&VNextSyntax>,
    bound: &mut HashSet<String>,
    called: &mut HashSet<String>,
    sources: &mut HashSet<String>,
) {
    bound.extend(c.props.iter().chain(&c.injects).map(|p| p.name.clone()));
    for b in &c.states {
        collect_expr(&b.expr, bound, called);
        bound.insert(b.name.clone());
    }
    bound.extend(
        c.derives
            .iter()
            .map(|b| b.name.clone())
            .chain(c.resources.iter().map(|r| r.name.clone()))
            .chain(c.mutations.iter().map(|m| m.name.clone()))
            .chain(c.actions.iter().map(|a| a.name.clone())),
    );
    for b in c.provides.iter().chain(&c.derives) {
        collect_expr(&b.expr, bound, called);
    }
    for res in &c.resources {
        sources.insert(res.source.clone());
        if let Some(each) = &res.each {
            collect_expr(&each.list, bound, called);
            bound.insert(each.item.clone());
            if let Some(key) = &each.key {
                collect_expr(key, bound, called);
            }
        }
        if let Some(pages) = &res.pages {
            bound.insert(pages.cursor.clone());
            bound.insert(pages.page.clone());
            bound.extend(pages.prev.iter().cloned());
            collect_expr(&pages.next, bound, called);
        }
        for arg in &res.args {
            collect_expr(arg, bound, called);
        }
        if let Some(gate) = &res.gate {
            collect_expr(gate, bound, called);
        }
        if let Some(p) = &res.placeholder {
            sources.insert(p.source.clone());
            for arg in &p.args {
                collect_expr(arg, bound, called);
            }
        }
    }
    for a in &c.actions {
        bound.extend(a.params.iter().map(|p| p.name.clone()));
        for req in &a.requires {
            collect_expr(&req.expr, bound, called);
        }
        collect_stmts(&a.body, bound, called, sources);
    }
    for req in &c.requires {
        collect_expr(&req.expr, bound, called);
    }
    for prop in &c.properties {
        if let PropertyKind::After(act_name) = &prop.kind {
            if let Some(a) = c.actions.iter().find(|a| a.name == *act_name) {
                bound.extend(a.params.iter().map(|p| p.name.clone()));
            }
        }
        collect_property(prop, bound, called);
    }
    for t in &c.tasks {
        collect_expr(&t.timer.0, bound, called);
        for e in t.gate.iter().chain(t.key.iter()) {
            collect_expr(e, bound, called);
        }
    }
    for q in &c.sequences {
        for e in q
            .gate
            .iter()
            .chain(q.key.iter())
            .chain([&q.tracks])
            .chain(q.options.iter().map(|o| &o.1))
        {
            collect_expr(e, bound, called);
        }
    }
    collect_nodes(&c.view, bound, called);
    if let Some(vn) = vnext {
        for ((comp, _), frag) in &vn.fragments {
            if comp == &c.name {
                bound.extend(frag.params.iter().map(|p| p.name.clone()));
                collect_nodes(&frag.body, bound, called);
            }
        }
        if let Some(ch) = vn.chrome.get(&c.name) {
            for e in ch.title.iter().chain(&ch.tab_bar).chain(&ch.bar) {
                collect_expr(e, bound, called);
            }
        }
    }
}

fn collect_property(
    prop: &PropertyDecl,
    bound: &mut HashSet<String>,
    called: &mut HashSet<String>,
) {
    for line in &prop.lines {
        if let PropertyForm::Expr(expr) = &line.form {
            collect_expr(expr, bound, called);
        }
    }
}

fn collect_stmts(
    stmts: &[Stmt],
    bound: &mut HashSet<String>,
    called: &mut HashSet<String>,
    sources: &mut HashSet<String>,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, expr, .. } => {
                collect_expr(expr, bound, called);
                bound.insert(name.clone());
            }
            Stmt::Assign { expr, .. } => collect_expr(expr, bound, called),
            Stmt::Command { name, args, .. } => {
                sources.insert(name.clone());
                for arg in args {
                    collect_expr(arg, bound, called);
                }
            }
            Stmt::Send { source, args, .. } => {
                sources.insert(source.clone());
                for arg in args {
                    collect_expr(arg, bound, called);
                }
            }
            Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => {}
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                collect_expr(cond, bound, called);
                collect_stmts(then, bound, called, sources);
                collect_stmts(otherwise, bound, called, sources);
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                collect_expr(subject, bound, called);
                bound.insert(some.0.clone());
                collect_stmts(&some.1, bound, called, sources);
                collect_stmts(none, bound, called, sources);
            }
            Stmt::MatchArms {
                subject,
                outcome,
                arms,
                ..
            } => {
                collect_expr(subject, bound, called);
                if let Some(o) = outcome {
                    if let Some(g) = &o.gate {
                        collect_expr(g, bound, called);
                    }
                }
                for arm in arms {
                    bound.extend(arm.pattern.bindings().iter().cloned());
                    collect_stmts(&arm.body, bound, called, sources);
                }
            }
            Stmt::Call { args, body, .. } => {
                for arg in args {
                    collect_expr(arg, bound, called);
                }
                collect_stmts(body, bound, called, sources);
            }
        }
    }
}

fn collect_nodes(nodes: &[Node], bound: &mut HashSet<String>, called: &mut HashSet<String>) {
    for node in nodes {
        match node {
            Node::Element {
                tag,
                positional,
                attrs,
                children,
                ..
            } => {
                for e in positional {
                    collect_expr(e, bound, called);
                }
                collect_attrs(attrs, tag == "canvas", bound, called);
                collect_nodes(children, bound, called);
            }
            Node::Use { args, children, .. } => {
                for arg in args {
                    collect_expr(&arg.value, bound, called);
                }
                collect_nodes(children, bound, called);
            }
            Node::When {
                cond,
                then,
                otherwise,
                ..
            } => {
                collect_expr(cond, bound, called);
                collect_nodes(then, bound, called);
                collect_nodes(otherwise, bound, called);
            }
            Node::Each {
                var,
                index,
                list,
                key,
                body,
                ..
            } => {
                collect_expr(list, bound, called);
                bound.insert(var.clone());
                if let Some(idx) = index {
                    bound.insert(idx.clone());
                }
                collect_expr(key, bound, called);
                collect_nodes(body, bound, called);
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                collect_expr(subject, bound, called);
                bound.insert(some.0.clone());
                collect_nodes(&some.1, bound, called);
                collect_nodes(none, bound, called);
            }
            Node::MatchArms {
                subject,
                outcome,
                arms,
                ..
            } => {
                collect_expr(subject, bound, called);
                if let Some(o) = outcome {
                    if let Some(g) = &o.gate {
                        collect_expr(g, bound, called);
                    }
                }
                for arm in arms {
                    bound.extend(arm.pattern.bindings().iter().cloned());
                    collect_nodes(&arm.body, bound, called);
                }
            }
            Node::Let {
                name, value, body, ..
            } => {
                collect_expr(value, bound, called);
                bound.insert(name.clone());
                collect_nodes(body, bound, called);
            }
            Node::WithStyle { attrs, body, .. } => {
                collect_attrs(attrs, false, bound, called);
                collect_nodes(body, bound, called);
            }
            Node::Section {
                attrs, when, body, ..
            } => {
                collect_attrs(attrs, false, bound, called);
                if let Some(w) = when {
                    collect_expr(w, bound, called);
                }
                collect_nodes(body, bound, called);
            }
            Node::Children { .. } | Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => {}
        }
    }
}

fn collect_attrs(
    attrs: &[Attr],
    canvas: bool,
    bound: &mut HashSet<String>,
    called: &mut HashSet<String>,
) {
    for a in attrs {
        if a.name == STYLE_LIST_ATTR {
            collect_style_list(&a.value, bound, called);
            continue;
        }
        if canvas && a.name == "surface" {
            if let Expr::Call(_, args, _) = &a.value {
                for arg in args {
                    collect_expr(arg, bound, called);
                }
                continue;
            }
        }
        collect_expr(&a.value, bound, called);
    }
}

fn collect_style_list(value: &Expr, bound: &mut HashSet<String>, called: &mut HashSet<String>) {
    match value {
        Expr::List(items, _) => {
            for item in items {
                collect_style_list(item, bound, called);
            }
        }
        Expr::Ident(..) | Expr::None(_) => {}
        Expr::Call(_, args, _) => {
            for arg in args {
                collect_expr(arg, bound, called);
            }
        }
        Expr::Ternary(cond, yes, no, _) => {
            collect_expr(cond, bound, called);
            collect_style_list(yes, bound, called);
            collect_style_list(no, bound, called);
        }
        other => collect_expr(other, bound, called),
    }
}

fn collect_expr(e: &Expr, bound: &mut HashSet<String>, called: &mut HashSet<String>) {
    match e {
        Expr::Call(name, args, _) => {
            called.insert(name.clone());
            for arg in args {
                collect_expr(arg, bound, called);
            }
        }
        Expr::EnumMatch {
            subject,
            outcome,
            arms,
            ..
        } => {
            collect_expr(subject, bound, called);
            if let Some(o) = outcome {
                if let Some(g) = &o.gate {
                    collect_expr(g, bound, called);
                }
            }
            for arm in arms {
                bound.extend(arm.pattern.bindings().iter().cloned());
                collect_expr(&arm.body, bound, called);
            }
        }
        _ => {
            for (child, binds) in e.scoped_operands() {
                bound.extend(binds.iter().map(str::to_owned));
                collect_expr(child, bound, called);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::{bindings, calls, sources};

    #[test]
    fn summary_matches_legacy_mutating_collectors() {
        let src = r#"
routes nav:
  articles "/a" Articles pages=loadPages()

type Item = {
  name: string,
}

fn helper(x: number) -> number = x + 1

style Chip(active: bool):
  color=active ? "red" : "blue"

component App:
  state n = helper(1)
  resource items = fetchItems(n) as shape Item[] else empty()
  mutation saved as shape Item
  action run(v: number):
    let tmp = v + 1
    send saved = saveItem(tmp)
  view:
    column style = [Chip(true)]:
      for item, idx in items key=item.name:
        text item.name
"#;
        let file = crate::parse(src).unwrap();
        let sum = summary(&file);
        assert_eq!(sum.bound, bindings(&mut file.clone()));
        assert_eq!(sum.called, calls(&mut file.clone()));
        assert_eq!(sum.sources, sources(&mut file.clone()));
    }
}
