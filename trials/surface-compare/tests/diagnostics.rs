//! The trial surface refuses what it leaves out in its own words, and the
//! compiler's diagnostics on its programs read in its spelling: no
//! Contract-only spelling survives translation, and every span points into
//! the trial surface's text.

use contract::CompileError;
use surface_compare::diag_map::{find_words, ident_char, translate};
use surface_compare::{compile_tsx, front_end};

/// A component around `body` (its members) and `view` (its JSX).
fn app(body: &str, view: &str) -> String {
    format!("type Item = {{ name: string; price: number }};\n\nfunction App() {{\n{body}\n  return (\n    <column>\n{view}\n    </column>\n  );\n}}\n")
}

const OK_VIEW: &str = "      <button onPress={go} testId=\"go\">Go</button>";

/// Spellings that exist only in Contract, matched as whole words: a
/// translated message holding one is untranslated.
const CONTRACT_ONLY: &[&str] = &[
    "`let ",
    "case some",
    "case none",
    "send ",
    "`derive",
    "derive",
    "shape",
    "action",
    "actions",
    "press=",
    "input=",
    "change=",
    "option<",
    "`none`",
    "bool",
    "`for ",
    "`refresh ",
    "`if ",
    "stdlib",
    "`handler ",
];

/// The Contract-only spelling a translated message still holds, if any:
/// a word of [`CONTRACT_ONLY`] anywhere, and in code a union's `case`, a
/// `state` or `task` declaration, an unbraced handler binding
/// (`press=save`) or a binder the reader made (`__v1`).
fn leaks(message: &str) -> Option<&'static str> {
    for c in message.split('`').skip(1).step_by(2) {
        // `kw` followed by a space and a name, as Contract declares.
        let declares = |kw: &str, upper: bool| {
            find_words(c, kw).iter().any(|&i| {
                let next = c[i + kw.len()..].strip_prefix(' ');
                next.is_some_and(|n| {
                    n.starts_with(|ch: char| ch.is_alphabetic() && (!upper || ch.is_uppercase()))
                })
            })
        };
        for (kw, upper, found) in
            [("case", true, "case [A-Z]"), ("state", false, "state "), ("task", false, "task ")]
        {
            if declares(kw, upper) {
                return Some(found);
            }
        }
        if c.contains("__v") {
            return Some("__v");
        }
        let unbraced = c.match_indices('=').any(|(i, _)| {
            c[..i].ends_with(ident_char) && c[i + 1..].starts_with(|n: char| n.is_ascii_lowercase())
        });
        if unbraced {
            return Some("an unbraced handler");
        }
    }
    let plain = message.replace("boolean", "");
    CONTRACT_ONLY.iter().copied().find(|w| !find_words(&plain, w).is_empty())
}

/// Constructs the trial surface leaves out: each refused by the reader,
/// with its id, at its line.
#[test]
fn left_out_constructs_are_refused_in_the_surfaces_words() {
    let cases: &[(&str, &str, &str, u32)] = &[
        ("while", "  const n = state(0);\n  function go() {\n    while (n < 3) { n = n + 1; }\n  }", "tsx-refused", 6),
        ("for", "  const n = state(0);\n  function go() {\n    for (const i of [1]) { n = i; }\n  }", "tsx-refused", 6),
        ("a hook", "  const [n, setN] = useState(0);\n  function go() {}", "tsx-hook", 4),
        ("an effect hook", "  const e = useEffect(go);\n  function go() {}", "tsx-hook", 4),
        ("a closure", "  const n = state(0);\n  const bump = () => n + 1;\n  function go() {}", "tsx-refused", 5),
        ("an update", "  const n = state(0);\n  function go() {\n    n++;\n  }", "tsx-refused", 6),
        ("a mutation in place", "  const xs = state<Item[]>([]);\n  function go() {\n    xs.push({ name: \"a\", price: 1 } as Item);\n  }", "tsx-refused", 6),
        ("await", "  const n = state(0);\n  function go() {\n    n = await load();\n  }", "tsx-refused", 6),
        ("try", "  function go() {\n    try { save(); } catch (e) {}\n  }", "tsx-refused", 5),
        ("a mutable local", "  function go() {\n    let x = 1;\n  }", "tsx-refused", 5),
    ];
    for (what, body, id, line) in cases {
        let err = front_end(&app(body, OK_VIEW)).expect_err(what);
        assert_eq!((err.id.as_str(), err.span.line), (*id, *line), "{what}: {err:?}");
        assert_eq!(leaks(&err.message), None, "{what}: {}", err.message);
    }
    let class = front_end("class App {}\n").expect_err("a class");
    assert_eq!((class.id.as_str(), class.span.line), ("tsx-refused", 1));
    let block = app(
        "  const n = state(0);\n  function go() {}",
        "      <button onPress={() => { n = n + 1; }} testId=\"b\">B</button>",
    );
    let err = front_end(&block).expect_err("a handler with a body");
    assert_eq!(err.id, "tsx-refused", "{err:?}");
    let spread = app("  function go() {}", "      <button {...props}>B</button>");
    assert_eq!(front_end(&spread).expect_err("spread props").id, "tsx-refused");
}

