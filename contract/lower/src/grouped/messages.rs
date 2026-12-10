//! The grouped list's refusals that name an edit (LLP 1116.014 D1, LLP 1116.018).

use super::{is, Stray};
use contract_syntax::{Attr, Expr, Node};
use std::collections::HashSet;

/// LLP 1116.014 D1: the edit that puts a `header` or `footer` where UIKit
/// draws one. Its words may change (`text (on ? "A" : "B")`); what comes and
/// goes is a section, since a `header` holds one `text` and nothing else.
pub(super) fn stray_message(stray: &Stray) -> String {
    let (tag, place) = (
        &stray.tag,
        if stray.tag == "header" {
            "first"
        } else {
            "last"
        },
    );
    match stray.flow {
        None => format!(
            "move `{tag}` to the section's {place} line: a section's `header` comes first and its `footer` last"
        ),
        Some("for") => format!(
            "move `{tag}` to the section's {place} line, outside `for`: a section has one `{tag}`"
        ),
        Some(flow) => format!(
            "move `{tag}` to the section's {place} line, outside `{flow}`: a {tag} that changes is `text (cond ? \"A\" : \"B\")` in it, and one that comes and goes means two `section`s under `{flow}`"
        ),
    }
}

/// How many texts an `if` / `else if` / `else` chain chooses between, when
/// every arm is one `text` and the chain has an `else`.
fn texts_chosen(node: &Node) -> Option<usize> {
    let Node::When {
        then, otherwise, ..
    } = node
    else {
        return None;
    };
    let arm = |nodes: &[Node]| match nodes {
        [only] if is(only, "text") => Some(1),
        [inner @ Node::When { .. }] => texts_chosen(inner),
        _ => None,
    };
    Some(arm(then)? + arm(otherwise)?)
}

/// LLP 1116.018: the edit for a `header` or `footer` that holds more than one
/// `text`. A repair told only the rule moved or dropped the status a chain of
/// texts showed; this names the edit that keeps every arm.
pub(super) fn label(tag: &str, children: &[Node]) -> String {
    match children {
        [chain] => match texts_chosen(chain) {
            Some(n) => format!(
                "write this `{tag}`'s {n} texts as one `text` whose words the same conditions choose, in order: `text (first ? \"A\" : second ? \"B\" : \"C\")` for `if first` / `else if second` / `else`. UIKit draws a section's `{tag}` as one string"
            ),
            None if matches!(chain, Node::When { otherwise, .. } if otherwise.is_empty()) => format!(
                "a `{tag}` shown only while a condition holds is two `section`s under that `if`, the same rows in each and the `{tag}` in one: UIKit draws a section's `{tag}` as one string, and a section with one is spaced differently"
            ),
            None => format!("a section's `{tag}` holds one `text`, the words UIKit draws there"),
        },
        _ => format!(
            "a section's `{tag}` holds one `text`, the words UIKit draws there: join its texts into one, or move the others into the section's rows"
        ),
    }
}

/// Whether a label's children are the one text UIKit draws: a `text`, or,
/// after [`fold_label`], a chain of texts kept as written because an arm
/// owns a declaration, which shows one text at a time.
pub(super) fn text_label(children: &[Node]) -> bool {
    matches!(children, [only] if is(only, "text") || fold(only).is_some())
}

/// Whether `c` is a `header` or `footer` lowering folds into one text
/// ([`fold_label`]) when it labels a grouped list's section: the design
/// server's write check leaves its rows to the build (`theme::scan`).
pub(crate) fn folds(c: &Node, declaration_arms: &HashSet<(u32, u8)>) -> bool {
    fold_label(c, declaration_arms).is_some()
}

