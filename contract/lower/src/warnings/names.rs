//! A control with no accessible name does not compile (LLP 1172.024 V11).
//!
//! A control is an element a person presses, edits or picks with: a `button`, a `link`, a
//! text field (`input` of a text type, `textarea`), a checkbox or switch, a radio button, a slider
//! (`range`), a date or time picker, a file picker, a `select` and each of its `option`s, and any
//! element with a written widget role. Its name
//! is the first of: a non-empty `aria-labelledby`; a non-empty `aria-label`; and, for a
//! button, a link, an option and a role named from its content, that content: a text that is not the empty string, or
//! an image with a non-empty `alt`, anywhere inside it. Nothing else names it: a
//! `placeholder` is gone once the field holds text and is no `accessibilityLabel` on
//! UIKit, and a symbol's own name is the glyph's ("plus"), not what the control does, and
//! nothing on the web. This is WAI-ARIA's accessible name computation (accname 1.2 §4.3,
//! steps 2B, 2C and 2F; HTML-AAM's `alt` for an image) cut to what UIKit also carries as
//! a control's `accessibilityLabel`. A control hidden from assistive technology
//! (`aria-hidden`) needs none. A name the compiler cannot see is accepted: a text or label
//! bound to state (whether it is empty at run time is the walk's to read), and a use or
//! slot left unexpanded. A drawn shape takes its activation from a named control around it.

use super::BOXES;
use crate::LowerError;
use contract_syntax::{Attr, Expr, Node, Span, TemplatePart};
use std::collections::BTreeSet;

/// Why a control has no name, one diagnostic id each, in the order a better name wins: a
/// control's name is `None` of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Unnamed {
    /// It shows only an image with no name: drawn, and read as nothing.
    Image,
    /// Nothing names it.
    Nothing,
}

/// WAI-ARIA 1.2's widget roles a person acts on (§5.3.2, without `progressbar` and
/// `tabpanel`, which take no input): a written one makes any element a control.
const WIDGETS: &[&str] = &[
    "button",
    "checkbox",
    "gridcell",
    "link",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "scrollbar",
    "searchbox",
    "slider",
    "spinbutton",
    "switch",
    "tab",
    "textbox",
    "treeitem",
];

/// The widget roles named from their content (WAI-ARIA 1.2 §5.2.8.4).
const FROM_CONTENT: &[&str] = &[
    "button",
    "checkbox",
    "gridcell",
    "link",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "switch",
    "tab",
    "treeitem",
];

/// The kind of control a `tag` element is, and whether its content names it; `None` for
/// one that is no control. A written widget role makes any element one.
fn kind(tag: &str, attrs: &[Attr]) -> Option<(&'static str, bool)> {
    Some(match tag {
        "button" => ("button", true),
        "link" => ("link", true),
        "option" => ("picker row", true),
        "textarea" => ("text field", false),
        "select" => ("picker", false),
        // A hidden input is no control: nothing shows it or reads it.
        "input"
            if super::literal(attrs, "type").is_some_and(|t| t.eq_ignore_ascii_case("hidden")) =>
        {
            return None
        }
        "input" => match contract_syntax::input_control(tag, attrs) {
            None => ("text field", false),
            Some("checkbox") => ("checkbox or switch", false),
            Some("radio") => ("radio button", false),
            Some("range") => ("slider", false),
            Some("file") => ("file picker", false),
            Some(_) => ("date or time picker", false),
        },
        _ => {
            let role = super::literal(attrs, "role").and_then(super::roles::applied)?;
            let role = WIDGETS.iter().find(|w| **w == role)?;
            (role, FROM_CONTENT.contains(role))
        }
    })
}

/// Whether a value is the empty string, or only white space, as written.
fn blank(value: &Expr) -> bool {
    match value {
        Expr::Str(v, _) => v.trim().is_empty(),
        Expr::Template(parts, _) => parts.iter().all(|p| match p {
            TemplatePart::Text(t) => t.trim().is_empty(),
            TemplatePart::Expr(e) => blank(e),
        }),
        _ => false,
    }
}

/// Whether the last written `name` is there and not blank.
fn given(attrs: &[Attr], name: &str) -> bool {
    (attrs.iter().rev().find(|a| a.name == name)).is_some_and(|a| !blank(&a.value))
}

fn hidden(attrs: &[Attr]) -> bool {
    let hidden = attrs.iter().rev().find(|a| a.name == "aria-hidden");
    hidden.is_some_and(|a| match &a.value {
        Expr::Bool(b, _) => *b,
        Expr::Str(v, _) => v != "false",
        _ => true,
    })
}

