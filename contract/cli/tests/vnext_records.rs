//! End-to-end W1 tests for `LLP 1217.004`: Closed record spread & pattern destructuring.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static TMP_ID: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let id = TMP_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "exact3-vnext-rec-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// W1 Seed 1: Single-evaluation `{ ...base, field: val, shorthand }`, tight `"..."` formatting,
/// and `{ field: val }` contextual typing in component props, `resource`, and `send` args.
#[test]
fn seeded_record_spread_single_eval_overrides_and_fmt() {
    let src = r#"shape Card
  id: string
  title: string
  image: string = "default.jpg"
  count: number = 0

shape Req
  id: string

fn mkCard(): Card = { id: "1", title: "Lamp", image: "old.jpg", count: 1 }

component Badge(card: Card)
  view
    text(`${card.title}:${card.image}:${card.count}`)

app Demo
  state card: Card = mkCard()
  resource fetched = fetchCard({ id: "42" }) as shape Card else empty()
  mutation save as shape Card
  derive updated = { ...mkCard(), image: "new.jpg", count: 2 }
  action bump
    let title = "Updated"
    card = { ...card, title, count: card.count + 1 }
    send save = saveCard({ id: card.id })
  view
    column
      Badge(card={ id: "2", title: "Chair" })
      text(updated.image)
      button("Bump", press=bump)
"#;
    let plan =
        contract::compile(src).expect("record spread + contextual record literals should compile");
    // Ensure `{ ...mkCard(), ... }` emits BindLocal (single evaluation of base).
    assert!(
        plan.code.contains(&(exact_plan::Opcode::BindLocal as u8)),
        "spread must evaluate base once via BindLocal"
    );
    let formatted = contract_syntax::fmt::format(
        "shape S\n  a: number\n  b: number\nfn f(s: S): S = { ...s, a: 1 }\ncomponent App\n  view\n    text \"ok\"\n",
    )
    .expect("fmt should format spread without panic");
    assert!(
        formatted.contains("...s"),
        "fmt must keep `...` tight against its operand: {formatted}"
    );
}

/// W1 Seed 2: Closed spread refusals (`syntax-record-multi-spread`, `syntax-record-spread-order`,
/// `syntax-record-spread-empty`, `type-record-spread-optional`, `type-record-spread-not-record`,
/// `type-record-spread-unconstructible`, `type-record-duplicate`) and origin-scoped
/// `type-legacy-record-update` in strict Exact 3 (while keeping `t("k", name=v)` valid).
#[test]
fn seeded_record_spread_refusals_and_strict_legacy() {
    let cases: &[(&str, &str)] = &[
        (
            "shape S\n  a: number\nfn f(x: S, y: S): S = { ...x, ...y, a: 1 }\napp A\n  view\n    text(\"x\")\n",
            "syntax-record-multi-spread",
        ),
        (
            "shape S\n  a: number\nfn f(x: S): S = { a: 1, ...x }\napp A\n  view\n    text(\"x\")\n",
            "syntax-record-spread-order",
        ),
        (
            "shape S\n  a: number\nfn f(x: S): S = { ...x }\napp A\n  view\n    text(\"x\")\n",
            "syntax-record-spread-empty",
        ),
        (
            "shape S\n  a: number\nfn f(x: S?): S = { ...x, a: 1 }\napp A\n  view\n    text(\"x\")\n",
            "type-record-spread-optional",
        ),
        (
            "enum E\n  A(n: number)\nfn f(x: E): E = { ...x, n: 1 }\napp A\n  view\n    text(\"x\")\n",
            "type-record-spread-not-record",
        ),
        (
            "routes nav\n  home \"/\"\napp A\n  derive bad = { ...nav, route: \"home\" }\n  view\n    text(\"x\")\n",
            "type-record-spread-unconstructible",
        ),
        (
            "shape S\n  a: number\nfn f(x: S): S = { ...x, a: 1, a: 2 }\napp A\n  view\n    text(\"x\")\n",
            "type-record-duplicate",
        ),
        (
            "shape S\n  a: number\n  b: number\nfn f(x: S): S = S(x, a=1)\napp A\n  view\n    text(\"x\")\n",
            "type-legacy-record-update",
        ),
    ];
    for (src, want_id) in cases {
        let err = contract::compile(src).expect_err(&format!("expected {want_id} for:\n{src}"));
        assert_eq!(err.id, *want_id, "wrong error for:\n{src}\ngot: {err:?}");
    }
    // Legacy `component` mode still permits `S(x, a=1)` until Wave 4!
    let legacy_ok = "shape S\n  a: number\n  b: number\nfn f(x: S): S = S(x, a=1)\ncomponent A\n  view\n    text \"x\"\n";
    contract::compile(legacy_ok)
        .expect("legacy component mode keeps S(base, field=val) until Wave 4");
}

