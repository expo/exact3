//! LLP 1249: Contract Slate postfix record updates (`base with { field: expr, ... }`).
//!
//! Covers:
//! - Bytecode shape (`1 BindLocal`, `1 Record`, `1 DropLocal` per update) and zero-overhead
//!   equivalence on chained updates, nested updates, member access, and `map` callbacks.
//! - `format_slate` idempotence on single-line and multi-line updates (including trailing
//!   commas and `/-` slashdash).
//! - Linear `O(N)` compile time on a 32-deep chained `r with { ... } with { ... }` update.
//! - Every W1 seeded refusal (`type-record-unknown-field`, `type-record-duplicate`,
//!   `type-argument`, `type-record-base`, `syntax-record-empty-update`,
//!   `syntax-record-field-colon`, `type-legacy-record-copy`, `syntax-expected-expression`
//!   for JSX `button press={add}`, cross-expansion span conflict `type-record-base`, and
//!   field refinement violation inside `rows.map(r => r with { qty: -1 })`).
//! - `apps/hello` Plan byte ratchet (`257 B`).

use contract_syntax::fmt_slate::format_slate;
use exact_plan::{Opcode, Plan};
use std::path::Path;
use std::time::Instant;

fn count_op(plan: &Plan, action: &str, op: Opcode) -> usize {
    let act = plan
        .actions
        .iter()
        .find(|a| plan.str(a.name) == action)
        .unwrap_or_else(|| panic!("missing action `{action}`"));
    let mut reader = exact_plan::bytes::Reader::new(plan.code(act.body));
    let mut count = 0usize;
    while !reader.is_empty() {
        let (code, _) = exact_core_eval::instruction(&mut reader).unwrap();
        if code == op {
            count += 1;
        }
    }
    count
}

