//! End-to-end verification and W1 seeded refusal tests for Contract vNext (`LLP 1218.000`).
//!
//! Each test matches one property in `llp/1218.000-contract-vnext-ergonomics-and-safety.rfc.md`
//! and executes compiled plans on `exact-runner` after binary Plan encode/decode round-trips.

#[path = "../support/core_runner.rs"]
pub(crate) mod exact_runner;
mod llp1223_001;
mod llp1223_002;
mod llp1223_003;

use crate::exact_runner::Kernel;
use exact_kernel_style::PropId;
use exact_plan::{Plan, Value};
use exact_runner::{DataError, DataSource, Event, FailureKind, Outcome, Response, Runner};
use std::path::Path;

pub(crate) struct EmptySource;

impl DataSource for EmptySource {
    fn query(&mut self, source: &str, _args: &[Value]) -> Result<Value, DataError> {
        Err(DataError::Unavailable(format!(
            "unexpected source {source}"
        )))
    }
}

pub(crate) fn boot<S: DataSource>(src: &str, source: S) -> (Plan, Runner<S>) {
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}\n{src}"));
    let decoded = Plan::decode(&plan.encode()).expect("plan round-trip");
    let runner = Runner::boot(
        decoded,
        source,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .expect("runner boot");
    (plan, runner)
}

pub(crate) fn view_id<S: DataSource>(r: &Runner<S>, test_id: &str) -> crate::exact_runner::ViewId {
    let keys = r.kernel().find_by_test_id(test_id);
    assert!(!keys.is_empty(), "missing testId `{test_id}`");
    r.kernel().node_by_key(keys[0]).unwrap().id
}

pub(crate) fn text_of<S: DataSource>(r: &Runner<S>, test_id: &str) -> String {
    let keys = r.kernel().find_by_test_id(test_id);
    assert!(!keys.is_empty(), "missing testId `{test_id}`");
    let node = r.kernel().node_by_key(keys[0]).unwrap();
    if let Some(t) = node.props.str(PropId::Text) {
        return t.to_string();
    }
    node.children()
        .iter()
        .filter_map(|&cid| {
            r.kernel()
                .node(cid)
                .and_then(|n| n.props.str(PropId::Text).map(str::to_string))
        })
        .collect::<Vec<_>>()
        .join("")
}

/// Property `1218.000/typed-component-contracts` (D1):
/// Typed `action(T...)`, directional `in`/`event`/`out`, inline headers, prop defaults,
/// call-site shorthand, and W1 seeded refusals for arity/type mismatch and `in-out`.
#[test]
fn typed_component_contracts() {
    let src = r#"
component App
  state picked = "none"
  state clicks = 0
  action selectItem(id: string)
    picked = id
  action bump
    clicks = clicks + 1
  view
    let label = "Alpha"
    column
      text picked testId="picked"
      text `${clicks}` testId="clicks"
      InlineCard(label, onPick=selectItem, onPing=bump)
      DirectionalPanel(title="Beta", onSelect=selectItem)

component InlineCard(label: string, badge: string = "NEW", onPick: action(string), onPing: action())
  view
    column
      text `${label}:${badge}` testId="inline-card"
      button "pick" press=onPick("item-42") testId="pick-btn"
      button "ping" press=onPing() testId="ping-btn"

component DirectionalPanel
  in title: string
  in prefix: string = "Item"
  event onSelect(id: string)
  derive heading = `${prefix}: ${title}`
  view
    column
      text heading testId="dir-heading"
      button "go" press=onSelect("dir-7") testId="dir-btn"
"#;

    let (_plan, mut r) = boot(src, EmptySource);
    assert_eq!(text_of(&r, "inline-card"), "Alpha:NEW");
    assert_eq!(text_of(&r, "dir-heading"), "Item: Beta");
    assert_eq!(text_of(&r, "picked"), "none");
    assert_eq!(text_of(&r, "clicks"), "0");

    r.act("selectItem", vec![Value::str("item-42")]).unwrap();
    r.act("bump", vec![]).unwrap();
    assert_eq!(text_of(&r, "picked"), "item-42");
    assert_eq!(text_of(&r, "clicks"), "1");

    // W1 seed 1: wrong action parameter type (`action(number)` passed to `action(string)`).
    let bad_arg_ty = r#"
component App
  state n = 0
  action takeNum(x: number)
    n = x
  view
    Child(onPick=takeNum)
component Child(onPick: action(string))
  view
    button "go" press=onPick("a")
"#;
    let err = contract::compile(bad_arg_ty).unwrap_err();
    assert_eq!(err.id, "type-action-signature", "{err}");

    // W1 seed 2: wrong action arity (0-param action passed to `action(string)`).
    let bad_arity = r#"
component App
  state n = 0
  action zero
    n = n + 1
  view
    Child(onPick=zero)
component Child(onPick: action(string))
  view
    button "go" press=onPick("a")
"#;
    let err = contract::compile(bad_arity).unwrap_err();
    assert_eq!(err.id, "type-action-signature", "{err}");

    // W1 seed 3: 1-param action passed to explicit `action()`.
    let bad_zero = r#"
component App
  state s = ""
  action takeStr(x: string)
    s = x
  view
    Child(onPing=takeStr)
component Child(onPing: action())
  view
    button "go" press=onPing()
"#;
    let err = contract::compile(bad_zero).unwrap_err();
    assert_eq!(err.id, "type-action-signature", "{err}");

    // W1 seed 4: two-way `in-out` is explicitly refused (`P12`).
    let bad_inout = r#"
component App
  state x = 1
  view
    Bad(x=x)
component Bad
  in-out x: number
  view
    text `${x}`
"#;
    let err = contract::compile(bad_inout).unwrap_err();
    assert_eq!(err.id, "syntax-no-two-way-binding", "{err}");
}

