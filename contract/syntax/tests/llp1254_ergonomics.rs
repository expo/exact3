//! LLP 1254.000 tests:
//! - D1: Indented `if` / `elif` / `else` expressions in `fn` bodies (with `let` bindings,
//!       exhaustive `else:` enforcement, and semantic AST parity with nested ternaries).
//! - D2: Lexer-level trailing binary-operator line continuations (inside `fn`, `derive`,
//!       and `if`/`elif` block headers, while excluding `:`, `?`, `<`, `>`, `%`).

use contract_syntax::fmt::semantic_eq;
use contract_syntax::parse_source_partial_raw;

#[test]
fn fn_if_elif_else_desugars_identically_to_nested_ternary() {
    let if_src = r####"
fn classify(s: string) -> string:
  let trimmed = s.trim()
  if trimmed == "":
    "empty"
  elif trimmed.startsWith("### "):
    let body = trimmed.slice(4)
    `h3:${body}`
  elif trimmed.startsWith("## "):
    "h2"
  else:
    trimmed

component App:
  view:
    text classify("hi")
"####;

    let _a = parse_source_partial_raw(if_src, 0).expect("indented if/elif/else in fn must parse");

    let simple_if = r#"
fn grade(n: number) -> string:
  if n >= 90:
    "A"
  elif n >= 80:
    "B"
  else:
    "C"

component App:
  view:
    text grade(95)
"#;
    let simple_ternary = r#"
fn grade(n: number) -> string = n >= 90 ? "A" : n >= 80 ? "B" : "C"

component App:
  view:
    text grade(95)
"#;
    let ast_if = parse_source_partial_raw(simple_if, 0).unwrap();
    let ast_ternary = parse_source_partial_raw(simple_ternary, 0).unwrap();
    assert!(
        semantic_eq(ast_if, ast_ternary),
        "fn if/elif/else must desugar identically to nested Expr::Ternary"
    );
}

#[test]
fn fn_if_without_else_is_refused() {
    let src = r#"
fn bad(n: number) -> string:
  if n > 0:
    "pos"

component App:
  view:
    text bad(1)
"#;
    let partial = parse_source_partial_raw(src, 0)
        .expect_err("if expression in fn without else: must be refused");
    assert!(
        partial.errors.iter().any(|e| e.message.contains("else")),
        "expected error mentioning else, got: {:?}",
        partial.errors
    );
}

#[test]
fn trailing_binary_operator_continuation_works_in_fn_derive_and_block_headers() {
    let multiline = r#"
fn matches(a: bool, b: bool, c: bool) -> bool:
  a ||
    b ||
    c

component App:
  state x = 1
  state y = 2
  derive total =
    x +
    y
  view:
    if x == 1 ||
      y == 2:
      text `${total}`
    elif x == 3 &&
      y == 4:
      text "other"
    else:
      text "none"
"#;

    let singleline = r#"
fn matches(a: bool, b: bool, c: bool) -> bool:
  a || b || c

component App:
  state x = 1
  state y = 2
  derive total = x + y
  view:
    if x == 1 || y == 2:
      text `${total}`
    elif x == 3 && y == 4:
      text "other"
    else:
      text "none"
"#;

    // `derive total =\n  x +\n  y` is not a trailing binary op on `=`; test trailing binary op
    // on the RHS itself (`derive total = x +\n  y`).
    let multiline_rhs = multiline.replace(
        "derive total =\n    x +\n    y",
        "derive total = x +\n    y",
    );

    let ast_multi = parse_source_partial_raw(&multiline_rhs, 0)
        .expect("trailing binary-operator continuations must parse");
    let ast_single = parse_source_partial_raw(singleline, 0).unwrap();
    assert!(
        semantic_eq(ast_multi, ast_single),
        "multiline trailing-operator expressions must parse identically to single-line"
    );
}

#[test]
fn non_continuation_trailing_punctuation_does_not_swallow_block_headers() {
    // Trailing `:` MUST NOT trigger continuation (otherwise `if cond:\n  body` would break).
    let src = r#"
component App:
  state ok = true
  view:
    if ok:
      text "yes"
    else:
      text "no"
"#;
    assert!(
        parse_source_partial_raw(src, 0).is_ok(),
        "block header ending in `:` must keep its Indent/Dedent structure"
    );

    // Trailing `?` is excluded from CONTINUATION_OPERATORS, so a dangling `?` at EOL fails.
    let dangling_q = r#"
fn f(ok: bool) -> string:
  ok ?
    "a" : "b"

component App:
  view:
    text f(true)
"#;
    assert!(
        parse_source_partial_raw(dangling_q, 0).is_err(),
        "trailing `?` must not silently trigger line continuation"
    );
}