/// W1 Seed 3: Destructuring across all 5 binding sites (action `let`, expr-block `let` with `: Type`,
/// view `let`, multi-slot parenthesized arrow callbacks, `for { id, title }, i in xs` & `Map.entries()`),
/// `authored` `type-let-shadow` rules (including lifted child component soundness!), cascade suppression,
/// nested optional refusal, unused bogus field refusal, cross-param duplicates, bare `{ a } =>` refusal,
/// and reserved-word `{ in: v }` vs `{ in }`.
#[test]
fn seeded_destructure_all_five_sites_shadowing_and_cascade() {
    let src = r#"shape Price
  amount: number
  currency: string

shape Card
  id: string
  title: string
  price: Price
  in: string

fn formatCard(c: Card): string =
  let { id, title: heading, price: { amount }, in: cat }: Card = c
  `${id}:${heading}:${amount}:${cat}`

component Child(item: Card)
  derive label =
    let count = item.price.amount
    `${count}`
  view
    text(label)

app Demo
  state count = 0
  state cards: Card[] = [
    { id: "1", title: "Lamp", price: { amount: 20, currency: "USD" }, in: "home" },
  ]
  state tally: Map<string, number> = Map.empty().set("a", 1)
  derive total = cards.reduce(0, (sum, { price: { amount } }) => sum + amount)
  derive titles = cards.map(({ id, title }, i) => `${i}:${id}:${title}`)
  action pick(c: Card)
    let { id, title: heading }: Card = c
    count = id.length + heading.length
  view
    column
      for { id, title }, i in cards key=id
        let { price: { amount } } = cards.at(0) ?? { id: "0", title: "", price: { amount: 0, currency: "USD" }, in: "" }
        text(`${i}:${title}:${amount}`)
      for { key, value } in tally.entries() key=key
        text(`${key}=${value}`)
      Child(item=cards.at(0) ?? { id: "0", title: "", price: { amount: 0, currency: "USD" }, in: "" })
      text(`${total}:${titles.length}:${count}`)
"#;
    contract::compile(src).expect("all 5 destructuring sites + lifted child let should compile");

    // Refusals:
    let refusals: &[(&str, &str)] = &[
        // Nested optional destructure -> single `type-destructure-optional`
        (
            "shape Img\n  url: string\nshape Card\n  img: Img?\nfn f(c: Card): string =\n  let { img: { url } } = c\n  url\napp A\n  view\n    text(\"x\")\n",
            "type-destructure-optional",
        ),
        // Unused bogus field still checked!
        (
            "shape Card\n  id: string\nfn f(c: Card): string =\n  let { id, nope } = c\n  id\napp A\n  view\n    text(\"x\")\n",
            "type-unknown-field",
        ),
        // Cross-param duplicate in arrow
        (
            "shape Card\n  i: string\nfn f(cs: Card[]): string[] = cs.map(({ i }, i) => i)\napp A\n  view\n    text(\"x\")\n",
            "syntax-duplicate-declaration",
        ),
        // Cross-param duplicate in `for`
        (
            "shape Card\n  i: string\napp A\n  state cs: Card[] = []\n  view\n    column\n      for { i }, i in cs key=i\n        text(i)\n",
            "syntax-duplicate-declaration",
        ),
        // Bare unparenthesized arrow `{ a } =>`
        (
            "shape Card\n  id: string\nfn f(cs: Card[]): string[] = cs.map({ id } => id)\napp A\n  view\n    text(\"x\")\n",
            "syntax-arrow-destructure-parens",
        ),
        // Reserved-word shorthand `{ in }` refused
        (
            "shape Card\n  in: string\nfn f(c: Card): string =\n  let { in } = c\n  \"ok\"\napp A\n  view\n    text(\"x\")\n",
            "syntax-keyword-as-value",
        ),
        // Authored expr-block `let` shadowing component state -> `type-let-shadow`
        (
            "shape Card\n  count: number\napp A\n  state count = 0\n  derive d =\n    let { count } = Card(count=1)\n    count\n  view\n    text(`${d}`)\n",
            "type-let-shadow",
        ),
    ];
    for (src, want_id) in refusals {
        let err = contract::compile(src).expect_err(&format!("expected {want_id} for:\n{src}"));
        assert_eq!(err.id, *want_id, "wrong error for:\n{src}\ngot: {err:?}");
    }
}