/// LLP 1116.017 D3: a `header` or `footer` whose one child is an `if` /
/// `else if` / `else` chain, every arm one `text` with the same literal
/// attributes, is that one `text` with its words chosen by the same
/// conditions in order. A `match` among them is read as an `if` is, its
/// words chosen by a `match` expression. `None` leaves the label as
/// written. A chain is not folded away when one of its arms owns a
/// declaration (`declaration_arms`): what the arm owns would go with it.
pub(super) fn fold_label(label: &Node, declaration_arms: &HashSet<(u32, u8)>) -> Option<Node> {
    let Node::Element {
        tag,
        positional,
        attrs,
        children,
        span,
        instance,
    } = label
    else {
        return None;
    };
    if !matches!(tag.as_str(), "header" | "footer") {
        return None;
    }
    let [chain @ (Node::When { .. } | Node::Match { .. })] = children.as_slice() else {
        return None;
    };
    if !declaration_arms.is_empty()
        && Node::walk(children).any(|node| match node {
            Node::When { tag, .. } | Node::Match { tag, .. } => {
                declaration_arms.contains(&(*tag, 0)) || declaration_arms.contains(&(*tag, 1))
            }
            _ => false,
        })
    {
        return None;
    }
    let (words, text_attrs, text_span) = fold(chain)?;
    Some(Node::Element {
        tag: tag.clone(),
        positional: positional.clone(),
        attrs: attrs.clone(),
        children: vec![Node::Element {
            tag: "text".into(),
            positional: vec![words],
            attrs: text_attrs,
            children: Vec::new(),
            span: text_span,
            instance: *instance,
        }],
        span: *span,
        instance: *instance,
    })
}

/// The chain's words as one expression, with the attributes every arm shares.
fn fold(node: &Node) -> Option<(Expr, Vec<Attr>, contract_syntax::Span)> {
    let arm = |nodes: &[Node]| -> Option<(Expr, Vec<Attr>, contract_syntax::Span)> {
        match nodes {
            [Node::Element {
                tag,
                positional,
                attrs,
                children,
                span,
                ..
            }] if tag == "text" && positional.len() == 1 && children.is_empty() => {
                Some((positional[0].clone(), attrs.clone(), *span))
            }
            [inner @ (Node::When { .. } | Node::Match { .. })] => fold(inner),
            _ => None,
        }
    };
    // A constant `if` with one live arm around an owning arm is that arm.
    if let Node::When {
        cond: Expr::Bool(on, _),
        then,
        otherwise,
        ..
    } = node
    {
        let (live, dead) = if *on {
            (then, otherwise)
        } else {
            (otherwise, then)
        };
        if dead.is_empty() {
            return arm(live);
        }
    }
    let (first, second) = match node {
        Node::When {
            then, otherwise, ..
        } => (then.as_slice(), otherwise.as_slice()),
        Node::Match { some, none, .. } => (some.1.as_slice(), none.as_slice()),
        _ => return None,
    };
    let (yes, yes_attrs, at) = arm(first)?;
    let (no, no_attrs, _) = arm(second)?;
    if !same_literals(&yes_attrs, &no_attrs) {
        return None;
    }
    let (yes, no) = (Box::new(yes), Box::new(no));
    // A `match`'s words are a `match` expression, its arm's name bound in
    // the `some` words as in the `some` arm.
    let words = match node {
        Node::Match {
            subject,
            some: (var, _),
            span,
            ..
        } => Expr::Match {
            subject: Box::new(subject.clone()),
            var: var.clone(),
            some: yes,
            none: no,
            span: *span,
        },
        Node::When { cond, span, .. } => Expr::Ternary(Box::new(cond.clone()), yes, no, *span),
        _ => return None,
    };
    Some((words, yes_attrs, at))
}

/// Whether two arms' attributes are the same names with the same literal
/// values, so the one text can carry them.
fn same_literals(a: &[Attr], b: &[Attr]) -> bool {
    let literal = |e: &Expr| match e {
        Expr::Str(s, _) => Some(format!("s{s}")),
        Expr::Number(n, _) => Some(format!("n{n}")),
        Expr::Bool(v, _) => Some(format!("b{v}")),
        _ => None,
    };
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.name == y.name
                && literal(&x.value).is_some()
                && literal(&x.value) == literal(&y.value)
        })
}
