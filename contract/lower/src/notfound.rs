//! `implicit_notfound` view synthesis pass (LLP 1116.009 D2, LLP 1210.002 D1).
//!
//! Extracted from `contract/syntax/src/inline.rs` into a dedicated pass in `contract/lower/`
//! so view synthesis for apps without an explicit `notfound` route lives in lowering rather
//! than the AST inliner.

use contract_syntax::{Attr, Expr, File, Node, RoutesDecl, Span, VisitSpans};

/// Whether lowering should synthesize an implicit `notfound` route and screen for `file`.
pub fn needs_implicit_notfound(file: &File) -> bool {
    let Some(routes) = &file.routes else {
        return false;
    };
    !routes.rows.iter().any(|r| r.notfound)
        && root_pattern(routes).is_some_and(|p| !p.contains(':'))
        && matches!(
            file.components.first().and_then(|c| c.view.first()),
            Some(Node::Element { children, .. })
                if children.iter().any(|n| holds_route_each(n, &routes.slot))
        )
}

/// Synthesize the implicit `notfound` screen around each route `for` in `view`, returning
/// `Some(rewritten_view)` when `file` needs one and at least one route `for` was wrapped.
pub fn synthesize_view(file: &File, view: &[Node]) -> Option<Vec<Node>> {
    if !needs_implicit_notfound(file) {
        return None;
    }
    let routes = file.routes.as_ref()?;
    let mut out = view.to_vec();
    let Some(Node::Element { children, .. }) = out.first_mut() else {
        return None;
    };
    wrap(children, routes).then_some(out)
}

fn root_pattern(routes: &RoutesDecl) -> Option<&str> {
    let row = routes.rows.iter().find(|r| r.tab).or(routes.rows.first())?;
    Some(row.pattern.as_str())
}

fn is_route_each(node: &Node, slot: &str) -> bool {
    let Node::Each { list, body, .. } = node else {
        return false;
    };
    let stack = match list {
        Expr::Call(f, args, _) => {
            f == "stack" && matches!(args.as_slice(), [Expr::Ident(name, _)] if name == slot)
        }
        Expr::Member(_, field, _) => field == "stack",
        _ => false,
    };
    stack && holds_route(body)
}

fn holds_route(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Element { attrs, .. } => !attrs
            .iter()
            .any(|a| a.name == "display" && !matches!(a.value, Expr::Str(..))),
        Node::Use { .. } => true,
        Node::When {
            then, otherwise, ..
        } => holds_route(then) || holds_route(otherwise),
        Node::Match { some, none, .. } => holds_route(&some.1) || holds_route(none),
        _ => false,
    })
}

fn holds_route_each(node: &Node, slot: &str) -> bool {
    matches!(node, Node::Element { tag, .. } if tag == "outlet")
        || is_route_each(node, slot)
        || !matches!(node, Node::Use { .. }) && node.children().any(|n| holds_route_each(n, slot))
}

fn wrap(nodes: &mut [Node], routes: &RoutesDecl) -> bool {
    let mut wrapped = false;
    for node in nodes {
        if is_route_each(node, &routes.slot) {
            let Node::Each { var, body, .. } = node else {
                continue;
            };
            if let Some(mut screen) = screen(routes, var) {
                if let Node::When { otherwise, .. } = &mut screen {
                    *otherwise = std::mem::take(body);
                }
                *body = vec![screen];
                wrapped = true;
            }
            continue;
        }
        if !matches!(node, Node::Use { .. }) {
            for list in node.child_lists_mut() {
                wrapped |= wrap(list, routes);
            }
        }
    }
    wrapped
}

fn screen(routes: &RoutesDecl, entry: &str) -> Option<Node> {
    let home = root_pattern(routes)?;
    let text = format!(
        r#"component NotFound
  view
    if {entry}.name == "notfound"
      column position="absolute" inset=0 display="flex" flex-direction="column" testId="not-found"
        header display="flex" align-items="center" padding="8px 16px"
          text "Not Found" role="heading" aria-level=2
        column flex=1 min-height=0 align-items="center" justify-content="center" gap=8 padding="48px 24px" text-align="center"
          image "symbol:alert" width=48 height=48 object-fit="contain" margin-bottom=8 aria-hidden=true
            color="-exact-secondary-label"
          text "Page not found" font="-exact-title3" testId="not-found-title"
          text `There is no page at ${{{entry}.url}}.` color="-exact-secondary-label" max-width=360 testId="not-found-message"
          link href="" margin-top=8 testId="not-found-home"
            text "Go Home"
"#
    );
    let mut parsed = contract_syntax::parse(&text).ok()?;
    let mut node = parsed.components.pop()?.view.pop()?;
    let href = link_href(std::slice::from_mut(&mut node))?;
    href.value = Expr::Str(home.to_owned(), href.value.span());
    let at = routes.span;
    node.visit_spans(&mut |s: &mut Span| *s = at);
    Some(node)
}

fn link_href(nodes: &mut [Node]) -> Option<&mut Attr> {
    nodes.iter_mut().find_map(|node| {
        if !matches!(node, Node::Element { tag, .. } if tag == "link") {
            return node.child_lists_mut().into_iter().find_map(link_href);
        }
        let Node::Element { attrs, .. } = node else {
            return None;
        };
        attrs.iter_mut().find(|a| a.name == "href")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesizes_notfound_branch_for_routed_app_without_notfound() {
        let src = r#"routes nav
  home "/"
  item "/items/:id"

component App
  view
    column
      for e in stack(nav) key=e.id
        if e.name == "home"
          column
            text "Home"
"#;
        let file = contract_syntax::parse(src).expect("parse");
        assert!(needs_implicit_notfound(&file));
        let wrapped = synthesize_view(&file, &file.components[0].view).expect("synthesized");
        let has_notfound = Node::walk(&wrapped).any(|n| {
            matches!(n, Node::Element { attrs, .. } if attrs.iter().any(|a| a.name == "testId" && matches!(&a.value, Expr::Str(s, _) if s == "not-found")))
        });
        assert!(has_notfound);
    }
}