/// Programs the trial surface reads and the compiler refuses: every
/// diagnostic, translated, keeps its id and its line, and fewer than one in
/// twenty keeps a Contract-only spelling.
#[test]
fn compiler_diagnostics_are_translated() {
    let (all, leaked) = diagnostics(true);
    assert!(all >= 12, "{all} diagnostics");
    assert!(
        leaked.len() * 20 < all,
        "{} of {all} untranslated:\n{}",
        leaked.len(),
        leaked.join("\n")
    );
}

/// The seed: the compiler's own wording, untranslated, fails the same
/// threshold, so the check above is one that can fail.
#[test]
fn the_translation_check_refuses_the_compilers_own_wording() {
    let (all, leaked) = diagnostics(false);
    assert!(leaked.len() * 20 >= all, "only {} of {all} leak untranslated", leaked.len());
}

/// Every diagnostic of the cases below, translated or not, and those that
/// keep a Contract-only spelling.
fn diagnostics(translated: bool) -> (usize, Vec<String>) {
    let cases: &[(&str, &str, &str, u32)] = &[
        (
            "a read after a write",
            "  const items = state<Item[]>([]);\n  const message = state(\"\");\n  function go() {\n    items = items.concat([{ name: \"Tea\", price: 3 } as Item]);\n    message = `${items.length} items`;\n  }",
            "analyze-read-after-assign",
            8,
        ),
        ("a wrong type", "  const n = state(0);\n  function go() {\n    n = \"many\";\n  }", "", 6),
        ("an unknown name", "  function go() {}", "", 0),
        ("an untyped object", "  const xs = state<Item[]>([]);\n  const ys = xs.concat([{ name: \"a\", price: 1 }]);\n  function go() {}", "", 5),
        ("a write to a derived value", "  const n = state(0);\n  const d = n * 2;\n  function go() {\n    d = 1;\n  }", "", 7),
        ("a send to a state", "  const n = state(0);\n  function go() {\n    send(n, save(1));\n  }", "", 6),
        ("an option read as a value", "  const r = mutation<Item>();\n  const p = r.price;\n  function go() {}", "", 5),
        ("an unknown handler", "  const n = state(0);\n  function other() {}", "", 0),
        ("a list without a key field", "  const xs = state<Item[]>([]);\n  function go() {}", "", 0),
        ("a refresh of a state", "  const n = state(0);\n  function go() {\n    refresh(n);\n  }", "", 6),
        ("a number as a condition", "  const n = state(0);\n  const shown = n ? \"a\" : \"b\";\n  function go() {}", "", 5),
        ("a missing argument", "  const n = state(0);\n  function go(x: number) {\n    n = x;\n  }", "", 0),
    ];
    let views = [
        ("an unknown name", "      <text testId=\"t\">{missing}</text>\n      <button onPress={go} testId=\"go\">Go</button>"),
        ("an unknown handler", "      <button onPress={go} testId=\"go\">Go</button>"),
        ("a list without a key field", "      {xs.map((x) => <text key={x.id} testId=\"t\">{x.name}</text>)}\n      <button onPress={go} testId=\"go\">Go</button>"),
        ("a missing argument", "      <button onPress={go} testId=\"go\">Go</button>"),
    ];
    let (mut all, mut leaked) = (0, Vec::new());
    for (what, body, id, line) in cases {
        let view = views.iter().find(|(w, _)| w == what).map_or(OK_VIEW, |(_, v)| v);
        let text = app(body, view);
        let errors = match translated {
            true => compile_tsx(&text).expect_err(what),
            false => surface_compare::compile::compile(front_end(&text).unwrap()).expect_err(what),
        };
        let lines = text.lines().count() as u32;
        if !id.is_empty() {
            assert!(errors.iter().any(|e| e.id == *id), "{what}: {errors:#?}");
        }
        if *line > 0 {
            assert!(
                errors.iter().any(|e| e.span.line == *line),
                "{what}: no diagnostic at line {line}: {errors:#?}"
            );
        }
        for e in &errors {
            assert!((1..=lines).contains(&e.span.line), "{what}: {e:?} points outside the text");
            all += 1;
            let notes = e.related.iter().map(|r| r.note.as_str());
            if let Some(word) = std::iter::once(e.message.as_str()).chain(notes).find_map(leaks) {
                leaked.push(format!("{what}: `{word}` in {}", e.message));
            }
        }
    }
    assert!(!CONTRACT_ONLY.is_empty());
    (all, leaked)
}

