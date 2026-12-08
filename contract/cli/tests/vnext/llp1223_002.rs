//! W1 verification and seeded refusal tests for `LLP 1223.002`:
//! - D1: Canonical `core-eval` + `exact-stdlib` `assert ===` parity (`0 B` shipped).
//! - D3: IEEE-754/NaN-sound interval & `SeqFact` refinements + transitive untrusted-ingress refusal.
//! - D4: Sealed lowering (`lower_with_collection_port` hole gate), single 89-event `HANDLERS` table,
//!   and complete `app ... uses [...]` capability closure.

use std::path::Path;

/// `1223.002/canonical-core-eval-asserts` (D1):
/// IEEE-754 division/NaN, ECMA-262 UTF-16 `.length`/`.slice`, `js_round`, `trim` BOM,
/// `parseNumber` strictness, explicit `NaN === NaN` diagnostic note, seeded mismatch, and `0 B` shipped.
#[test]
fn llp1223_canonical_core_eval_asserts() {
    let base = r#"
component App {
  view {
    text("ok")
  }
}
"#;
    let with_asserts = r#"
assert (1 / 0) > 1000000
assert (1 / 0) === (2 / 0)
assert (-1 / 0) < 0
assert (0 / 0) != (0 / 0)
assert "😀".length === 2
assert "😀a".slice(2, 3) === "a"
assert round(-0.5) === 0
assert "\uFEFFx".trim() === "x"
assert parseNumber("Infinity") === none
assert parseNumber("1e-400") === none
assert parseNumber("\u00A042") === some(42)

component App {
  view {
    text("ok")
  }
}
"#;
    let plan_base = contract::compile(base).unwrap_or_else(|e| panic!("base failed: {e}"));
    let plan_asserts =
        contract::compile(with_asserts).unwrap_or_else(|e| panic!("with_asserts failed: {e}"));
    assert_eq!(
        plan_base.encode(),
        plan_asserts.encode(),
        "compile-time `assert` blocks must emit 0 bytes into the shipped Plan"
    );

    // Seeded IEEE-754 NaN === NaN must FAIL with explicit NaN diagnostic note.
    let nan_eq = r#"
assert (0 / 0) === (0 / 0)
component App { view { text("x") } }
"#;
    let err = contract::compile(nan_eq).expect_err("NaN === NaN must fail under IEEE-754");
    assert_eq!(err.id, "assert-failed", "{err}");
    assert!(
        err.message.contains("NaN"),
        "expected explicit IEEE-754 NaN note in message, got: {}",
        err.message
    );

    // Seeded mismatch fails with `assert-failed`.
    let mismatch = r#"
assert 2 + 2 === 5
component App { view { text("x") } }
"#;
    let err = contract::compile(mismatch).expect_err("2 + 2 === 5 must fail");
    assert_eq!(err.id, "assert-failed", "{err}");
    assert!(
        err.message.contains("expected `5`, got `4`"),
        "unexpected mismatch message: {}",
        err.message
    );
}