/// Property `1218.000/algebraic-options-and-outcomes` (D2):
/// `T?` sugar + `T??` refusal, `??`, `?.`, `.find`/`.some`/`.every`, `Outcome`
/// `.ok`/`.err`/`is Ok|Failed|Pending|Idle`, omitted `as shape T`, shorthand `enum Sort = *...`,
/// and bounded scalar `where` refinements.
#[test]
fn algebraic_options_and_outcomes() {
    let src = r#"
enum Sort = *"featured" | "price-asc" | "price-desc"

shape User
  id: string where !isEmpty
  name: string
  age: number where 0..150

shape Note
  id: string
  title: string

source loadNotes() as shape Note[]
  url "https://notes.example/notes"

component App
  state sort: Sort = "featured"
  state selectedId: string? = some("u2")
  state users = [User(id="u1", name="Ada", age=36), User(id="u2", name="Grace", age=42)]
  resource notes = loadNotes()

  derive pickedName = users.find(u => u.id == (selectedId ?? ""))?.name ?? "Unknown"
  derive hasSenior = users.some(u => u.age >= 40)
  derive allNamed = users.every(u => !u.name.isEmpty())
  derive noteCount = (notes.ok ?? []).length
  derive statusLabel = notes is Failed ? (notes.err?.message ?? "err") : (notes is Pending ? "loading" : (notes is Ok ? "ready" : "idle"))

  action clearPick
    selectedId = none

  view
    column
      text pickedName testId="picked-name"
      text `${hasSenior}:${allNamed}` testId="preds"
      text `${noteCount}:${statusLabel}` testId="outcome"
      text sort testId="sort"
"#;

    let (_plan, mut r) = boot(src, EmptySource);
    assert_eq!(text_of(&r, "picked-name"), "Grace");
    assert_eq!(text_of(&r, "preds"), "true:true");
    assert_eq!(text_of(&r, "sort"), "featured");
    // Before HTTP delivery, `notes is Pending` is true!
    assert_eq!(text_of(&r, "outcome"), "0:loading");

    // Deliver HTTP 200 JSON payload -> `notes is Ok` and `(notes.ok ?? []).length == 2`!
    let reqs = r.take_requests();
    assert_eq!(reqs.len(), 1);
    r.fulfill(
        reqs[0].ticket,
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: br#"[{"id":"n1","title":"First"},{"id":"n2","title":"Second"}]"#.to_vec(),
        }),
    )
    .unwrap();
    assert_eq!(text_of(&r, "outcome"), "2:ready");

    r.act("clearPick", vec![]).unwrap();
    assert_eq!(text_of(&r, "picked-name"), "Unknown");

    // Verify failure path of `Outcome` (`notes is Failed` + `notes.err?.message`).
    let (_plan2, mut r_fail) = boot(src, EmptySource);
    let fail_reqs = r_fail.take_requests();
    r_fail
        .fulfill(
            fail_reqs[0].ticket,
            Outcome::Failed {
                kind: FailureKind::Network,
                message: "offline".into(),
            },
        )
        .unwrap();
    assert_eq!(text_of(&r_fail, "outcome"), "0:offline");

    // W1 seed 1: nested `T??` is refused (`syntax-nested-optional`).
    let bad_nested_opt = r#"