/// Inputs that once panicked or overflowed the stack: each is a spanned
/// refusal of the trial surface's own.
#[test]
fn malformed_and_deep_inputs_are_refused_not_panicked_on() {
    let number = app("  const n = state(1.2.3);\n  function go() {}", OK_VIEW);
    let err = front_end(&number).expect_err("1.2.3");
    assert_eq!((err.id.as_str(), err.span.line, err.span.col), ("tsx-lex", 4, 19), "{err:?}");
    assert!(err.message.contains("at most one decimal point"), "{}", err.message);
    assert!(front_end(&app("  const n = state(1.25);\n  function go() {}", OK_VIEW)).is_ok());
    let escape = app(
        "  function go() {}",
        "      <text>{\"\\é\"}</text>\n      <button onPress={go} testId=\"go\">Go</button>",
    );
    let err = front_end(&escape).expect_err("an escape before a multi-byte character");
    assert_eq!((err.id.as_str(), err.span.line, err.span.col), ("tsx-lex", 7, 15), "{err:?}");
    assert!(err.message.contains("`\\é` is no escape"), "{}", err.message);
    let template = app(
        "  function go() {}",
        "      <text>{`a\\é`}</text>\n      <button onPress={go} testId=\"go\">Go</button>",
    );
    assert_eq!(front_end(&template).expect_err("in a template").id, "tsx-lex");
    let kept = app("  function go() {}", "      <text>{\"a\\\"b\\\\c é\"}</text>\n      <button onPress={go} testId=\"go\">Go</button>");
    assert!(front_end(&kept).is_ok());
    // Each form nested far deeper than any program, on a thread with the
    // stack Rust gives a thread by default (2 MiB): one refusal, at the
    // shared limit. Without the limit, each overflows it.
    let n = 5_000;
    let unary = app(
        &format!("  const b = state(true);\n  const c = {}b;\n  function go() {{}}", "!".repeat(n)),
        OK_VIEW,
    );
    let jsx = app(
        "  function go() {}",
        &format!("{}{}\n{OK_VIEW}", "<row>".repeat(n), "</row>".repeat(n)),
    );
    let block = app(
        &format!(
            "  const b = state(true);\n  function go() {{\n{}{}\n  }}",
            "if (b) {".repeat(n),
            "}".repeat(n)
        ),
        OK_VIEW,
    );
    let chain = app(
        &format!(
            "  const b = state(true);\n  function go() {{\n    if (b) {{}}{}\n  }}",
            " else if (b) {}".repeat(n)
        ),
        OK_VIEW,
    );
    let paren = app(
        &format!("  const c = {}1{};\n  function go() {{}}", "(".repeat(n), ")".repeat(n)),
        OK_VIEW,
    );
    for (what, text) in
        [("unary", unary), ("jsx", jsx), ("block", block), ("else-if", chain), ("paren", paren)]
    {
        let found = std::thread::Builder::new()
            .stack_size(1 << 21)
            .spawn(move || front_end(&text).map(|_| ()).expect_err(what))
            .unwrap()
            .join()
            .unwrap_or_else(|_| panic!("{what}: the reader overflowed"));
        assert_eq!(found.id, "tsx-depth", "{what}: {found:?}");
    }
    // Within the limit, each form reads.
    let shallow = app("  const b = state(true);\n  const c = !!!!b;\n  function go() {\n    if (b) { if (b) { b = false; } }\n  }", "      <row><row><text>x</text></row></row>\n      <button onPress={go} testId=\"go\">Go</button>");
    assert!(front_end(&shallow).is_ok());
}