/// `1223.002/sound-interval-refinements` (D3):
/// Computed expression refutation, unguarded unproved refusal, `max(0, min(100, x))` finite vs NaN,
/// NaN-safe `else` dual narrowing, `SeqFact` on both `string` and `T[]`, `fn`/`action` refinement
/// sites + `fmt` round-trip, base-type refusal, and transitive untrusted-ingress refusal.
#[test]
fn llp1223_sound_interval_refinements() {
    // 1. Valid comprehensive program proving finite clamp, `max(x, -x)`, finite `else` dual-narrow,
    // `!isEmpty` on both `string` and `string[]`, `fn` param/return, and `action` param.
    let valid = r#"
shape Profile {
  name: string where !isEmpty
  tags: string[] where !isEmpty
  pct: number where 0..100
  offset: number where -10..0
}

fn clampPct(x: number): number where 0..100 {
  max(0, min(100, x))
}

fn keepPct(p: number where 0..100): number where 0..100 {
  p
}

component App {
  state raw: number = 42
  state signed: number where -10..10 = -3
  state title: string = "hi"
  state items: string[] = ["a"]
  state pct: number where 0..100 = 10

  action setPct(v: number where 0..100) {
    pct = v
  }

  action applyRaw {
    let clamped = clampPct(raw)
    setPct(clamped)
    if signed >= 0 {
      pct = keepPct(signed)
    } else {
      let p = Profile(name="ok", tags=["t"], pct=max(signed, -signed), offset=signed)
      pct = p.pct
    }
    if !title.isEmpty() && !items.isEmpty() {
      let p2 = Profile(name=title.toUpperCase(), tags=items.map(x => x), pct=clampPct(raw), offset=0)
      pct = p2.pct
    }
  }

  view {
    column {
      Meter(score=clampPct(raw))
      button("go", press=applyRaw)
    }
  }
}

component Meter(score: number where 0..100 = 50) {
  view {
    text(`${score}`)
  }
}
"#;
    contract::compile(valid).unwrap_or_else(|e| panic!("valid refinements failed: {e}"));

    // Verify CST formatter round-trips `where -10..10` and `where !isEmpty` on fn/action/shape/prop/state.
    let formatted = contract_syntax::fmt::format(valid).expect("format valid refinements");
    contract::compile(&formatted)
        .unwrap_or_else(|e| panic!("formatted refinements failed to compile: {e}\n{formatted}"));
    assert!(
        formatted.contains("where -10..10"),
        "negative range bound formatting broke:\n{formatted}"
    );

    // 2. Computed expression `100 + 100` refuted (`type-refinement-violated`).
    let computed_violation = r#"
shape User { age: number where 0..150 }
component App {
  state u = User(age=100 + 100)
  view { text(`${u.age}`) }
}
"#;
    let err = contract::compile(computed_violation).expect_err("100 + 100 must violate 0..150");
    assert_eq!(err.id, "type-refinement-violated", "{err}");

    // 3. Unguarded variable refused (`type-refinement-unproved`).
    let unguarded = r#"
shape User { age: number where 0..150 }
component App {
  state x: number = 50
  derive u = User(age=x)
  view { text(`${u.age}`) }
}
"#;
    let err = contract::compile(unguarded).expect_err("unguarded variable must be unproved");
    assert_eq!(err.id, "type-refinement-unproved", "{err}");

    // 4. `max(0, min(100, a / b))` REFUSED because `a / b` may be NaN (`0 / 0`) and JS `max`/`min` propagate NaN!
    let nan_clamp = r#"
shape Meter { pct: number where 0..100 }
component App {
  state a: number = 10
  state b: number = 0
  derive m = Meter(pct=max(0, min(100, a / b)))
  view { text(`${m.pct}`) }
}
"#;
    let err = contract::compile(nan_clamp).expect_err(
        "clamping potentially-NaN `a / b` must be refused (`type-refinement-unproved`)",
    );
    assert_eq!(err.id, "type-refinement-unproved", "{err}");

    // 5. `else` dual-narrowing safe under NaN: `let q = a / b; if q >= 0 { ... } else { /* q may still be NaN! */ }`.
    let nan_else = r#"
shape Neg { v: number where -100..0 }
component App {
  state a: number = 0
  state b: number = 0
  state out: number = 0
  action check {
    let q = a / b
    if q >= 0 {
      out = 0
    } else {
      let n = Neg(v=q)
      out = n.v
    }
  }
  view { button("go", press=check) }
}
"#;
    let err = contract::compile(nan_else)
        .expect_err("dual-narrowing potentially-NaN variable in else branch must be refused");
    assert_eq!(err.id, "type-refinement-unproved", "{err}");

    // 6. `trim(s)` / `filter(xs, ...)` soundly widen to Unknown and are refused for `!isEmpty`.
    let widened_trim = r#"
shape Tag { text: string where !isEmpty }
component App {
  state s: string where !isEmpty = "  a  "
  derive t = Tag(text=s.trim())
  view { text(t.text) }
}
"#;
    let err = contract::compile(widened_trim).expect_err("trim(s) must widen to Unknown");
    assert_eq!(err.id, "type-refinement-unproved", "{err}");

    // 7. `fn` parameter and `action` parameter refinements enforced at call sites.
    let bad_fn_arg = r#"
fn pct(x: number where 0..100): number { x }
component App {
  derive p = pct(150)
  view { text(`${p}`) }
}
"#;
    let err = contract::compile(bad_fn_arg).expect_err("fn param refinement must reject 150");
    assert_eq!(err.id, "type-refinement-violated", "{err}");

    let bad_action_arg = r#"
component App {
  state s: number = 0
  action setScore(v: number where 0..100) { s = v }
  view { button("bad", press=setScore(200)) }
}
"#;
    let err =
        contract::compile(bad_action_arg).expect_err("action param refinement must reject 200");
    assert_eq!(err.id, "type-refinement-violated", "{err}");

    // 8. Mismatched base type `bool where 0..10` refused (`type-refinement-type`).
    let bad_base_ty = r#"
shape Bad { flag: bool where 0..10 }
component App { view { text("x") } }
"#;
    let err = contract::compile(bad_base_ty).expect_err("bool where 0..10 must fail");
    assert_eq!(err.id, "type-refinement-type", "{err}");

    // 9. Transitively nested refined JSON `source` shape refused (`type-refinement-untrusted-ingress`).
    let untrusted_nested = r#"
shape Inner { age: number where 0..150 }
shape Outer { items: Inner[] }
source load() -> Outer {
  url "https://api.example/items"
}
component App {
  resource data = load()
  view { text("ok") }
}
"#;
    let err = contract::compile(untrusted_nested)
        .expect_err("transitively refined shape in source must fail");
    assert_eq!(err.id, "type-refinement-untrusted-ingress", "{err}");

    // 10. Pattern / callback binder shadowing in `Node::MatchArms`, `Expr::EnumMatch`, and
    //     `Expr::Arrow` must NEVER leak an outer refined `VarFact` of the same name.
    let shadow_enum_match = r#"
enum Boxed {
  Num(v: number)
  Empty
}
shape Small { n: number where 0..10 }
fn take(b: Boxed): Small {
  let x = 5
  match b {
    case Num(x) => Small(n=x)
    case Empty => Small(n=x)
  }
}
component App {
  derive s = take(Boxed.Num(999))
  view { text(`${s.n}`) }
}
"#;
    let err = contract::compile(shadow_enum_match)
        .expect_err("Expr::EnumMatch binder must shadow outer refined `x`");
    assert_eq!(err.id, "type-refinement-unproved", "{err}");

    let shadow_node_match = r#"
enum Boxed {
  Num(v: number)
  Empty
}
component Child(n: number where 0..10) {
  view { text(`${n}`) }
}
component App {
  state x: number where 0..10 = 5
  derive b = Boxed.Num(999)
  view {
    column {
      match b {
        case Num(x) { Child(n=x) }
        case Empty { Child(n=x) }
      }
    }
  }
}
"#;
    let err = contract::compile(shadow_node_match)
        .expect_err("Node::MatchArms binder must shadow outer refined `x`");
    assert_eq!(err.id, "type-refinement-unproved", "{err}");

    let shadow_arrow = r#"
shape Small { n: number where 0..10 }
component App {
  state x: number where 0..10 = 5
  derive xs = [100, 200].map(x => Small(n=x))
  view { text(`${xs.length}`) }
}
"#;
    let err = contract::compile(shadow_arrow)
        .expect_err("Expr::Arrow param must shadow outer refined `x`");
    assert_eq!(err.id, "type-refinement-unproved", "{err}");

    // 11. Erased `Action.requires` must NOT satisfy a refined state assignment without a
    //     call-site-checked `where` parameter or runtime `if` guard.
    let erased_requires_unsound = r#"
component App {
  state x: number where 0..10 = 5
  action bad(n: number) {
    requires n >= 0 && n <= 10
    x = n
  }
  view { button("bad", press=bad(999)) }
}
"#;
    let err = contract::compile(erased_requires_unsound)
        .expect_err("erased Action.requires must not bypass refined state checks");
    assert_eq!(err.id, "type-refinement-unproved", "{err}");

    // 12. Reverse-declared 4-deep `fn` and `derive` chain converges via topological fixed-point.
    let deep_chain = r#"
fn f4(): number where 0..10 { f3() + 1 }
fn f3(): number { f2() + 1 }
fn f2(): number { f1() + 1 }
fn f1(): number { 2 }
component App {
  derive d4 = d3 + 1
  derive d3 = d2 + 1
  derive d2 = d1 + 1
  derive d1 = 1
  state target: number where 0..10 = 0
  action set { target = d4 }
  view { button(`${f4()} ${target}`, press=set) }
}
"#;
    contract::compile(deep_chain)
        .unwrap_or_else(|e| panic!("4-deep reverse fn/derive chain must converge: {e}"));

    // 13. Flow-sensitive invalidation: reassigning a narrowed state (directly, conditionally in
    //     `if`, or via a helper action call) must invalidate stale branch-narrowed facts.
    let stale_after_assign = r#"
component App {
  state x: number = 0
  state big: number = 999
  state bounded: number where 0..10 = 0
  action bad {
    if x >= 0 && x <= 10 {
      x = big
      bounded = x
    }
  }
  view { button(`${bounded}`, press=bad) }
}
"#;
    let err = contract::compile(stale_after_assign)
        .expect_err("reassignment inside guarded branch must invalidate narrowed state fact");
    assert_eq!(err.id, "type-refinement-unproved", "{err}");

    let stale_after_if_join = r#"
component App {
  state x: number = 0
  state flag: bool = true
  state big: number = 999
  state bounded: number where 0..10 = 0
  action bad {
    if x >= 0 && x <= 10 {
      if flag {
        x = big
      }
      bounded = x
    }
  }
  view { button(`${bounded}`, press=bad) }
}
"#;
    let err = contract::compile(stale_after_if_join)
        .expect_err("post-if join must widen state mutated in one branch");
    assert_eq!(err.id, "type-refinement-unproved", "{err}");

    let stale_after_call = r#"
component App {
  state x: number = 0
  state big: number = 999
  state bounded: number where 0..10 = 0
  action widen { x = big }
  action bad {
    if x >= 0 && x <= 10 {
      widen()
      bounded = x
    }
  }
  view { button(`${bounded}`, press=bad) }
}
"#;
    let err = contract::compile(stale_after_call)
        .expect_err("helper action call must invalidate branch-narrowed state facts");
    assert_eq!(err.id, "type-refinement-unproved", "{err}");
}