/// Whether an element names itself.
fn own(attrs: &[Attr]) -> bool {
    given(attrs, "aria-labelledby") || given(attrs, "aria-label")
}

/// Why `nodes` give no name as content, or `None` when one of them does. An `if`, `for` or
/// `match` gives what its best arm does; a use, a slot and an element this walk does not
/// know are given the benefit of the doubt.
fn content(nodes: &[Node], in_svg: bool) -> Option<Unnamed> {
    let best = |nodes: &mut dyn Iterator<Item = Option<Unnamed>>| nodes.min();
    best(&mut nodes.iter().map(|node| {
        match node {
            Node::Element {
                tag,
                positional,
                attrs,
                children,
                ..
            } => match tag.as_str() {
                _ if own(attrs) => None,
                "text" | "p" | "strong" | "em" | "tspan" => match positional.first() {
                    Some(v) => blank(v).then_some(Unnamed::Nothing),
                    None => content(children, in_svg),
                },
                "image" => (!given(attrs, "alt")).then_some(Unnamed::Image),
                // An `svg`'s shapes are drawn and read as nothing; its `text` is words.
                "svg" => content(children, true).min(Some(Unnamed::Image)),
                "blockquote" | "ul" | "ol" | "li" => content(children, in_svg),
                t if BOXES.contains(&t) || in_svg => content(children, in_svg),
                _ => None,
            },
            Node::Use { .. } | Node::Children { .. } => None,
            node => best(&mut node.child_lists().into_iter().map(|l| content(l, in_svg)))
                .unwrap_or(Some(Unnamed::Nothing)),
        }
    }))
    .unwrap_or(Some(Unnamed::Nothing))
}

/// The refusal for a `tag` element that is a control with no name.
fn unnamed(
    tag: &str,
    positional: &[Expr],
    attrs: &[Attr],
    children: &[Node],
) -> Option<(&'static str, String)> {
    let (kind, from_content) = kind(tag, attrs)?;
    if hidden(attrs) || own(attrs) {
        return None;
    }
    let why = match positional.first() {
        _ if !from_content => Unnamed::Nothing,
        Some(v) if !blank(v) => return None,
        _ => content(children, false)?,
    };
    Some(match why {
        Unnamed::Image => ("lower-control-image-unnamed", format!(
            "this {kind} shows only an image with no name: the web reads it as just \"{kind}\", and VoiceOver by the symbol's own name, not what it does. Name it: `aria-label=\"Add\"` on it, beside its `image`"
        )),
        Unnamed::Nothing if from_content => ("lower-control-unnamed", format!(
            "this {kind} has no name: it holds no text and writes no `aria-label`, so it is blank to a person and just \"{kind}\" to VoiceOver. Give it text (a `text \"Save\"` inside it), or `aria-label=\"Save\"`"
        )),
        Unnamed::Nothing => ("lower-control-unnamed", format!(
            "this {kind} has no name: nothing labels it{}, so VoiceOver reads just \"{kind}\" and a person on a screen reader cannot tell what it sets. Give it `aria-label=\"…\"` saying what it sets (`aria-label=\"Email\"`), or `aria-labelledby` with the `id` of the `text` that labels it",
            if given(attrs, "placeholder") { " (a `placeholder` is no name: it is gone once the field holds text, and VoiceOver does not read it as the label)" } else { "" },
        )),
    })
}

/// The refusals of V11 over the expanded root, once for each place an element is written,
/// whichever use of it draws it so: a control with no name (`lower-control-unnamed`), one
/// that shows only an image with no name (`lower-control-image-unnamed`), and `press` on an
/// element that is no control (`lower-press-not-control`). Each names the edit.
pub(crate) fn refusals(view: &[Node]) -> Vec<LowerError> {
    fn walk(nodes: &[Node], seen: &mut BTreeSet<Span>, out: &mut Vec<LowerError>) {
        for node in nodes {
            if let Node::Element {
                tag,
                positional,
                attrs,
                children,
                span,
                ..
            } = node
            {
                let refused = match unnamed(tag, positional, attrs, children) {
                    Some(refused) => Some(refused),
                    None if kind(tag, attrs).is_none()
                        && attrs.iter().any(|a| a.name == "press") => Some(("lower-press-not-control", format!(
                        "`press` on a `{tag}`, which is no control: a screen reader is not told it can be pressed. Make it a `button` holding this content, with text inside it or an `aria-label` for its name"
                    ))),
                    None => None,
                };
                if let Some((id, message)) = refused.filter(|_| seen.insert(*span)) {
                    out.push(LowerError {
                        id,
                        message,
                        span: *span,
                    });
                }
            }
            for list in node.child_lists() {
                walk(list, seen, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(view, &mut BTreeSet::new(), &mut out);
    out
}