/// A declaration's options are its own, each written once, refused at
/// the key that is not.
#[test]
fn unknown_and_repeated_options_are_refused_at_their_key() {
    let resource = "  const signedIn = state(true);\n  const notes = resource<Item[]>(load(), { wen: signedIn });\n  function go() {}";
    let err = front_end(&app(resource, OK_VIEW)).expect_err("an unknown resource option");
    assert_eq!((err.id.as_str(), err.span.line, err.span.col), ("tsx-option", 5, 44), "{err:?}");
    assert_eq!(err.message, "a resource takes `when`, not `wen`");
    let twice = "  const a = state(true);\n  const notes = resource<Item[]>(load(), { when: a, when: a });\n  function go() {}";
    let err = front_end(&app(twice, OK_VIEW)).expect_err("a repeated resource option");
    assert_eq!(
        (err.id.as_str(), err.span.line, err.message.as_str()),
        ("tsx-option", 5, "`when` is written twice")
    );
    let task = "  const a = state(true);\n  const t = task(after(10, go), { when: a, every: 3 });\n  function go() {}";
    let err = front_end(&app(task, OK_VIEW)).expect_err("an unknown task option");
    assert_eq!(
        (err.id.as_str(), err.message.as_str()),
        ("tsx-option", "a task takes `when`, `key`, not `every`")
    );
    let task = "  const a = state(true);\n  const t = task(after(10, go), { key: a, key: a });\n  function go() {}";
    assert_eq!(
        front_end(&app(task, OK_VIEW)).expect_err("a repeated task option").id,
        "tsx-option"
    );
    let mutation = "  const m = mutation<Item>({ then: go, then: go });\n  function go() {}";
    assert_eq!(
        front_end(&app(mutation, OK_VIEW)).expect_err("a repeated mutation option").id,
        "tsx-option"
    );
    let known = "  const a = state(true);\n  const notes = resource<Item[]>(load(), { when: a });\n  const t = task(after(10, go), { when: a, key: a });\n  function go() {}";
    assert!(front_end(&app(known, OK_VIEW)).is_ok());
}

/// Only a called `useX` is a hook: a record's field read, or a name that
/// starts with `use` in lower case, is a value.
#[test]
fn only_a_called_use_name_is_a_hook() {
    let record = "  const user = state({ name: \"a\", price: 1 } as Item);\n  const title = user.name;\n  const used = 1;\n  const user2 = useful(1);\n  function go() {}";
    let err = front_end(&app(record, OK_VIEW)).err();
    assert_eq!(err, None, "a field read is refused");
    let hook = "  const title = useTitle();\n  function go() {}";
    let err = front_end(&app(hook, OK_VIEW)).expect_err("a hook");
    assert_eq!((err.id.as_str(), err.span.line), ("tsx-hook", 4));
}

fn diagnostic(id: &str, message: &str) -> CompileError {
    CompileError {
        pass: "types",
        id: id.into(),
        message: message.into(),
        span: Default::default(),
        file: None,
        related: Box::new([]),
    }
}