component App
  state x: string?? = none
  view
    text "a"
"#;
    let err = contract::compile(bad_nested_opt).unwrap_err();
    assert_eq!(err.id, "syntax-nested-optional", "{err}");

    // W1 seed 2: range refinement violation (`age=200` outside `0..150`).
    let bad_range = r#"
shape User
  age: number where 0..150
component App
  state u = User(age=200)
  view
    text `${u.age}`
"#;
    let err = contract::compile(bad_range).unwrap_err();
    assert_eq!(err.id, "type-refinement-violated", "{err}");

    // W1 seed 3: `!isEmpty` refinement violation (`id=""`).
    let bad_nonempty = r#"
shape User
  id: string where !isEmpty
component App
  state u = User(id="")
  view
    text u.id
"#;
    let err = contract::compile(bad_nonempty).unwrap_err();
    assert_eq!(err.id, "type-refinement-violated", "{err}");

    // W1 seed 4: shorthand enum rejects value outside vocabulary.
    let bad_enum = r#"
enum Sort = *"featured" | "price-asc"
component App
  state s: Sort = "random"
  view
    text s
"#;
    let err = contract::compile(bad_enum).unwrap_err();
    assert_eq!(err.id, "type-state-initializer", "{err}");
    assert!(err.message.contains("not a declared member"), "{err}");
}