#[test]
fn legacy_record_copy_fix_updates_the_selected_base() {
    let app = |expression: &str, display: &str| {
        format!(
            r#"type Entry = {{ label: string }}
component App:
  state on = true
  state first = Entry(label="first")
  state second = Entry(label="second")
  derive label = {expression}
  view:
    text {display}
"#
        )
    };
    for (legacy, canonical, display) in [
        (
            r#"Entry(on ? first : second, label="updated")"#,
            r#"(on ? first : second) with { label: "updated" }"#,
            "label.label",
        ),
        (
            r#"Entry(on ? first : second, label="updated").label"#,
            r#"((on ? first : second) with { label: "updated" }).label"#,
            "label",
        ),
        (
            "Entry(on ? first : second).label",
            "(on ? first : second).label",
            "label",
        ),
        (
            "Entry(// before base (,
    on ? first : second, // before field )
    label=\"updated\").label",
            r#"((on ? first : second) with { label: "updated" }).label"#,
            "label",
        ),
    ] {
        let mut source = app(legacy, display);
        let report = contract::check_path_source(Path::new("app.contract"), &source);
        let diagnostic = report
            .diagnostics
            .iter()
            .find(|d| d.error.id == "type-legacy-record-copy")
            .unwrap();
        let fix = diagnostic
            .fixes
            .first()
            .expect("a retired record copy has a repair");
        for edit in fix.files[0].replacements.iter().rev() {
            source.replace_range(edit.start..edit.end, &edit.text);
        }
        for comment in ["// before base (,", "// before field )"] {
            assert_eq!(source.contains(comment), legacy.contains(comment));
        }
        let repaired = contract::compile(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
        let expected = contract::compile(&app(canonical, display)).unwrap();
        assert_eq!(
            repaired.encode(),
            expected.encode(),
            "{legacy} repaired to {source}"
        );
    }
}

#[test]
fn a_record_copy_repair_requires_the_named_shape_and_valid_fields() {
    for (call, error) in [
        ("Entry(recipe)", "type-record-base"),
        (r#"Entry(recipe, label="changed")"#, "type-record-base"),
        (r#"Entry("soup")"#, "type-record-base"),
        ("Entry(entry, label=1)", "type-argument"),
        ("Entry(entry, missing=1)", "type-record-unknown-field"),
    ] {
        let source = format!(
            r#"type Entry = {{ label: string }}
type Recipe = {{ label: string }}
component App:
  state entry = Entry(label="dinner")
  state recipe = Recipe(label="soup")
  derive copied = {call}
  view:
    text "Diary"
"#
        );
        let report = contract::check_path_source(Path::new("app.contract"), &source);
        let diagnostic = report
            .diagnostics
            .iter()
            .find(|d| d.error.id == error)
            .unwrap_or_else(|| panic!("{call}: {:#?}", report.diagnostics));
        assert!(
            diagnostic.fixes.is_empty(),
            "{call}: {:?}",
            diagnostic.fixes
        );
    }
}

#[test]
fn postfix_record_update_emits_minimal_local_bind_and_works_in_chains_and_callbacks() {
    let src = r#"type Point = {
  x: number,
  y: number,
}

type Box = {
  label: string,
  size: Point,
}

component App:
  state b = Box(label="init", size=Point(x=2, y=3))
  state pts = [Point(x=1, y=2), Point(x=3, y=4)]
  derive moved = b with { label: "moved" } with { size: b.size with { y: b.size.y * 2 } }
  derive nextX = (b.size with { x: 9 }).x
  derive shifted = pts.map(p => p with { x: p.x + 1 })
  action bump:
    b = b with { label: "bumped" }
  action chain:
    b = b with { label: "a" } with { size: b.size with { x: 10 } }
  view:
    column:
      text `${moved.label}:${moved.size.y}:${nextX}:${shifted.length}` testId="out"
      button press=bump testId="bump":
        text "bump"
      button press=chain testId="chain":
        text "chain"
"#;
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    let decoded = Plan::decode(&plan.encode()).unwrap();

    // Single update: 1 BindLocal, 1 Record, 1 DropLocal.
    assert_eq!(count_op(&decoded, "bump", Opcode::BindLocal), 1);
    assert_eq!(count_op(&decoded, "bump", Opcode::Record), 1);
    assert_eq!(count_op(&decoded, "bump", Opcode::DropLocal), 1);

    // Three updates (two outer chained + one nested): 3 of each, zero redundant binds.
    assert_eq!(count_op(&decoded, "chain", Opcode::BindLocal), 3);
    assert_eq!(count_op(&decoded, "chain", Opcode::Record), 3);
    assert_eq!(count_op(&decoded, "chain", Opcode::DropLocal), 3);

    // Lean emission succeeds and resolves every `with { ... }` through `Shapes::record_updates`.
    let lean = contract::lean::lean(src, "RecordUpdateCheck")
        .unwrap_or_else(|e| panic!("lean emit failed: {e}"));
    assert!(lean.contains("(.record \"Box\" (.some"), "{lean}");
    assert!(lean.contains("(.record \"Point\" (.some"), "{lean}");
}

#[test]
fn format_slate_preserves_single_line_and_multiline_record_updates_idempotently() {
    let single = r#"type Point = {
  x: number,
  y: number,
}

component App:
  state p = Point(x=1, y=2)
  action move:
    p = p with { x: p.x + 1 }
  view:
    text `${p.x}`
"#;
    let once = format_slate(single).unwrap_or_else(|e| panic!("single format_slate failed: {e}"));
    assert!(
        once.contains("p = p with { x: p.x + 1 }"),
        "single-line `with {{ ... }}` was mangled:\n{once}"
    );
    assert_eq!(format_slate(&once).unwrap(), once);
    contract::compile(&once).unwrap_or_else(|e| panic!("formatted single failed to compile: {e}"));

    let multi = r#"type Point = {
  x: number,
  y: number,
}

component App:
  state p = Point(x=1, y=2)
  action move:
    p = p with {
      x: p.x + 1,
      /- y: 999,
      y: p.y + 2,
    }
  view:
    text `${p.x},${p.y}`
"#;
    let once_m = format_slate(multi).unwrap_or_else(|e| panic!("multi format_slate failed: {e}"));
    assert!(once_m.contains("p = p with {"), "{once_m}");
    assert_eq!(format_slate(&once_m).unwrap(), once_m);
    contract::compile(&once_m).unwrap_or_else(|e| panic!("formatted multi failed to compile: {e}"));
}

