//! Element-control classification and property-test AST helpers (`LLP 1045`, `LLP 1069`, `LLP 1148`).

use crate::ast::{Attr, Expr};
use crate::Span;

/// A property in a test file (LLP 1148 D1).
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyDecl {
    /// Declaration location.
    pub span: Span,
    /// When this property is checked.
    pub kind: PropertyKind,
    /// Authored name; for `never refuses`, the action's name.
    pub name: String,
    /// Predicates in source order.
    pub lines: Vec<PropertyLine>,
}

/// The observations a property quantifies over.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyKind {
    /// Every printed configuration.
    Always,
    /// An input committing this handler, followed by its landing.
    After(String),
    /// A clock advance or an independent landing.
    Clock,
    /// Every attempted commit of the named action.
    NeverRefuses,
}

/// One predicate and its authored location.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyLine {
    /// Line location.
    pub span: Span,
    /// Parsed predicate.
    pub form: PropertyForm,
}

/// A property line's parsed form.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyForm {
    /// A whole root state or derive value.
    Hold {
        /// Bare root name.
        name: String,
        /// Test of its observation.
        test: PropertyTest,
    },
    /// Generalized boolean expression predicate (`expect <expr>`, LLP 1196 D3b).
    /// Inside `after`, `old(slot)` reads the pre-state value of `slot`.
    Expr(Expr),
    /// Every changed root slot belongs to this set; empty means `writes none`.
    OnlyWrites(Vec<String>),
    /// A host command emitted by the step or pair.
    Command {
        /// Command name.
        name: String,
        /// Literal arguments in order.
        args: Vec<PropertyValue>,
    },
}

/// An erased `requires <expr>` precondition clause on a component or action (LLP 1196 D3b).
#[derive(Debug, Clone, PartialEq)]
pub struct RequiresClause {
    /// Boolean precondition expression.
    pub expr: Expr,
    /// Where.
    pub span: Span,
}

/// A literal in the property vocabulary.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    /// A binary64 number.
    Number(f64),
    /// A string.
    String(String),
    /// A boolean.
    Bool(bool),
    /// An absent option.
    None,
    /// Any present option; admitted only in `in`.
    Some,
    /// An empty list.
    EmptyList,
}

/// A test of one value, optionally against its previous observation.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyTest {
    /// Exact printed value.
    Equal(PropertyValue),
    /// Exact previous printed value.
    Old,
    /// Previous number plus this number, in binary64.
    Add(f64),
    /// Previous number minus this number, in binary64.
    Subtract(f64),
    /// Negation of the previous boolean.
    NotOld,
    /// Membership by value or option kind.
    In(Vec<PropertyValue>),
    /// IEEE greater than or equal.
    AtLeast(f64),
    /// IEEE less than or equal.
    AtMost(f64),
    /// A finite integer.
    Whole,
    /// Once this value is seen, the next observation retains it.
    Stays(PropertyValue),
}

/// Whether `positional` is the word `document` in `scroll document`: the
/// view's scroll container is the page's (LLP 1048.003 D4). It is a word,
/// never a name in scope, so checking and lowering read it by spelling.
pub fn is_scroll_document(tag: &str, positional: &Expr) -> bool {
    tag == "scroll" && matches!(positional, Expr::Ident(word, _) if word == "document")
}

/// Whether `positional` is the word `switch` in `input type="checkbox"
/// switch`: HTML's boolean attribute, a checkbox drawn as a switch (LLP
/// 1069.001 D1). A word like `scroll document`, never a name in scope.
pub fn is_input_switch(tag: &str, positional: &Expr) -> bool {
    tag == "input" && matches!(positional, Expr::Ident(word, _) if word == "switch")
}

/// Whether `positional` is the word `multiple` in `input type="file"
/// multiple`: HTML's boolean attribute (LLP 1069.002 D1), a word like
/// `switch`, never a name in scope. `multiple=true` says the same.
pub fn is_input_multiple(tag: &str, positional: &Expr) -> bool {
    tag == "input" && matches!(positional, Expr::Ident(word, _) if word == "multiple")
}