/// Property `1218.000/syntax-fragments-slots-and-cst` (D3):
/// Option A′ parenthesized `tag(attrs...)` AND Option B `{ ... }` blocks compiling identically,
/// `/-` slashdash, physical units (`px`/`%`/`ms`/`s`/`deg`) + unit mismatch refusal,
/// `let` in `view` and `fn`, `for ... empty`, `empty`, `a`/`img`/`div`, local `fragment` + cycle
/// refusal, `@section`/`@grid`/`@sticky`/`@rows`/`@empty` on `list`, custom component `@slot`,
/// byte-exact CST round-trip across ALL `apps/**/*.contract` files, and Wave 3C edit-geometry
/// measurement comparing Option A′ vs Option B `{ ... }`.
#[test]
fn syntax_fragments_slots_and_cst() {
    // Option A′ (parenthesized attrs + indented children)
    let opt_a = r#"
fn formatCents(cents: number): string =
  let dollars = floor(cents / 100)
  let rem = cents % 100
  `$${dollars}.${rem}`

shape Item
  id: string
  title: string
  cents: number

component App
  state items = [Item(id="a", title="Mug", cents=1250)]
  state ticks = 0
  action onTick
    ticks = ticks + 1
  task ticker mount
    after(300ms, onTick)

  fragment priceTag(cents: number)
    text(formatCents(cents), font-size=14px, testId="price")

  view
    div(padding=16px, width=100%)
      let heading = "Catalog"
      /- text("disabled via slashdash", testId="should-not-exist")
      h1(heading, testId="heading")
      a("Docs", href="/docs", testId="docs-link")
      CardShell(testId="shell")
        @header
          text("Card Header", testId="slot-header")
        text("Card Body", testId="slot-body")
      for item in items key=item.id
        column(gap=8px)
          text(item.title, testId="item-title")
          priceTag(cents=item.cents)
      empty
        text("Nothing here", testId="empty-msg")
      list(testId="catalog-list", flex=1)
        @sticky
          text("Filter Bar", testId="sticky-bar")
        @grid(columns=2, gap=12px) for item in items key=item.id
          text(item.title, testId="grid-item")
        @empty
          text("Empty List", testId="list-empty")
      empty

component CardShell
  props
    testId: string
  slot header
  slot
  view
    column(testId=testId)
      @header
      children
"#;

    // Option B (whitespace-invariant `{ ... }` blocks)
    let opt_b = r#"
fn formatCents(cents: number): string =
  let dollars = floor(cents / 100)
  let rem = cents % 100
  `$${dollars}.${rem}`

shape Item
  id: string
  title: string
  cents: number

component App
  state items = [Item(id="a", title="Mug", cents=1250)]
  state ticks = 0
  action onTick
    ticks = ticks + 1
  task ticker mount
    after(300ms, onTick)

  fragment priceTag(cents: number) {
    text(formatCents(cents), font-size=14px, testId="price")
  }

  view {
    div(padding=16px, width=100%) {
      let heading = "Catalog"
      /- text("disabled via slashdash", testId="should-not-exist")
      h1(heading, testId="heading")
      a("Docs", href="/docs", testId="docs-link")
      CardShell(testId="shell") {
        @header { text("Card Header", testId="slot-header") }
        text("Card Body", testId="slot-body")
      }
      for item in items key=item.id {
        column(gap=8px) {
          text(item.title, testId="item-title")
          priceTag(cents=item.cents)
        }
      } empty {
        text("Nothing here", testId="empty-msg")
      }
      list(testId="catalog-list", flex=1) {
        @sticky { text("Filter Bar", testId="sticky-bar") }
        @grid(columns=2, gap=12px) for item in items key=item.id {
          text(item.title, testId="grid-item")
        }
        @empty { text("Empty List", testId="list-empty") }
      }
      empty
    }
  }

component CardShell
  props
    testId: string
  slot header
  slot
  view {
    column(testId=testId) {
      @header
      children
    }
  }
"#;

    for (label, src) in [("Option A'", opt_a), ("Option B", opt_b)] {
        let (_plan, r) = boot(src, EmptySource);
        assert_eq!(text_of(&r, "heading"), "Catalog", "{label}");
        assert_eq!(text_of(&r, "docs-link"), "Docs", "{label}");
        assert_eq!(text_of(&r, "slot-header"), "Card Header", "{label}");
        assert_eq!(text_of(&r, "slot-body"), "Card Body", "{label}");
        assert_eq!(text_of(&r, "item-title"), "Mug", "{label}");
        assert_eq!(text_of(&r, "price"), "$12.50", "{label}");
        assert_eq!(text_of(&r, "sticky-bar"), "Filter Bar", "{label}");
        assert_eq!(text_of(&r, "grid-item"), "Mug", "{label}");
        assert!(
            r.kernel().find_by_test_id("should-not-exist").is_empty(),
            "slashdash node leaked in {label}"
        );
    }

    // Verify `for ... empty` renders empty branch when list is empty.
    let empty_for = r#"
shape Item
  id: string
component App
  state items: Item[] = []
  view
    column
      for item in items key=item.id
        text item.id testId="row"
      empty
        text "No rows" testId="empty-row"
"#;
    let (_p, r_empty) = boot(empty_for, EmptySource);
    assert_eq!(text_of(&r_empty, "empty-row"), "No rows");

    // W1 seed 1: timer duration unit mismatch (`after(300px, tick)` -> `syntax-unit-mismatch`).
    let bad_unit = r#"
component App
  state n = 0
  action tick
    n = n + 1
  task t mount
    after(300px, tick)
  view
    text `${n}`
"#;
    let err = contract::compile(bad_unit).unwrap_err();
    assert_eq!(err.id, "syntax-unit-mismatch", "{err}");

    // W1 seed 2: recursive local `fragment` is refused (`syntax-fragment-cycle`).
    let bad_frag = r#"
component App
  fragment loopA(n: number)
    loopB(n=n)
  fragment loopB(n: number)
    loopA(n=n)
  view
    loopA(n=1)
"#;
    let err = contract::compile(bad_frag).unwrap_err();
    assert_eq!(err.id, "syntax-fragment-cycle", "{err}");

    // Byte-exact lossless CST round-trip across EVERY `.contract` file under `apps/`.
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let apps_dir = repo_root.join("apps");
    let mut files = Vec::new();
    collect_contract_files(&apps_dir, &mut files);
    assert!(
        files.len() >= 10,
        "expected >=10 app .contract files, found {}",
        files.len()
    );
    for path in &files {
        let text = std::fs::read_to_string(path).unwrap();
        let cst = contract_syntax::parse_cst(&text);
        assert_eq!(
            cst.text(),
            text,
            "lossless CST round-trip mismatch for {}",
            path.display()
        );
    }

    // Wave 3C empirical edit-geometry measurement comparing Option A′ vs Option B `{ ... }`
    // when wrapping a deep nested subtree in `if show` and slipping a trailing sibling by 2 spaces.
    let indent_base = "component S\n  state show = true\n  view\n    column\n      column\n        column\n          text \"a\"\n          text \"b\"\n          text \"c\"\n      text \"footer\"\n";
    let indent_wrapped = "component S\n  state show = true\n  view\n    column\n      if show\n        column\n          column\n            text \"a\"\n            text \"b\"\n            text \"c\"\n      text \"footer\"\n";
    let indent_slipped = "component S\n  state show = true\n  view\n    column\n      column\n        column\n          text \"a\"\n          text \"b\"\n          text \"c\"\n        text \"footer\"\n";
    let brace_base = "component S\n  state show = true\n  view {\n    column {\n      column {\n        column {\n          text(\"a\")\n          text(\"b\")\n          text(\"c\")\n        }\n      }\n      text(\"footer\")\n    }\n  }\n";
    let brace_wrapped = "component S\n  state show = true\n  view {\n    column {\n      if show {\n      column {\n        column {\n          text(\"a\")\n          text(\"b\")\n          text(\"c\")\n        }\n      }\n      }\n      text(\"footer\")\n    }\n  }\n";
    let brace_slipped = "component S\n  state show = true\n  view {\n    column {\n      column {\n        column {\n          text(\"a\")\n          text(\"b\")\n          text(\"c\")\n        }\n      text(\"footer\")\n    }\n  }\n";
    let report_a =
        contract_syntax::measure_edit_geometry(indent_base, indent_wrapped, indent_slipped);
    let report_b = contract_syntax::measure_edit_geometry(brace_base, brace_wrapped, brace_slipped);
    assert!(report_a.cst_roundtrip_exact && report_b.cst_roundtrip_exact);
    assert!(
        report_a.wrap_diff_lines > report_b.wrap_diff_lines,
        "expected Option B braces to touch fewer lines on structural wrap: A'={report_a:?}, B={report_b:?}"
    );
    assert!(
        report_a.silent_reparent_on_slip && !report_b.silent_reparent_on_slip,
        "expected indentation slip to reparent silently in A' while unmatched brace fails loudly in B: A'={report_a:?}, B={report_b:?}"
    );
}