#[test]
fn chained_record_updates_compile_in_linear_time() {
    // 32-deep chained update: would blow up exponentially if inference or lowering re-walked `base`.
    let mut expr = String::from("p");
    for i in 0..32 {
        if i % 2 == 0 {
            expr.push_str(&format!(" with {{ x: {i} }}"));
        } else {
            expr.push_str(&format!(" with {{ y: {i} }}"));
        }
    }
    let src = format!(
        "type Point = {{\n  x: number,\n  y: number,\n}}\n\ncomponent App:\n  state p = Point(x=0, y=0)\n  derive end = {expr}\n  action apply:\n    p = {expr}\n  view:\n    text `${{end.x}},${{end.y}}`\n"
    );
    let started = Instant::now();
    let plan = contract::compile(&src).unwrap_or_else(|e| panic!("32-chain failed: {e}"));
    let elapsed = started.elapsed();
    assert!(
        elapsed.as_secs() < 5,
        "32-deep chained `with {{ ... }}` took too long ({elapsed:?}), suggesting non-linear work"
    );
    let decoded = Plan::decode(&plan.encode()).unwrap();
    assert_eq!(count_op(&decoded, "apply", Opcode::Record), 32);
    assert_eq!(count_op(&decoded, "apply", Opcode::BindLocal), 32);
    assert_eq!(count_op(&decoded, "apply", Opcode::DropLocal), 32);
}

#[test]
fn seeded_refusals_cover_every_invalid_record_update_and_legacy_form() {
    let base_header = "type F = {\n  a: string,\n  b: number,\n}\ncomponent App:\n  state f = F(a=\"hi\", b=1)\n  state s = \"text\"\n";

    let cases: &[(&str, &str, &str)] = &[
        (
            "unknown field",
            "  derive d = f with { nope: 1 }\n  view:\n    text d.a\n",
            "type-record-unknown-field",
        ),
        (
            "duplicate field",
            "  derive d = f with { a: \"x\", a: \"y\" }\n  view:\n    text d.a\n",
            "type-record-duplicate",
        ),
        (
            "wrong field type",
            "  derive d = f with { a: 42 }\n  view:\n    text d.a\n",
            "type-argument",
        ),
        (
            "non-record base",
            "  derive d = s with { a: \"x\" }\n  view:\n    text d.a\n",
            "type-record-base",
        ),
        (
            "empty update",
            "  derive d = f with {}\n  view:\n    text d.a\n",
            "syntax-record-empty-update",
        ),
        (
            "equals instead of colon",
            "  derive d = f with { a = \"x\" }\n  view:\n    text d.a\n",
            "syntax-record-field-colon",
        ),
        (
            "field punning refused",
            "  derive d = f with { a }\n  view:\n    text d.a\n",
            "syntax-record-field-colon",
        ),
        (
            "legacy Shape(base, field=...) retired",
            "  derive d = F(f, a=\"x\")\n  view:\n    text d.a\n",
            "type-legacy-record-copy",
        ),
        (
            "legacy zero-field Shape(base) retired",
            "  derive d = F(f)\n  view:\n    text d.a\n",
            "type-legacy-record-copy",
        ),
    ];

    for (label, tail, want_id) in cases {
        let src = format!("{base_header}{tail}");
        let err = contract::compile(&src)
            .unwrap_err_or_else(|_| panic!("{label}: expected refusal `{want_id}`, got Ok"));
        assert_eq!(err.id, *want_id, "{label}: {err}");
    }

    // Compiler-owned `Router` cannot be updated with `with { ... }`.
    let router_src = r#"routes nav:
  home "/"
component App:
  derive bad = nav with { tab: "home" }
  view:
    text "a"
"#;
    let err = contract::compile(router_src).unwrap_err();
    assert_eq!(err.id, "type-record-base", "router base: {err}");

    // JSX `button press={add}` mistake keeps its `syntax-expected-expression` JSX hint.
    let jsx_src = r#"component App:
  state n = 0
  action add:
    n = n + 1
  view:
    button press={add}:
      text "add"
"#;
    let err = contract::compile(jsx_src).unwrap_err();
    assert_eq!(err.id, "syntax-expected-expression", "jsx hint: {err}");
    assert!(
        err.message.contains("Contract has no `{…}`"),
        "expected JSX hint, got: {err}"
    );
}