/// The form control an `input` is, by its literal `type` (LLP 1069.001 D1):
/// `Some("checkbox")` for a checkbox (a switch is one too), whose `change`
/// and `input` carry a bool; `Some("radio")` for a radio, whose carry its
/// `value`; `Some("file")` for a file input (LLP 1069.002
/// D1), whose `change` carries a `Picked[]`; `Some("select")` for a
/// `select`, whose `change` and `input` carry the chosen option's value;
/// `None` for a text field or any other element.
pub fn input_control(tag: &str, attrs: &[Attr]) -> Option<&'static str> {
    if tag == "select" {
        return Some("select");
    }
    if tag != "input" {
        return None;
    }
    attrs
        .iter()
        .find(|a| a.name == "type")
        .and_then(|a| match &a.value {
            Expr::Str(t, _) => control_type(t),
            _ => None,
        })
}

/// [`input_control`], or `Some("field")` for a text field whose `select`
/// is HTML's: an `input` that is no control, or a
/// `textarea` that is not the Markdown editor (no `markup`, or literally
/// `none`), whose `select` carries the field's `InputEvent`; or
/// `Some("markdown")` for a textarea that may be the editor, whose `select`
/// carries its `MarkdownSelection` and whose other field events are a text
/// field's, over its source (LLP 1045 D6). What a handler's payload is typed by.
pub fn payload_control(tag: &str, attrs: &[Attr]) -> Option<&'static str> {
    match tag {
        "iframe" => Some("iframe"), // its `navigate=` is the guest's (LLP 1020.002 D2)
        "input" if input_control(tag, attrs).is_none() => Some("field"),
        "textarea" => Some(match attrs.iter().find(|a| a.name == "markup") {
            Some(a) if !matches!(&a.value, Expr::Str(m, _) if m == "none") => "markdown",
            _ => "field",
        }),
        _ => input_control(tag, attrs),
    }
}

/// Whether a [`payload_control`] edits text: a text field's or the
/// Markdown editor's `input`, `selectionchange` and `beforeinput` carry the
/// field's `InputEvent`.
pub fn edits_text(control: Option<&str>) -> bool {
    matches!(control, Some("field" | "markdown"))
}

/// The control an `input`'s literal `type` names; `None` for a text field's
/// (`text`, `password`, `email`, …).
fn control_type(t: &str) -> Option<&'static str> {
    [
        "checkbox",
        "radio",
        "file",
        "range",
        "date",
        "time",
        "datetime-local",
    ]
    .into_iter()
    .find(|kind| t.eq_ignore_ascii_case(kind))
}

/// A non-text HTML `input` kind Exact has not admitted. HTML classifies the
/// `type` attribute ASCII-case-insensitively; return the authored spelling so
/// a refusal can name the value that would change the DOM's node kind.
pub fn unsupported_input_type(value: &Expr) -> Option<&str> {
    match value {
        Expr::Str(kind, _)
            if ["button", "submit", "reset", "image"]
                .into_iter()
                .any(|candidate| kind.eq_ignore_ascii_case(candidate)) =>
        {
            Some(kind)
        }
        Expr::Ternary(_, yes, no, _) => {
            unsupported_input_type(yes).or_else(|| unsupported_input_type(no))
        }
        Expr::Match { some, none, .. } => {
            unsupported_input_type(some).or_else(|| unsupported_input_type(none))
        }
        Expr::EnumMatch { arms, .. } => arms
            .iter()
            .find_map(|arm| unsupported_input_type(&arm.body)),
        Expr::Let { body, .. } => unsupported_input_type(body),
        _ => None,
    }
}

/// Whether `value`, an `input`'s `type`, is a text field's whatever it
/// evaluates to: a text field's literal, or a choice between such literals
/// (`shown ? "text" : "password"`, a password's show and hide). The node is
/// a text field either way, so the choice can be made as the app runs, as
/// the attribute can be set on the web; any other expression could name a
/// control the compiler has to know (LLP 1069.001 D1). A `let` around the
/// choice (a prop read twice, evaluated once) is the same choice.
pub fn text_input_type(value: &Expr) -> bool {
    match value {
        Expr::Str(t, _) => control_type(t).is_none() && unsupported_input_type(value).is_none(),
        Expr::Ternary(_, a, b, _) => text_input_type(a) && text_input_type(b),
        Expr::Let { body, .. } => text_input_type(body),
        _ => false,
    }
}