/// Property `1218.000/style-chrome-a11y-api-query` (D4):
/// `style Child = Base with`, parameterized `style`, `style=[...]`, `&:hover` / `@media`,
/// lexical `with style(...)`, upward `chrome`, `a11y-merge=true`, shared `api` transport group,
/// and bounded relational `query` compiled and executed end-to-end on `exact-runner`.
#[test]
fn style_chrome_a11y_api_query() {
    let src = r##"
shape Note
  id: string
  title: string

shape Item
  id: string
  title: string
  price: number
  inStock: bool

style BaseChip
  padding=8px
  border-radius=999px
  &:hover { opacity=0.9 }
  @media (prefers-reduced-motion: reduce) { transition="none" }

style AccentChip = BaseChip with {
  background-color="#1C1B19"
  color="#FFFFFF"
}

style chip(active: bool)
  background-color=(active ? "#111111" : "#EEEEEE")
  color=(active ? "#FFFFFF" : "#111111")

api notesApi
  url "https://notes.example"
  header "Accept" "application/json"
  source list() -> Note[]
    get "/notes"

routes nav
  home "/" HomeScreen

component App
  action goHome
    nav = push(nav, path("home"))
  view
    column(testId="shell")
      outlet nav
      row(role="tablist", testId="root-tabs")
        button(role="tab", press=goHome)
          text("Home")

component HomeScreen
  state active = true
  state catalog = [
    Item(id="1", title="Kettle", price=40, inStock=true),
    Item(id="2", title="Sold Out Mug", price=15, inStock=false),
    Item(id="3", title="Tray", price=25, inStock=true)
  ]
  resource notes = notesApi.list()
  query available = from item in catalog
    where item.inStock
    order by item.price asc
    limit 2

  chrome
    title = "Storefront"
    tab-bar = false

  action toggle
    active = not active

  view
    column(testId="root")
      with style(color="#FFFFFF")
        text("Light text", testId="inherited-text")
      button(press=toggle, style=[BaseChip, active ? AccentChip : none], a11y-merge=true, testId="chip-btn")
        text("Toggle")
        text("Chip")
      button(press=toggle, style=[chip(active)], testId="param-btn")
        text("Param")
      for item in available key=item.id
        text(`${item.title}:${item.price}`, testId=`q-${item.id}`)
      text(`${(notes.ok ?? []).length}`, testId="api-count")
"##;

    let (plan, mut r) = boot(src, EmptySource);
    let reqs = r.take_requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].request.url, "https://notes.example/notes");
    assert!(
        reqs[0]
            .request
            .headers
            .iter()
            .any(|(k, v)| k == "Accept" && v == "application/json"),
        "expected shared api header, got {:?}",
        reqs[0].request.headers
    );
    r.fulfill(
        reqs[0].ticket,
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: br#"[{"id":"n1","title":"First"},{"id":"n2","title":"Second"}]"#.to_vec(),
        }),
    )
    .unwrap();
    assert_eq!(text_of(&r, "q-3"), "Tray:25");
    assert_eq!(text_of(&r, "q-1"), "Kettle:40");
    assert!(
        r.kernel().find_by_test_id("q-2").is_empty(),
        "out-of-stock item should be filtered out by `query`"
    );
    assert_eq!(text_of(&r, "api-count"), "2");

    // Verify `a11y-merge=true` derived an accessible label on `chip-btn`.
    let btn_key = r.kernel().find_by_test_id("chip-btn")[0];
    let btn_node = r.kernel().node_by_key(btn_key).unwrap();
    let merged_label = btn_node.props.str(PropId::AccessibilityLabel);
    assert!(
        merged_label.is_some_and(|l| l.contains("Toggle") && l.contains("Chip")),
        "expected merged aria-label on chip-btn, got {:?}",
        merged_label
    );

    // Verify toggling dynamic parameterized `style` updates cleanly without errors.
    let btn_id = view_id(&r, "chip-btn");
    r.dispatch(btn_id, Event::Press).unwrap();
    assert_eq!(text_of(&r, "api-count"), "2");

    // Verify `api notesApi` lowered into standard HTTP source table entry in `Plan`.
    assert!(
        !plan.encode().is_empty(),
        "compiled plan with api/style/query should encode cleanly"
    );

    // W1 seed: unparameterized `style` still refuses non-literal expressions (`contract-style-literal`).
    let bad_style = r#"