#[test]
fn seeded_conflict_across_two_shapes_at_one_span_is_refused() {
    // Directly exercise the conflict-refusing span-to-shape table (`LLP 1249` D2.2):
    // if one authored `Span` ever resolves to two distinct shapes across expansions
    // or callers, `infer` refuses with `type-record-base` rather than silently overwriting.
    let src = r#"type A = {
  x: number,
}

type B = {
  x: number,
}

component App:
  state a = A(x=1)
  state b = B(x=2)
  view:
    text `${a.x},${b.x}`
"#;
    let file = contract_syntax::parse(src).unwrap();
    let shapes = contract_types::check_declarations(&file, None).unwrap();
    let span = contract_syntax::Span::at(10, 12, 28, 0);
    let expr = contract_syntax::Expr::RecordUpdate {
        base: Box::new(contract_syntax::Expr::Ident("item".into(), span)),
        fields: vec![contract_syntax::Expr::NamedArg(
            "x".into(),
            Box::new(contract_syntax::Expr::Number(2.0, span)),
            span,
        )],
        span,
    };
    let mut scope_a = contract_types::Scope::default();
    scope_a.push(vec![(
        "item".into(),
        contract_types::Ref::Local(0),
        contract_types::Ty::Record("A".into()),
    )]);
    assert_eq!(
        contract_types::infer(&expr, &scope_a, &shapes).unwrap(),
        contract_types::Ty::Record("A".into())
    );
    assert_eq!(shapes.record_update_shape(span).as_deref(), Some("A"));

    let mut scope_b = contract_types::Scope::default();
    scope_b.push(vec![(
        "item".into(),
        contract_types::Ref::Local(0),
        contract_types::Ty::Record("B".into()),
    )]);
    let err = contract_types::infer(&expr, &scope_b, &shapes).unwrap_err();
    assert_eq!(
        err.id, "type-record-base",
        "expected conflict refusal, got: {err}"
    );
    assert!(
        err.message
            .contains("updates `A` in one use and `B` in another"),
        "unexpected conflict message: {err}"
    );
    // Original recorded shape was not overwritten.
    assert_eq!(shapes.record_update_shape(span).as_deref(), Some("A"));
}

#[test]
fn seeded_field_refinement_is_enforced_inside_map_callback_record_update() {
    let bad = r#"type Row = {
  id: string,
  qty: number where 0..100,
}

component App:
  state rows = [Row(id="a", qty=1)]
  action breakQty:
    rows = rows.map(r => r with { qty: -1 })
  view:
    button press=breakQty:
      text `${rows.length}`
"#;
    let err = contract::compile(bad).unwrap_err();
    assert_eq!(
        err.id, "type-refinement-violated",
        "expected refinement refusal inside map callback, got: {err}"
    );

    let ok = r#"type Row = {
  id: string,
  qty: number where 0..100,
}

component App:
  state rows = [Row(id="a", qty=1)]
  action clampQty:
    rows = rows.map(r => r with { qty: 50 })
  view:
    button press=clampQty:
      text `${rows.length}`
"#;
    contract::compile(ok).unwrap_or_else(|e| panic!("valid refined update failed: {e}"));
}

#[test]
fn hello_plan_byte_ratchet_holds_at_257_bytes() {
    let hello = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
    let plan = contract::compile_path(&hello).unwrap();
    let bytes = plan.encode();
    assert_eq!(
        bytes.len(),
        257,
        "apps/hello.plan regressed from 257 B to {} B",
        bytes.len()
    );
}

trait ResultExt<T, E> {
    fn unwrap_err_or_else(self, f: impl FnOnce(T) -> E) -> E;
}

impl<T, E> ResultExt<T, E> for Result<T, E> {
    fn unwrap_err_or_else(self, f: impl FnOnce(T) -> E) -> E {
        match self {
            Ok(v) => f(v),
            Err(e) => e,
        }
    }
}