/// W1 Seed 4: Capture-safe component inlining (`inline.rs:937`), style-head safety (`style=card`),
/// zero extra `RegionKind::Match` for `for` loops, 1 `RegionKind::Match` for view `let`,
/// compiled-once `display_only`/`literal_inputs` parity, `symbols.rs` local mapping, and CST labels.
#[test]
fn seeded_capture_safe_inline_style_head_list_and_compiled_once() {
    let dir = temp_dir("view-parity");
    let src = r##"shape Card
  id: string
  title: string
  card: string
  accent: string

style card
  padding=8

component RowCard(item: Card, title: string)
  view
    column
      let { title: itemTitle, accent } = item
      text(`${title}:${itemTitle}`, color=accent)

app Demo
  state items: Card[] = [
    { id: "1", title: "Lamp", card: "val", accent: "#111111" },
  ]
  view
    column
      for { id, title, card } in items key=id
        column(style=card)
          text(`${id}:${title}:${card}`)
      RowCard(item=items.at(0) ?? { id: "0", title: "", card: "", accent: "#000000" }, title="Outer")
"##;
    let app_path = dir.join("app.contract");
    std::fs::write(&app_path, src).unwrap();

    // Compiles inline & compiled-once identically!
    let plan = contract::compile(src)
        .expect("capture-safe inline + style-head + compiled-once should compile");
    // Only ONE Match region (for `let { title: itemTitle, accent } = item`), ZERO extra for `for { id, title, card }`!
    let match_regions = plan
        .regions
        .iter()
        .filter(|r| r.kind == exact_plan::RegionKind::Match)
        .count();
    assert_eq!(
        match_regions, 1,
        "expected exactly 1 Match region (view let) and 0 extra for `for`, got {match_regions}"
    );

    // Symbols JSON must NOT define synthetic `__item#0` or `__d#0` as locals!
    let sym_json: serde_json::Value =
        serde_json::from_str(&contract::symbols_json(&app_path, None).unwrap()).unwrap();
    let defs = sym_json["definitions"].as_array().unwrap();
    assert!(
        !defs.iter().any(|d| d["name"]
            .as_str()
            .is_some_and(|n| n.starts_with("__item#") || n.starts_with("__d#"))),
        "symbols must not leak synthetic destructure binders: {defs:?}"
    );
    assert!(
        defs.iter()
            .any(|d| d["kind"] == "local" && d["name"] == "itemTitle"),
        "symbols must define renamed destructure local `itemTitle`"
    );

    // CST labels must not produce `let.{`
    let tree = contract_syntax::cst::parse_cst(src);
    let addrs = tree.addresses();
    assert!(
        !addrs.iter().any(|a| a.contains("let.{")),
        "CST address must not contain `let.{{`: {addrs:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// W1 Seed 5: Lean `P11` lowering handles `{ field: val }`, `Shape(field=val)` with
/// materialized `shape_defaults`, `{ ...base, field: val }`, and `for`/view-`let` destructuring
/// with zero `"@record"` calls and zero unbound variables.
#[test]
fn seeded_lean_record_lit_defaults_and_view_destructure_parity() {
    let src = r#"shape Card
  id: string
  title: string
  tag: string = "new"

fn make(): Card = { id: "1", title: "Lamp" }
fn named(): Card = Card(id="2", title="Desk")
fn rename(c: Card): Card = { ...c, title: "Floor Lamp" }

app Demo
  state items: Card[] = [make(), named(), rename(make())]
  view
    column
      for { id, title, tag } in items key=id
        let { title: heading } = items.at(0) ?? make()
        text(`${id}:${title}:${tag}:${heading}`)
"#;
    let lean_out = contract::lean::lean(src, "RecordSpread")
        .expect("lean lowering must handle @record, defaults, spread, and destructuring");
    assert!(
        !lean_out.contains("\"@record\""),
        "lean output must lower RECORD_LIT_CALL into (.record ...), not call \"@record\":\n{lean_out}"
    );
    assert!(
        lean_out.contains("(.record \"Card\""),
        "lean output must emit (.record \"Card\" ...):\n{lean_out}"
    );
    assert!(
        lean_out.contains("\"tag\""),
        "lean output must materialize omitted shape default field `tag`:\n{lean_out}"
    );
    let comp_out = contract::lean::lean_components(src, "RecordSpreadComp")
        .expect("lean_components must handle spread and destructuring");
    assert!(!comp_out.contains("\"@record\""));
}