/// Translation replaces whole words only and keeps an author's names as
/// written: exact texts, from the compiler where it says them.
#[test]
fn translation_keeps_authored_names_and_words() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "a library call",
            "  const n = state(0);\n  const s = formatNumber(\"x\");\n  function go() {\n    n = 1;\n  }",
            "`formatNumber` takes 2 to 3 argument(s), given 1; expected `formatNumber(number, \"compact\" | \"decimal\" | \"currency\" | \"percent\", \"USD\" | \"EUR\" | … | 0..=100?)`",
        ),
        (
            "a state named like a word holding `action`",
            "  const fraction = state(0);\n  function go() {\n    fraction = \"half\";\n  }",
            "`fraction` is `number`, cannot assign `string`",
        ),
        (
            "a union matched without an arm",
            "  const load = state(Load.Idle);\n  const d = match(load, { Idle: () => \"i\" });\n  function go() {\n    load = Load.Idle;\n  }",
            "`match` on `Load` is missing variant(s): `Ready`",
        ),
        (
            "a union arm that binds too few",
            "  const load = state(Load.Idle);\n  const d = match(load, { Idle: () => \"i\", Ready: () => \"r\" });\n  function go() {\n    load = Load.Idle;\n  }",
            "variant `Load.Ready` carries 1 payload value(s), but this arm binds 0",
        ),
        (
            "a field of a union",
            "  const load = state(Load.Idle);\n  const n = load.count;\n  function go() {\n    load = Load.Idle;\n  }",
            "`Load` has no fields: `count` is not in the trial surface: write `x.length`, of text or of a list",
        ),
    ];
    for (what, body, want) in cases {
        let text = format!(
            "type Load = {{ kind: \"Idle\" }} | {{ kind: \"Ready\"; count: number }};\n\n{}",
            app(body, OK_VIEW)
        );
        let errors = compile_tsx(&text).expect_err(what);
        assert_eq!(errors[0].message, *want, "{what}");
        assert_eq!(leaks(&errors[0].message), None, "{what}");
    }
    // A state named `action` is the author's name, kept as written, though
    // Contract has a keyword of that spelling; Contract's code beside it,
    // `action save`, still reads in the trial surface's words.
    let named =
        app("  const action = state(0);\n  function go() {\n    action = \"half\";\n  }", OK_VIEW);
    let errors = compile_tsx(&named).expect_err("a state named `action`");
    assert_eq!(errors[0].message, "`action` is `number`, cannot assign `string`");
    let out = translate(&diagnostic("type-x", "`action` names no `action save`"), &["action"]);
    assert_eq!(out.message, "`action` names no `function save`");
    // A local named `action`, reassigned: the suggested fix binds the
    // author's name, translating only the declaration's keyword.
    let local = app("  function go() {\n    const action = 1;\n    action = 2;\n  }", OK_VIEW);
    let errors = compile_tsx(&local).expect_err("a reassigned local named `action`");
    assert_eq!(errors[0].id, "type-let-reassign");
    let message = &errors[0].message;
    assert!(message.contains("`const action = cond ? this : that`"), "{message}");
    assert_eq!(message, "`action` is the `const` on line 5, and a local is never reassigned: choose its value where it is bound, `const action = cond ? this : that`; or give the new value its own `const`, or make `action` a `state`");
    let words: &[(&str, &str)] = &[
        (
            "`fraction`, `subtraction` and `transaction` are numbers",
            "`fraction`, `subtraction` and `transaction` are numbers",
        ),
        ("a transaction of fractions in an action", "a transaction of fractions in a handler"),
        (
            "`action save` runs; `saveAction` is unknown",
            "`function save` runs; `saveAction` is unknown",
        ),
        ("`action` names no handler", "handler names no handler"),
        ("a shape's actions", "a type's handlers"),
        ("`bool` or `boolean`", "`boolean` or `boolean`"),
    ];
    for (from, to) in words {
        let out = translate(&diagnostic("type-x", from), &[]).message;
        assert_eq!(out, *to, "{from}");
        assert_eq!(leaks(&out), None, "{from}");
    }
}

/// The leak check finds each Contract-only spelling the translation is to
/// remove, and no English word that merely holds one.
#[test]
fn the_leak_check_names_each_contract_spelling() {
    let found: &[(&str, &str)] = &[
        ("write `case Ready(n) => n`", "case [A-Z]"),
        ("write `state count = 0`", "state "),
        ("write `task tick when on`", "task "),
        ("write `press=save`", "an unbraced handler"),
        ("write `hidden=open`", "an unbraced handler"),
        ("`__v2` is not shown", "__v"),
        ("an action", "action"),
        ("a shape", "shape"),
    ];
    for (message, word) in found {
        assert_eq!(leaks(message), Some(*word), "{message}");
    }
    for clean in [
        "`fraction` and a transaction",
        "the state before the handler",
        "`onPress={save}` and `a === b`",
        "`const count = state(0)`",
        "a shapely `reshaped` value",
    ] {
        assert_eq!(leaks(clean), None, "{clean}");
    }
}
