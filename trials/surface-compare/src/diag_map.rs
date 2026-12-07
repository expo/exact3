//! What the trial surface says when it refuses: its own refusals, phrased
//! in its spelling, and the compiler's diagnostics translated into it, so
//! that a comparison of the two surfaces does not also compare how their
//! messages are worded. Every diagnostic keeps its id and its span, which
//! points into the trial surface's own text.

use contract::CompileError;
use contract_syntax::Span;

/// A refusal of the trial surface's reader or lowering.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub id: &'static str,
    pub message: String,
    pub span: Span,
}

impl Refusal {
    pub fn new(id: &'static str, message: impl Into<String>, span: Span) -> Self {
        Refusal { id, message: message.into(), span }
    }
}

impl From<Refusal> for CompileError {
    fn from(r: Refusal) -> Self {
        CompileError {
            pass: "tsx",
            id: r.id.into(),
            message: r.message,
            span: r.span,
            file: None,
            related: Box::new([]),
        }
    }
}

/// Why a construct the trial surface leaves out is left out, and what to
/// write instead.
pub fn why_not(word: &str) -> &'static str {
    match word {
        "for" | "while" | "do" | "break" | "continue" => {
            "a handler runs no loops; compute a new list with `xs.map`, `xs.filter` or `xs.concat` and assign it"
        }
        "class" | "this" | "new" => "a component is a function returning JSX; its state is `const x = state(…)`",
        "use" => "state is `const x = state(…)`, a derived value is a plain `const`, and an effect is a `task` or a mutation's `then`",
        "await" | "async" => "a request is a `resource` or a `mutation`; its answer arrives as a new state, read by the view and by `then`",
        "try" | "throw" => "a failed request is read with `failed(m)`; nothing is thrown",
        "switch" => "write `if … else if …`, or `match(x, { … })` over a union",
        "return" => "a handler ends where its block ends; its writes publish together",
        "let" | "var" => "a handler's local value is `const`; state changes by assignment",
        "function" => "a handler is declared in the component's body, beside its `const`s",
        "typeof" | "delete" | "void" => "values are typed when written; there is nothing to inspect at run time",
        _ => "the trial surface is a closed subset: declarations, handlers and JSX",
    }
}

/// Contract's words a code span may hold alone and still be Contract's,
/// not an author's name, unless the author wrote the word in the program;
/// any other lone name in backticks is the author's and is kept as written.
const KEYWORDS: &[&str] =
    &["let", "derive", "shape", "action", "none", "bool", "for", "refresh", "if", "send", "case"];

/// Ordered rewrites of Contract's spelling to the trial surface's, in prose
/// and in code alike. Each matches whole words only: an end that is a
/// letter, digit or `_` must not continue a longer word.
const REWRITES: &[(&str, &str)] = &[
    ("`let ", "`const "),
    ("`let`", "`const`"),
    ("case some(", "some: ("),
    ("case none =>", "none: () =>"),
    ("send mutation = source(args)", "send(mutation, source(args))"),
    ("`derive`s", "derived `const`s"),
    ("`derive`", "derived `const`"),
    ("derive ", "derived value "),
    ("`shape", "`type"),
    ("shapes", "types"),
    ("shape", "type"),
    ("`action ", "`function "),
    ("`action`", "handler"),
    ("an action", "a handler"),
    ("actions", "handlers"),
    ("action", "handler"),
    ("`none`", "`undefined`"),
    ("bool", "boolean"),
    ("`for ", "`xs.map((x) => "),
    ("`refresh ", "`refresh("),
    ("`if ", "`{cond && "),
    ("in Contract", "in the trial surface"),
];

/// A compiler diagnostic in the trial surface's words, with its id, span
/// and related notes kept; `names` are the words of the program's text.
pub fn translate(e: &CompileError, names: &[&str]) -> CompileError {
    let mut out = e.clone();
    out.message = match e.id.as_str() {
        // An object literal whose type nothing names reaches the checker as
        // a call of `{}`.
        "type-unknown-function" if e.message.starts_with("`{}`") => {
            "this object's type is not known here: name it, `{ … } as Item`".into()
        }
        _ => words(&e.message, names),
    };
    for r in out.related.iter_mut() {
        r.note = words(&r.note, names);
    }
    out
}

pub fn ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The byte offsets where `word` stands in `text` as a whole word.
pub fn find_words(text: &str, word: &str) -> Vec<usize> {
    let starts = word.starts_with(ident_char);
    let ends = word.ends_with(ident_char);
    (text.match_indices(word).map(|(i, _)| i))
        .filter(|&i| !starts || !text[..i].ends_with(ident_char))
        .filter(|&i| !ends || !text[i + word.len()..].starts_with(ident_char))
        .collect()
}

/// `text` with every whole-word `from` written `to`.
fn replace_words(text: &str, from: &str, to: &str) -> String {
    let (mut out, mut last) = (String::new(), 0);
    for i in find_words(text, from) {
        out.push_str(&text[last..i]);
        out.push_str(to);
        last = i + from.len();
    }
    out.push_str(&text[last..]);
    out
}

/// A name an author wrote, alone in backticks.
fn authored(code: &str, names: &[&str]) -> bool {
    let name = !code.is_empty() && code.chars().all(ident_char);
    name && (!KEYWORDS.contains(&code) || names.contains(&code))
}

fn words(text: &str, names: &[&str]) -> String {
    // An author's name in backticks, alone or bound by a `let`, is kept as
    // written: set aside, then put back once the rewrites are done.
    let mut kept = Vec::new();
    let marked: Vec<String> = (text.split('`').enumerate())
        .map(|(i, c)| {
            let bound = c.strip_prefix("let ").and_then(|r| r.split(|ch| !ident_char(ch)).next());
            let (pre, k) = match bound.filter(|b| authored(b, names)) {
                _ if i % 2 == 1 && authored(c, names) => ("", c),
                Some(b) if i % 2 == 1 => ("let ", b),
                _ => return c.to_string(),
            };
            kept.push(k.to_string());
            format!("{pre}\u{1}{}\u{1}{}", kept.len() - 1, &c[pre.len() + k.len()..])
        })
        .collect();
    let mut out = marked.join("`");
    for (from, to) in REWRITES {
        out = replace_words(&out, from, to);
    }
    for (i, k) in kept.iter().enumerate() {
        out = out.replacen(&format!("\u{1}{i}\u{1}"), k, 1);
    }
    // Code spans: `mutation m as type T` is a `mutation<T>()` call,
    // `option<T>` is `T | undefined`, `press=f` is `onPress={f}`.
    let spans: Vec<String> = out.split('`').map(String::from).collect();
    let code = |i: usize, c: &str| {
        if i % 2 == 0 {
            return c.to_string();
        }
        if let Some((name, ty)) =
            c.strip_prefix("mutation ").and_then(|r| r.split_once(" as type "))
        {
            return format!("const {name} = mutation<{ty}>()");
        }
        if let Some(inner) = c.strip_prefix("option<").and_then(|r| r.strip_suffix('>')) {
            return format!("{inner} | undefined");
        }
        match c.split_once('=') {
            Some((event @ ("press" | "input" | "change" | "submit"), f)) if !f.starts_with('{') => {
                format!("on{}{}={{{f}}}", event[..1].to_uppercase(), &event[1..])
            }
            _ => c.to_string(),
        }
    };
    spans.iter().enumerate().map(|(i, c)| code(i, c)).collect::<Vec<_>>().join("`")
}