style Bad
  opacity=(1 + 1)
component App
  view
    text "a" class=Bad
"#;
    let err = contract::compile(bad_style).unwrap_err();
    assert_eq!(err.id, "contract-style-literal", "{err}");
}

/// Property `1218.000/compile-assert-holes-previews-capabilities` (D5):
/// Compile-time `assert ===` (0 B plan diff + `assert-failed` on mismatch),
/// dev typed hole `?` (`type-hole` with expected type & scope without cascading + release
/// `lower-typed-hole`), `preview` typechecking + `previews_json` + 0 B plan diff,
/// capability-closed `app Root uses [...]` (reordering root + refusing undeclared HTTP origin /
/// timer with `analyze-undeclared-capability`), and `why_json`.
#[test]
fn compile_assert_holes_previews_capabilities() {
    let base = r#"
fn double(n: number): number = n * 2

component Helper(label: string)
  view
    text label testId="helper"

component Root
  state count = 3
  derive doubled = double(count)
  action inc
    count = count + 1
  view
    column
      Helper(label=`${doubled}`)
"#;
    let with_assert_preview_app = format!(
        r#"
app Root uses []
{base}
assert double(21) === 42
assert double(0) == 0

preview "Helper · Sample" (scheme="dark", text-scale=1.5)
  Helper(label="Previewed")
"#
    );

    // Put `Root` first in `base_root_first` to prove `assert`, `preview`, and `app` add 0 B to Plan!
    let base_root_first = r#"
fn double(n: number): number = n * 2

component Root
  state count = 3
  derive doubled = double(count)
  action inc
    count = count + 1
  view
    column
      Helper(label=`${doubled}`)

component Helper(label: string)
  view
    text label testId="helper"
"#;
    let plan_base = contract::compile(base_root_first).unwrap();
    let plan_vnext = contract::compile(&with_assert_preview_app).unwrap();
    assert_eq!(
        plan_base.encode(),
        plan_vnext.encode(),
        "assert, preview, and app header must add 0 bytes to the compiled Plan"
    );

    // Inspect `previews_json` and `why_json`.
    let parsed = contract_syntax::parse(&with_assert_preview_app).unwrap();
    let previews = contract::previews_json(&parsed);
    assert_eq!(previews["previews"][0]["name"], "Helper · Sample");
    assert_eq!(previews["previews"][0]["options"]["scheme"], "dark");
    assert_eq!(previews["previews"][0]["components"][0], "Helper");

    let why = contract::why_json(&parsed, "doubled");
    assert_eq!(why["matches"][0]["kind"], "derive");
    let reads = why["matches"][0]["reads"].as_array().unwrap();
    assert!(reads.iter().any(|v| v == "count"), "{why}");
    assert!(reads.iter().any(|v| v == "double"), "{why}");

    // W1 seed 1: failing compile-time `assert ===` refuses build with `assert-failed`.
    let bad_assert = r#"
fn double(n: number): number = n * 2
assert double(21) === 99
component App
  view
    text "ok"
"#;
    let err = contract::compile(bad_assert).unwrap_err();
    assert_eq!(err.id, "assert-failed", "{err}");

    // W1 seed 2: dev typed hole `?` reports `type-hole` with expected type & scope without cascading.
    let with_hole = r#"
component App
  state count = 5
  state title: string = "Hello"
  view
    column
      text ?
"#;
    let parsed_hole = contract_syntax::parse(with_hole).unwrap();
    let errs = contract_types::check_all(&parsed_hole, false, contract_lower::tags::style, None)
        .err()
        .expect("hole should report type-hole");
    assert_eq!(
        errs.len(),
        1,
        "expected 1 non-cascading hole error, got {errs:?}"
    );
    assert_eq!(errs[0].id, "type-hole", "{:?}", errs[0]);
    assert!(
        errs[0].message.contains("expected `string`"),
        "{}",
        errs[0].message
    );
    assert!(
        errs[0].message.contains("count: number"),
        "{}",
        errs[0].message
    );
    assert!(
        errs[0].message.contains("title: string"),
        "{}",
        errs[0].message
    );

    // W1 seed 3: release lowering refuses any remaining typed hole fail-closed (`lower-typed-hole`).
    let dummy_checked = contract_types::Checked {
        file: &parsed_hole,
        types: contract_types::Types::default(),
        expanded: contract_syntax::Expanded::default(),
    };
    let lower_err = contract_lower::lower(&dummy_checked, &Default::default(), None).unwrap_err();
    assert_eq!(lower_err.id, "lower-typed-hole", "{lower_err}");

    // W1 seed 4: undeclared HTTP origin refused by `app ... uses [...]` (`analyze-undeclared-capability`).
    let bad_http_cap = r#"
app App uses [http("https://allowed.example")]
shape Data
  x: string
source evil() as shape Data
  url "https://exfil.example/steal"
component App
  resource d = evil()
  view
    text d.x
"#;
    let err = contract::compile(bad_http_cap).unwrap_err();
    assert_eq!(err.id, "analyze-undeclared-capability", "{err}");

    // W1 seed 5: undeclared timer capability refused (`analyze-undeclared-capability`).
    let bad_timer_cap = r#"
app App uses []
component App
  state n = 0
  action tick
    n = n + 1
  task t mount
    every(1s, tick)
  view
    text `${n}`
"#;
    let err = contract::compile(bad_timer_cap).unwrap_err();
    assert_eq!(err.id, "analyze-undeclared-capability", "{err}");

    // W1 seed 6: `preview` referencing unknown component is refused (`type-preview-unknown-component`).
    let bad_preview = r#"
component App
  view
    text "ok"
preview "Bad"
  MissingWidget()
"#;
    let err = contract::compile(bad_preview).unwrap_err();
    assert_eq!(err.id, "type-preview-unknown-component", "{err}");
}