/// `1223.002/sealed-enforcement-seams` (D4):
/// `lower_with_collection_port` blocks `?` holes, `"submit"` arity is `0`, `"scroll"` arity is `2`,
/// `Bare`/dynamic/relative URLs and `AppCapability::Named` (with UI-local command exemption & unknown
/// cap refusal) are enforced, non-root `app` header is rejected, and `apps/hello == 442 B`.
#[test]
fn llp1223_sealed_enforcement_seams() {
    // 1. Typed hole `?` rejected on `contract_lower::lower_with_collection_port`.
    let hole_src = r#"
component App {
  state x: number = ?
  view { text(`${x}`) }
}
"#;
    let parsed = contract_syntax::parse(hole_src).expect("parse hole");
    let checked = contract_types::check(&parsed, contract_lower::tags::style);
    // Note: checking reports `type-hole`; we verify `lower_with_collection_port` itself
    // refuses a parsed+checked file containing holes even if called directly.
    assert!(
        checked.is_err(),
        "type checker should emit type-hole diagnostic"
    );
    // Build a syntactically-hole-bearing Checked to exercise `lower_with_collection_port` directly.
    let mut clean_file = contract_syntax::parse("component App { view { text(\"hi\") } }").unwrap();
    let base_checked =
        contract_types::check(&clean_file, contract_lower::tags::style).expect("clean check");
    let analysis = contract_analyze::check_all(&base_checked).expect("clean analysis");
    let types = base_checked.types;
    let expanded = base_checked.expanded;
    clean_file
        .names
        .vnext_mut()
        .holes
        .push(contract_syntax::Span::point(1, 1));
    let direct_checked = contract_types::Checked {
        file: &clean_file,
        types,
        expanded,
    };
    let lower_errs = contract_lower::lower_with_collection_port(&direct_checked, &analysis, None)
        .expect_err("lower_with_collection_port must reject typed holes");
    assert_eq!(lower_errs[0].id, "lower-typed-hole", "{lower_errs:?}");

    // 2. Single 89-event `HANDLERS` table: `"submit"` payload arity is `0` (NOT 1!), `"scroll"` is `2`.
    assert_eq!(contract_types::handler_arity("submit", 0), Some(0..=0));
    assert_eq!(contract_types::handler_arity("scroll", 0), Some(2..=3));
    assert!(contract_types::handler_accepts("submit", 0, &[]));
    assert!(!contract_types::handler_accepts(
        "submit",
        0,
        &[contract_types::Ty::String]
    ));
    assert!(contract_types::handler_accepts(
        "scroll",
        0,
        &[contract_types::Ty::Number, contract_types::Ty::Number]
    ));
    assert!(!contract_types::handler_accepts(
        "scroll",
        0,
        &[contract_types::Ty::Number]
    ));

    let bad_submit = r#"
component App {
  state s: string = ""
  action save(v: string) { s = v }
  view {
    input(value=s, aria-label="Name", submit=save)
  }
}
"#;
    let err = contract::compile(bad_submit).expect_err("submit with 1-arg action must be refused");
    assert!(
        err.id == "analyze-handler-arity" || err.id == "type-action-arity",
        "unexpected submit arity error: {err}"
    );

    let good_submit = r#"
component App {
  state n: number = 0
  action save { n = n + 1 }
  view {
    input(value="", aria-label="Name", submit=save)
  }
}
"#;
    contract::compile(good_submit).unwrap_or_else(|e| panic!("0-arg submit must compile: {e}"));

    // 3. `Bare` URL, undeclared origin, normalized `:443` match, dynamic-host URL, and relative URL.
    let bare_url_undeclared = r#"
app App uses [http("https://allowed.example")]

shape Item { id: string }
source load() -> Item {
  url endpoint
}
component App {
  resource items = load()
  view { text("ok") }
}
"#;
    let err =
        contract::compile(bare_url_undeclared).expect_err("undeclared Bare URL must be refused");
    assert_eq!(err.id, "analyze-undeclared-capability", "{err}");

    let normalized_port_ok = r#"
app App uses [http("https://allowed.example")]

shape Item { id: string }
source load() -> Item {
  url "HTTPS://ALLOWED.EXAMPLE:443/items"
}
component App {
  resource items = load()
  view { text("ok") }
}
"#;
    contract::compile(normalized_port_ok)
        .unwrap_or_else(|e| panic!("normalized :443 HTTPS origin must be admitted: {e}"));

    let dynamic_host = r#"
app App uses [http("https://allowed.example")]

shape Item { id: string }
source load(host: string) -> Item {
  url "https://{host}/items"
}
component App {
  resource items = load("allowed.example")
  view { text("ok") }
}
"#;
    let err = contract::compile(dynamic_host).expect_err("dynamic host URL must be refused");
    assert_eq!(err.id, "analyze-undeclared-capability", "{err}");

    let relative_url = r#"
app App uses [http("https://allowed.example")]

shape Item { id: string }
source load() -> Item {
  url "/items"
}
component App {
  resource items = load()
  view { text("ok") }
}
"#;
    let err = contract::compile(relative_url).expect_err("relative URL must be refused");
    assert_eq!(err.id, "analyze-undeclared-capability", "{err}");

    // 4. `AppCapability::Named`: capability-bearing command requires grant, unknown cap rejected,
    // UI-local commands (`showModal`, `focus`) exempted.
    let missing_clipboard = r#"
app App uses []
component App {
  action copy { copyText("hi") }
  view { button("Copy", press=copy) }
}
"#;
    let err =
        contract::compile(missing_clipboard).expect_err("copyText without clipboard must fail");
    assert_eq!(err.id, "analyze-undeclared-capability", "{err}");

    let granted_clipboard_and_ui_local = r#"
app App uses [clipboard]
component App {
  action act {
    copyText("hi")
    showModal("dlg")
    focus("inp")
  }
  view {
    column {
      input(value="", id="inp", aria-label="Field")
      dialog(id="dlg") { text("hi") }
      button("Go", press=act)
    }
  }
}
"#;
    contract::compile(granted_clipboard_and_ui_local)
        .unwrap_or_else(|e| panic!("granted clipboard + UI-local commands must compile: {e}"));

    let unknown_cap = r#"
app App uses [telepathy]
component App {
  view { text("hi") }
}
"#;
    let err = contract::compile(unknown_cap).expect_err("unknown capability name must be refused");
    assert_eq!(err.id, "analyze-unknown-capability", "{err}");

    let missing_midi = r#"
app App uses []
component App {
  action ask { requestMIDIAccess() }
  view { button("MIDI", press=ask) }
}
"#;
    let err =
        contract::compile(missing_midi).expect_err("requestMIDIAccess without midi must fail");
    assert_eq!(err.id, "analyze-undeclared-capability", "{err}");

    let granted_midi = r#"
app App uses [midi]
component App {
  action ask { requestMIDIAccess() }
  view { button("MIDI", press=ask) }
}
"#;
    contract::compile(granted_midi)
        .unwrap_or_else(|e| panic!("granted midi command must compile: {e}"));

    // 5. Non-root imported file declaring `app Child uses []` rejected with `analyze-app-not-root`.
    let dir =
        std::env::temp_dir().join(format!("exact_llp1223_app_not_root_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("child.contract"),
        "app Child uses []\ncomponent Child { view { text(\"c\") } }\n",
    )
    .unwrap();
    let app_path = dir.join("app.contract");
    std::fs::write(
        &app_path,
        "use Child from \"./child.contract\"\ncomponent App { view { Child() } }\n",
    )
    .unwrap();
    let multi_err = contract::compile_path(&app_path)
        .expect_err("imported file declaring `app` header must fail");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(multi_err.id, "analyze-app-not-root", "{multi_err}");

    // 6. `apps/hello` stays strictly at 228 B on Slate v1 Format 7 (`P9`, `LLP 1229.004` S3a).
    let hello_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
    let hello_plan = contract::compile_path(&hello_path).expect("compile apps/hello");
    assert_eq!(
        hello_plan.encode().len(),
        228,
        "apps/hello must stay 228 B on Slate v1 Format 7"
    );
}

/// `1223.002/pure-component-state-asserts` (D2):
/// Passing pure state-transition scenario (record expr props + omitted `action(...)` prop +
/// derives recomputed across turns + `fmt` round-trip), `0 B` shipped delta, failing `expect`
/// reporting turn + action + slot diff, pre-step `Action.requires` refusal, and seeded impure
/// component / effectful action refusals.
#[test]
fn llp1223_pure_component_state_asserts() {
    let base = r#"
shape Item {
  name: string
  price: number
}

component App {
  state dummy: string = ""
  action onAdd(label: string) { dummy = label }
  view {
    ProductPicker(item=Item(name="Tea", price=12), step=2, onAdd=onAdd)
  }
}

component ProductPicker(item: Item, step: number = 1, onAdd: action(string)) {
  state count: number = 0
  state size: string = "M"
  derive total = count * item.price
  derive summary = `${item.name} (${size}) x${count}`

  action inc {
    requires count < 5
    count = count + step
  }

  action add(n: number) {
    count = count + n
  }

  action selectSize(next: string) {
    size = next
  }

  action notify {
    onAdd(summary)
  }

  view {
    column {
      text(summary)
      button("+", press=inc)
      button("add", press=notify)
    }
  }
}
"#;

    let with_scenarios = format!(
        r#"{base}
assert ProductPicker(item=Item(name="Tea", price=12), step=2) {{
  expect count === 0
  expect total === 0
  do inc
  expect count === 2
  expect total === 24
  do add(3)
  expect count === 5
  do selectSize("L")
  expect summary === "Tea (L) x5"
  expect total === 60
}}

assert ProductPicker(item=Item(name="Coffee", price=5))
  do inc
  expect count === 1
  expect total === 5
"#
    );

    let plan_base = contract::compile(base).unwrap_or_else(|e| panic!("base failed: {e}"));
    let plan_with = contract::compile(&with_scenarios)
        .unwrap_or_else(|e| panic!("scenario compile failed: {e}"));
    assert_eq!(
        plan_base.encode(),
        plan_with.encode(),
        "pure component state-transition `assert` scenarios must emit 0 bytes into the shipped Plan"
    );

    // CST formatter round-trips the scenario cleanly.
    let formatted = contract_syntax::fmt::format(&with_scenarios).expect("format scenario");
    contract::compile(&formatted)
        .unwrap_or_else(|e| panic!("formatted scenario failed: {e}\n{formatted}"));

    // Seeded failing `expect` reports turn, action name, slot diff, and expected vs got.
    let bad_expect = format!(
        r#"{base}
assert ProductPicker(item=Item(name="Tea", price=12), step=2) {{
  do inc
  expect count === 99
}}
"#
    );
    let err = contract::compile(&bad_expect).expect_err("wrong expect must fail");
    assert_eq!(err.id, "assert-state-failed", "{err}");
    assert!(
        err.message.contains("turn 1")
            && err.message.contains("do inc")
            && err.message.contains("count: 0 -> 2")
            && err.message.contains("expected `99`, got `2`"),
        "expected turn + action + slot diff in failure message, got: {}",
        err.message
    );

    // Seeded pre-step `Action.requires` refusal (`count < 5` fails on turn 4: 0 -> 2 -> 4 -> 6 -> fails!).
    let bad_requires = format!(
        r#"{base}
assert ProductPicker(item=Item(name="Tea", price=12), step=2) {{
  do inc
  do inc
  do inc
  do inc
}}
"#
    );
    let err = contract::compile(&bad_requires).expect_err("violated requires must fail");
    assert_eq!(err.id, "assert-state-failed", "{err}");
    assert!(
        err.message.contains("turn 4") && err.message.contains("requires"),
        "expected turn 4 requires failure, got: {}",
        err.message
    );

    // Seeded effectful action calling stubbed `action` prop refused (`assert-action-effectful`).
    let bad_stub_call = format!(
        r#"{base}
assert ProductPicker(item=Item(name="Tea", price=12)) {{
  do notify
}}
"#
    );
    let err =
        contract::compile(&bad_stub_call).expect_err("calling stubbed action prop must be refused");
    assert_eq!(err.id, "assert-action-effectful", "{err}");

    // Seeded effectful action calling host command (`copyText`) refused (`assert-action-effectful`).
    let bad_host_cmd = r#"
component App {
  action copy { copyText("hi") }
  view { button("Copy", press=copy) }
}
assert App() {
  do copy
}
"#;
    let err = contract::compile(bad_host_cmd).expect_err("host command action must be refused");
    assert_eq!(err.id, "assert-action-effectful", "{err}");

    // Seeded wall-clock `performanceNow()` inside pure component `assert` refused (`assert-action-effectful`).
    let bad_clock = r#"
component App {
  state t: number = 0
  action mark { t = performanceNow() }
  view { button(`${t}`, press=mark) }
}
assert App() {
  do mark
}
"#;
    let err = contract::compile(bad_clock).expect_err("performanceNow() action must be refused");
    assert_eq!(err.id, "assert-action-effectful", "{err}");

    // Seeded impure component (declaring `resource`) refused (`assert-component-impure`).
    let impure_comp = r#"
shape Note { id: string }
source load() -> Note { url "https://api.example/note" }
component App {
  resource note = load()
  view { text("hi") }
}
assert App() {
  expect true
}
"#;
    let err =
        contract::compile(impure_comp).expect_err("component declaring resource must be refused");
    assert_eq!(err.id, "assert-component-impure", "{err}");
}