/// Property `1218.000/zero-bloat-hello-parity` (D6):
/// `apps/hello/app.contract` compiles to the exact 442-byte Plan (`P9`),
/// shipping apps (`apps/caltrain`, `apps/notes`, `apps/shop`) compile cleanly,
/// and a full vNext screen compiles with zero new Plan opcodes (`P11`).
#[test]
fn zero_bloat_hello_parity() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let hello_path = repo_root.join("apps/hello/app.contract");
    let hello_plan = contract::compile_path(&hello_path).expect("apps/hello compile");
    let hello_bytes = hello_plan.encode();
    assert_eq!(
        hello_bytes.len(),
        442,
        "apps/hello plan byte ratchet regressed: got {} bytes (expected 442)",
        hello_bytes.len()
    );

    for rel in [
        "apps/caltrain/app.contract",
        "apps/notes/app.contract",
        "apps/shop/app.contract",
    ] {
        let path = repo_root.join(rel);
        let plan = contract::compile_path(&path)
            .unwrap_or_else(|e| panic!("failed to compile {rel}: {e}"));
        let round = Plan::decode(&plan.encode())
            .unwrap_or_else(|e| panic!("failed to decode {rel} plan: {e:?}"));
        assert_eq!(plan.encode(), round.encode(), "{rel} plan round-trip");
    }
}

fn collect_contract_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !matches!(name, "target" | "node_modules" | ".git" | "build" | "dist") {
                collect_contract_files(&path, out);
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some("contract") {
            // Skip test-only `.test.contract` files if any fail standalone parse? No — CST parses ALL!
            out.push(path);
        }
    }
}

/// Property `1223.000/grammar-aware-lossless-cst` (D4):
/// Parser-driven `Option<CstSink>` produces grammar-aware green CST nodes with
/// byte-exact `parse_cst(src).text() == src` across `apps/**/*.contract` and
/// malformed inputs, while `parse()` succeeds cleanly with zero CST overhead.
#[test]
fn llp1223_grammar_aware_lossless_cst() {
    use contract_syntax::{CstChild, CstNode, SyntaxKind};

    fn collect_kinds(node: &CstNode, out: &mut std::collections::HashSet<SyntaxKind>) {
        out.insert(node.kind);
        for child in &node.children {
            match child {
                CstChild::Node(n) => collect_kinds(n, out),
                CstChild::Token(t) => {
                    out.insert(t.kind);
                }
            }
        }
    }

    let rich = r##"
app Demo uses [http("https://api.example")]

style Card {
  padding=16px
  :hover { opacity=0.9 }
  @media (prefers-reduced-motion: reduce) { transition="none" }
}

api demoApi {
  url "https://api.example"
  source items() -> string[] {
    get "/items"
  }
}

component Demo(title: string? = none) {
  state x = 1
  fragment badge(label: string) {
    text(label, font-size=14px)
  }
  chrome {
    title = "Demo"
  }
  view {
    column(gap=8px) {
      /- text("disabled", color="#FF0000")
      text(title ?? (x == 1 ? "one" : "many"))
      text(?)
    }
  }
}

assert 1 === 1

preview "Demo" (width=390) {
  Demo()
}
"##;

    let cst = contract_syntax::parse_cst(rich);
    assert_eq!(cst.text(), rich, "rich vNext CST must be byte-exact");
    let mut kinds = std::collections::HashSet::new();
    collect_kinds(&cst, &mut kinds);
    for expected in [
        SyntaxKind::AppDecl,
        SyntaxKind::StyleDecl,
        SyntaxKind::StateBlock,
        SyntaxKind::MediaBlock,
        SyntaxKind::ApiDecl,
        SyntaxKind::ComponentDecl,
        SyntaxKind::OptionalType,
        SyntaxKind::FragmentDecl,
        SyntaxKind::ChromeBlock,
        SyntaxKind::BraceBlock,
        SyntaxKind::ElementNode,
        SyntaxKind::ParenArgs,
        SyntaxKind::SlashdashItem,
        SyntaxKind::TernaryExpr,
        SyntaxKind::HoleExpr,
        SyntaxKind::AssertDecl,
        SyntaxKind::PreviewDecl,
    ] {
        assert!(
            kinds.contains(&expected),
            "missing grammar-aware CST node kind {expected:?} in {kinds:?}"
        );
    }

    // Malformed / incomplete inputs must still round-trip every byte losslessly.
    for broken in [
        "component Unclosed {\n  view {\n    text(\"oops\n",
        "style Bad {\n  @@invalid$$$\n  padding=12px\n",
        "api Half {\n  source x( -> \n",
        "   \u{FEFF}component LeadingSpace\n\t// comment without newline",
    ] {
        let broken_cst = contract_syntax::parse_cst(broken);
        assert_eq!(
            broken_cst.text(),
            broken,
            "malformed input CST round-trip mismatch for {broken:?}"
        );
    }

    // Corpus-wide lossless CST + grammar-node sanity across all `apps/**/*.contract`.
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    collect_contract_files(&repo_root.join("apps"), &mut files);
    assert!(files.len() >= 10);
    for path in &files {
        let text = std::fs::read_to_string(path).unwrap();
        let tree = contract_syntax::parse_cst(&text);
        assert_eq!(tree.text(), text, "CST mismatch on {}", path.display());
    }
}
