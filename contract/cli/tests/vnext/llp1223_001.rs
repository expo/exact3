//! End-to-end verification and W1 seeded refusal tests for `LLP 1223.001`:
//! first-class typed AST, zero-silent-drop styles/@media/list/grid/chrome/a11y,
//! shared view `let`, `out` retirement, hygienic `Outcome`, and zero-opcode exhaustive `match`.

use crate::{boot, text_of, view_id, EmptySource};
use exact_kernel::{Display, Kernel, PositionType, PropId, StyleId};
use exact_plan::Plan;
use exact_runner::{Event, FailureKind, Outcome, Response, Runner};
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("exact-llp1223-{name}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn boot_plan(plan: Plan) -> Runner<EmptySource> {
    let decoded = Plan::decode(&plan.encode()).expect("plan round-trip");
    Runner::boot(
        decoded,
        EmptySource,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .expect("runner boot")
}

/// Property `1223.001/first-class-typed-ast` (D1):
/// Typed holes (`Expr::Hole`/`Node::Hole`), `Expr::OutcomeIs`, `TypeExpr::Infer`,
/// `Ty::Action(Option<Vec<Ty>>)` separating explicit `action()` from legacy bare `action`,
/// and multi-file `scope.rs` + post-merge `normalize_merged`.
#[test]
fn llp1223_first_class_typed_ast() {
    // 1. View-position `?` parses as `Node::Hole` (not a fake `text(?hole)` wrapper),
    //    reports expected `node` without cascading, and fails closed before emitting any Plan.
    let view_hole_src = "component App {\n  view {\n    column {\n      ?\n    }\n  }\n}\n";
    let parsed = contract_syntax::parse(view_hole_src).expect("view hole parses");
    let has_node_hole = contract_syntax::Node::walk(&parsed.components[0].view)
        .any(|n| matches!(n, contract_syntax::Node::Hole(_)));
    assert!(has_node_hole, "view-position `?` must parse as Node::Hole");
    let err = contract::compile(view_hole_src).unwrap_err();
    assert_eq!(err.id, "type-hole", "{err}");
    assert!(
        err.message.contains("expected `node`"),
        "view hole should report expected `node`, got: {err}"
    );

    // 2. Explicit `action()` (`Ty::Action(Some([]))`) refuses passing a 1-arg action AND
    //    refuses calling `cb(1)`, while legacy bare `action` (`Ty::Action(None)`) stays wildcard.
    let zero_arity_mismatch = r#"
component App {
  state n = 0
  action takeOne(x: number) {
    n = x
  }
  view {
    Child(onDone=takeOne)
  }
}
component Child(onDone: action()) {
  view {
    button("go", press=onDone())
  }
}
"#;
    let err = contract::compile(zero_arity_mismatch).unwrap_err();
    assert_eq!(err.id, "type-action-signature", "{err}");

    let zero_arity_call_err = r#"
component App {
  state n = 0
  action done {
    n = n + 1
  }
  view {
    Child(onDone=done)
  }
}
component Child(onDone: action()) {
  view {
    button("go", press=onDone(1))
  }
}
"#;
    let err = contract::compile(zero_arity_call_err).unwrap_err();
    assert_eq!(err.id, "type-action-signature", "{err}");

    let legacy_wildcard = r#"
component App {
  state n = 0
  action takeOne(x: number) {
    n = x
  }
  view {
    Child(cb=takeOne)
  }
}
component Child {
  props {
    cb: action
  }
  view {
    button("go", press=cb(5), testId="go")
  }
}
"#;
    let (_plan, mut r) = boot(legacy_wildcard, EmptySource);
    let go = view_id(&r, "go");
    r.dispatch(go, Event::Press).unwrap();

    // 3. Multi-file `use { Sort, Base } from "./parts.contract"` resolves shorthand `enum`
    //    and `style Child = Base with` AFTER `scope.rs` merging in `normalize_merged`.
    let dir = temp_dir("multifile-ast");
    std::fs::write(
        dir.join("parts.contract"),
        r##"
enum Sort = *"featured" | "price-asc"

style Base {
  padding=8px
  border-radius=6px
  :hover { opacity=0.9 }
  @media (prefers-reduced-motion: reduce) { transition="none" }
}
"##,
    )
    .unwrap();
    let app_path = dir.join("app.contract");
    std::fs::write(
        &app_path,
        r##"
use { Sort, Base } from "./parts.contract"

style Accent = Base with {
  background-color="#111111"
  color="#FFFFFF"
}

fn label(s: Sort): string = match s {
  case "featured" => "Featured"
  case "price-asc" => "Price: Low"
}

component App {
  state sort: Sort = "featured"
  view {
    column(testId="root") {
      text(label(sort), style=[Accent], testId="sort-label")
    }
  }
}
"##,
    )
    .unwrap();
    let plan = contract::compile_path(&app_path).expect("multi-file vNext compiles");
    let r = boot_plan(plan);
    assert_eq!(text_of(&r, "sort-label"), "Featured");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Property `1223.001/zero-silent-drop-styles-and-media` (D2):
/// Multi-file `@media (prefers-reduced-motion: reduce)` with `@media`-only `transition="none"` /
/// `animation="none"`, inheritance across `style ... with`, `0 B` on `apps/hello`,
/// refusal of nested `:hover` and unsupported `@media`, conditional `style=[...]` effective
/// merged host-look check, and inherited-only `with style(...)`.
#[test]
fn llp1223_zero_silent_drop_styles_and_media() {
    // 1. Multi-file `@media (prefers-reduced-motion: reduce)` with `@media`-only `transition` and
    //    `animation`, inherited across `style Child = Base with`, and effective merged `:hover`
    //    in `style=[Base, active ? Child : none]`.
    let dir = temp_dir("multifile-media");
    std::fs::write(
        dir.join("styles.contract"),
        r##"
style BaseChip {
  padding=8px
  :hover { opacity=0.85 }
  @media (prefers-reduced-motion: reduce) {
    transition="none"
    animation="none"
  }
}
"##,
    )
    .unwrap();
    let app_path = dir.join("app.contract");
    std::fs::write(
        &app_path,
        r##"
use { BaseChip } from "./styles.contract"

style ActiveChip = BaseChip with {
  background-color="#1C1B19"
  color="#FFFFFF"
}

component App {
  state active = true
  action toggle {
    active = not active
  }
  view {
    column(testId="root") {
      button(press=toggle, style=[BaseChip, active ? ActiveChip : none], testId="chip") {
        text("Toggle")
      }
    }
  }
}
"##,
    )
    .unwrap();
    let plan =
        contract::compile_path(&app_path).expect("multi-file @media + inherited style compiles");
    assert!(
        plan.resources
            .iter()
            .any(|res| &plan.strings[res.source.0 as usize] == "exactViewport"),
        "expected synthesized exactViewport resource for @media (prefers-reduced-motion: reduce)"
    );
    let mut r = boot_plan(plan);
    let chip = view_id(&r, "chip");
    r.dispatch(chip, Event::Press).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    // 2. `apps/hello` stays exact 228 B on Slate v1 Format 7 with zero synthesized `@exact_rm` resource (`P9`, `LLP 1229.004` S3a).
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let hello_plan = contract::compile_path(&repo_root.join("apps/hello/app.contract")).unwrap();
    assert_eq!(
        hello_plan.encode().len(),
        228,
        "apps/hello must stay 228 B on Slate v1 Format 7"
    );
    assert!(
        hello_plan.resources.is_empty(),
        "apps/hello must synthesize zero resources"
    );

    // 3. W1 seed: nested `:hover` inside `@media (prefers-reduced-motion: reduce)` is refused.
    let nested_hover = r##"
style Bad {
  @media (prefers-reduced-motion: reduce) {
    :hover { opacity=0.5 }
  }
}
component App {
  view { text("hi", class=Bad) }
}
"##;
    let err = contract::compile(nested_hover).unwrap_err();
    assert_eq!(err.id, "lower-media-state-literal", "{err}");

    // 4. W1 seed: unsupported `@media (prefers-color-scheme: dark)` is refused loudly.
    let bad_media = r##"
style Bad {
  @media (prefers-color-scheme: dark) {
    color="#FFFFFF"
  }
}
component App {
  view { text("hi", class=Bad) }
}
"##;
    let err = contract::compile(bad_media).unwrap_err();
    assert_eq!(err.id, "syntax-media-unsupported", "{err}");

    // 5. W1 seed: conditional `style=[Base, active ? HoverMod : none]` with differing effective
    //    `:hover` host look is refused loudly (`lower-style-conditional-look`).
    let diff_hover = r##"
style Base {
  padding=8px
}
style HoverMod {
  :hover { opacity=0.5 }
}
component App {
  state active = true
  view {
    button(style=[Base, active ? HoverMod : none]) {
      text("hi")
    }
  }
}
"##;
    let err = contract::compile(diff_hover).unwrap_err();
    assert_eq!(err.id, "lower-style-conditional-look", "{err}");

    // 6. Lexical `with style(...)`: applies inherited props across containers and controls without
    //    overriding explicit child attributes, and refuses non-inherited box properties.
    let with_style_ok = r##"
component App {
  view {
    with style(color="#112233", color-scheme="dark", font-size=18px) {
      Child()
    }
  }
}
component Child {
  view {
    column(testId="box") {
      text("Inherited", testId="inh")
      text("Override", color="#FF0000", testId="ovr")
    }
  }
}
"##;
    let (_plan, r) = boot(with_style_ok, EmptySource);
    let inh = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("inh")[0])
        .unwrap();
    let ovr = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("ovr")[0])
        .unwrap();
    let box_node = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("box")[0])
        .unwrap();
    assert!(
        inh.style.mask.has(StyleId::TextColor),
        "with style(color=...) must reach text inside inlined child"
    );
    assert_ne!(
        inh.style.text_color, ovr.style.text_color,
        "explicit child color must override with style(...)"
    );
    assert!(
        box_node.style.mask.has(StyleId::ColorScheme),
        "with style(color-scheme=...) must apply to container"
    );

    // 6b. `with style(color=...)` propagates onto `<svg>` (`stroke="currentColor"` icons).
    let with_style_svg = r##"
component App {
  view {
    with style(color="#6E6A63") {
      view {
        Icon()
      }
    }
  }
}
component Icon {
  view {
    svg(width=24, height=24, viewBox="0 0 24 24", fill="none", stroke="currentColor", testId="alert-svg") {
      circle(cx=12, cy=12, r=9)
    }
  }
}
"##;
    let (_svg_plan, r_svg) = boot(with_style_svg, EmptySource);
    let svg_node = r_svg
        .kernel()
        .node_by_key(r_svg.kernel().find_by_test_id("alert-svg")[0])
        .unwrap();
    assert!(
        svg_node.style.mask.has(StyleId::TextColor),
        "with style(color=...) must propagate to <svg> for currentColor tinting"
    );

    let bad_with_style = r#"
component App {
  view {
    with style(padding=16px) {
      text("bad")
    }
  }
}
"#;
    let err = contract::compile(bad_with_style).unwrap_err();
    assert_eq!(err.id, "syntax-with-style-non-inherited", "{err}");
}

/// Property `1223.001/honest-list-grid-chrome-a11y` (D3, D4):
/// Non-virtualized `@grid` + `@empty` + `@sticky` inside one `<scroll><column>`, virtualized
/// `list` `@rows` + `@empty` + refusals, post-inlining `chrome` piercing `Use`/`When`, horizontal
/// scroll skipping, root-only `tablist` wiring, zero `data-chrome-tab-bar`, and post-inlining
/// control-flow-aware `a11y-merge=true`.
#[test]
fn llp1223_honest_list_grid_chrome_a11y() {
    // 1. Non-virtualized `@grid` + `@empty` + `@sticky` inside one `<scroll><column>`.
    let grid_src = r#"
shape Item {
  id: string
  title: string
}
component App {
  state items: Item[] = []
  action fill {
    items = [Item(id="1", title="Kettle"), Item(id="2", title="Mug")]
  }
  view {
    column(testId="root") {
      button("Load", press=fill, testId="load")
      list(flex=1, testId="catalog") {
        @header { text("Catalog Header", testId="hdr") }
        @sticky { text("Sticky Filter", testId="stk") }
        @grid(columns=2, gap=12px) {
          for item in items key=item.id {
            text(item.title, testId=`it-${item.id}`)
          }
        }
        @empty { text("No items yet", testId="emp") }
        @footer { text("Catalog Footer", testId="ftr") }
      }
    }
  }
}
"#;
    let (_plan, mut r) = boot(grid_src, EmptySource);
    assert_eq!(text_of(&r, "hdr"), "Catalog Header");
    assert_eq!(text_of(&r, "stk"), "Sticky Filter");
    assert_eq!(text_of(&r, "emp"), "No items yet");
    assert_eq!(text_of(&r, "ftr"), "Catalog Footer");
    // Verify `@sticky` lowered with `position="sticky"` inside the single `<scroll>` container.
    let stk_key = r.kernel().find_by_test_id("stk")[0];
    let stk_node = r.kernel().node_by_key(stk_key).unwrap();
    let stk_parent = r.kernel().node(stk_node.parent.unwrap()).unwrap();
    assert_eq!(
        stk_parent.style.position_type,
        PositionType::Sticky,
        "@sticky wrapper must have position=sticky"
    );
    let load_id = view_id(&r, "load");
    r.dispatch(load_id, Event::Press).unwrap();
    assert!(r.kernel().find_by_test_id("emp").is_empty());
    assert_eq!(text_of(&r, "it-1"), "Kettle");
    assert_eq!(text_of(&r, "it-2"), "Mug");

    // 2. Virtualized `list` allows `@rows` + `@empty` and refuses `@grid` / `@header`.
    let virt_ok = r#"
shape Row { id: string }
component App {
  state rows: Row[] = []
  view {
    column(flex=1) {
      list(virtualized=true, flex=1) {
        @rows {
          for row in rows key=row.id {
            text(row.id)
          }
        }
        @empty { text("Empty virtual", testId="v-empty") }
      }
    }
  }
}
"#;
    let (_p, r) = boot(virt_ok, EmptySource);
    assert_eq!(text_of(&r, "v-empty"), "Empty virtual");

    let virt_grid = r#"
shape Row { id: string }
component App {
  state rows: Row[] = [Row(id="1")]
  view {
    list(virtualized=true, flex=1) {
      @grid(columns=2) {
        for row in rows key=row.id {
          text(row.id)
        }
      }
    }
  }
}
"#;
    assert_eq!(
        contract::compile(virt_grid).unwrap_err().id,
        "lower-grid-virtualized"
    );

    let virt_hdr = r#"
shape Row { id: string }
component App {
  state rows: Row[] = [Row(id="1")]
  view {
    list(virtualized=true, flex=1) {
      @header { text("H") }
      @rows {
        for row in rows key=row.id {
          text(row.id)
        }
      }
    }
  }
}
"#;
    assert_eq!(
        contract::compile(virt_hdr).unwrap_err().id,
        "lower-virtualized-list-slot"
    );

    let grid_reachend = r#"
shape Row { id: string }
component App {
  state rows: Row[] = [Row(id="1")]
  action more { rows = rows }
  view {
    list(flex=1, reachend=more) {
      @grid(columns=2) {
        for row in rows key=row.id {
          text(row.id)
        }
      }
    }
  }
}
"#;
    assert_eq!(
        contract::compile(grid_reachend).unwrap_err().id,
        "lower-grid-reachend"
    );

    // 3. Post-inlining `chrome`: pierces `Node::When` + `Node::Use`, skips horizontal scroll via
    //    `overflow.rs`, wires visit-unique `navigationScroll`, hides ONLY root `role="tablist"`
    //    (ignoring in-route header `tablist`), and emits ZERO `data-chrome-tab-bar`.
    let chrome_src = r#"
routes nav
  home "/" HomeScreen
  product "/product" ProductRoute

component App {
  action goHome {
    nav = push(nav, path("home"))
  }
  action goProduct {
    nav = push(nav, path("product"))
  }
  view {
    column(testId="shell") {
      outlet(nav)
      row(role="tablist", testId="root-tabs") {
        button(role="tab", press=goHome, testId="tab-home") { text("Home") }
        button(role="tab", press=goProduct, testId="tab-prod") { text("Product") }
      }
    }
  }
}

component HomeScreen {
  view {
    column(testId="home-root") {
      text("Home")
    }
  }
}

component ProductRoute {
  state ready = true
  chrome {
    title = "Product Detail"
    scroll-edge = primary
    tab-bar = false
  }
  view {
    column(testId="prod-root") {
      if ready {
        ProductScreen()
      }
    }
  }
}

component ProductScreen {
  action noop { }
  view {
    column {
      header {
        row(role="tablist", testId="in-route-tabs") {
          button(role="tab", press=noop) { text("Overview") }
        }
      }
      scroll(overflow-x="auto", overflow-y="hidden", testId="horiz-chips") {
        row { text("Chip A") }
      }
      scroll(flex=1, testId="vert-body") {
        column { text("Main product body") }
      }
    }
  }
}
"#;
    let (plan, mut r) = boot(chrome_src, EmptySource);
    let encoded = plan.encode();
    assert!(
        !encoded
            .windows(b"data-chrome-tab-bar".len())
            .any(|w| w == b"data-chrome-tab-bar"),
        "Plan must never contain `data-chrome-tab-bar`"
    );
    let root_tabs_home = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("root-tabs")[0])
        .unwrap();
    assert_ne!(root_tabs_home.style.display, Display::None);

    // Navigate to Product route: root tablist hides, in-route tablist stays visible,
    // and vertical scroll (NOT horizontal chips) gets wired to `navigationScroll`.
    let tab_prod = view_id(&r, "tab-prod");
    r.dispatch(tab_prod, Event::Press).unwrap();
    let root_tabs_prod = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("root-tabs")[0])
        .unwrap();
    assert_eq!(root_tabs_prod.style.display, Display::None);
    let in_route_tabs = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("in-route-tabs")[0])
        .unwrap();
    assert_ne!(in_route_tabs.style.display, Display::None);
    let prod_root = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("prod-root")[0])
        .unwrap();
    let horiz = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("horiz-chips")[0])
        .unwrap();
    let vert = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("vert-body")[0])
        .unwrap();
    let nav_scroll = prod_root.props.str(PropId::NavigationScroll);
    let vert_id = vert.props.str(PropId::Id);
    assert!(
        nav_scroll.is_some() && nav_scroll == vert_id,
        "navigationScroll ({nav_scroll:?}) must match vertical scroll id ({vert_id:?})"
    );
    assert_ne!(
        nav_scroll,
        horiz.props.str(PropId::Id),
        "horizontal scroll must be skipped by chrome scroll-edge = primary"
    );

    // Seeded `chrome` refusals.
    let chrome_no_scroll = r#"
routes nav
  p "/" P
component App { view { outlet(nav) } }
component P {
  chrome { scroll-edge = primary }
  view {
    column {
      scroll(overflow-x="auto", overflow-y="hidden") { text("chips") }
    }
  }
}
"#;
    assert_eq!(
        contract::compile(chrome_no_scroll).unwrap_err().id,
        "lower-chrome-no-scroll"
    );

    let chrome_dynamic_display = r#"
routes nav
  p "/" P
component App {
  state shown = true
  action goP { nav = push(nav, path("p")) }
  view {
    column {
      outlet(nav)
      row(role="tablist", display=(shown ? "flex" : "none")) {
        button(role="tab", press=goP) { text("P") }
      }
    }
  }
}
component P {
  chrome { tab-bar = false }
  view { column { text("P") } }
}
"#;
    assert_eq!(
        contract::compile(chrome_dynamic_display).unwrap_err().id,
        "lower-chrome-tab-bar-conflict"
    );

    let chrome_unwired = r#"
routes nav
  p "/" P
component App { view { outlet(nav) } }
component P {
  chrome { tab-bar = false }
  view { column { text("P") } }
}
"#;
    assert_eq!(
        contract::compile(chrome_unwired).unwrap_err().id,
        "lower-chrome-tab-bar-unwired"
    );

    let chrome_non_lit = r#"
routes nav
  p "/" P
component App { view { outlet(nav) } }
component P {
  state hide = false
  chrome { tab-bar = hide }
  view { column { text("P") } }
}
"#;
    assert_eq!(
        contract::compile(chrome_non_lit).unwrap_err().id,
        "lower-chrome-tab-bar-literal"
    );

    // 4. Post-inlining control-flow-aware `a11y-merge=true` with empty-branch separator elision.
    let a11y_src = r#"
component App {
  state badge = ""
  action setBadge { badge = "Sale" }
  view {
    column {
      button(press=setBadge, a11y-merge=true, testId="card-btn") {
        PriceTag(label="Kettle")
        if badge != "" {
          text(badge, testId="badge-txt")
        }
      }
    }
  }
}
component PriceTag(label: string) {
  view { text(label) }
}
"#;
    let (_p, mut r) = boot(a11y_src, EmptySource);
    let btn_node = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("card-btn")[0])
        .unwrap();
    assert_eq!(
        btn_node.props.str(PropId::AccessibilityLabel),
        Some("Kettle"),
        "empty conditional branch must not leave a trailing `, `"
    );
    let card_btn = view_id(&r, "card-btn");
    r.dispatch(card_btn, Event::Press).unwrap();
    let btn_node2 = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("card-btn")[0])
        .unwrap();
    assert_eq!(
        btn_node2.props.str(PropId::AccessibilityLabel),
        Some("Kettle, Sale")
    );
    let badge_node = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("badge-txt")[0])
        .unwrap();
    assert_eq!(
        badge_node.props.bool(PropId::AccessibilityElementsHidden),
        Some(true),
        "merged passive text leaf must be marked aria-hidden=true"
    );

    // Seeded `a11y-merge` refusals.
    let a11y_conflict = r#"
component App {
  action go { }
  view {
    button(press=go, a11y-merge=true, aria-label="Custom") { text("A") }
  }
}
"#;
    assert_eq!(
        contract::compile(a11y_conflict).unwrap_err().id,
        "lower-a11y-merge-conflict"
    );

    let a11y_loop = r#"
shape X { id: string }
component App {
  state xs = [X(id="1")]
  action go { }
  view {
    button(press=go, a11y-merge=true) {
      for x in xs key=x.id { text(x.id) }
    }
  }
}
"#;
    assert_eq!(
        contract::compile(a11y_loop).unwrap_err().id,
        "lower-a11y-merge-dynamic-list"
    );

    let a11y_empty = r#"
component App {
  action go { }
  view {
    button(press=go, a11y-merge=true) {
      column { }
    }
  }
}
"#;
    assert_eq!(
        contract::compile(a11y_empty).unwrap_err().id,
        "lower-a11y-merge-empty"
    );
}

/// Property `1223.001/shared-let-and-no-out` (D5):
/// Loop-scoped and multi-use view `Node::Let` lowers via shared derives across all 89 handlers,
/// enforces `type-let-shadow`, and refuses retired `out` with `syntax-no-out-member`.
#[test]
fn llp1223_shared_let_and_no_out() {
    let src = r#"
shape Item {
  id: string
  name: string
}
component App {
  state items = [Item(id="a", name="Kettle"), Item(id="b", name="Mug")]
  state removed = ""
  state bannerPicked = ""
  action remove(id: string) {
    removed = id
  }
  action pickBanner(label: string) {
    bannerPicked = label
  }
  view {
    column(testId="root") {
      let banner = `Count: ${items.length}`
      text(banner, testId="banner")
      button("Pick", press=pickBanner(banner), testId="pick-banner")
      for item in items key=item.id {
        let id = item.id
        button(press=remove(id), testId=`rm-${id}`) {
          text(`${id}:${item.name}`, testId=`lbl-${id}`)
        }
      }
      text(removed, testId="removed")
      text(bannerPicked, testId="picked")
    }
  }
}
"#;
    let (_plan, mut r) = boot(src, EmptySource);
    assert_eq!(text_of(&r, "banner"), "Count: 2");
    assert_eq!(text_of(&r, "lbl-b"), "b:Mug");
    let rm_b = view_id(&r, "rm-b");
    r.dispatch(rm_b, Event::Press).unwrap();
    assert_eq!(text_of(&r, "removed"), "b");
    let pick_btn = view_id(&r, "pick-banner");
    r.dispatch(pick_btn, Event::Press).unwrap();
    assert_eq!(text_of(&r, "picked"), "Count: 2");

    // W1 seed: `let` shadowing a component state/prop/action is refused (`type-let-shadow`).
    let shadow_src = r#"
component App {
  state x = 1
  view {
    column {
      let x = 2
      text(`${x}`)
    }
  }
}
"#;
    assert_eq!(
        contract::compile(shadow_src).unwrap_err().id,
        "type-let-shadow"
    );

    // W1 seed: retired `out` member is refused loudly (`syntax-no-out-member`).
    let out_src = r#"
component Child {
  out total: number = 1
  view { text(`${total}`) }
}
component App {
  view { Child() }
}
"#;
    assert_eq!(
        contract::compile(out_src).unwrap_err().id,
        "syntax-no-out-member"
    );
}

/// Property `1223.001/hygienic-outcome-and-exhaustive-match` (D6):
/// Lexical shadowing hygiene for `Outcome` (`.ok`/`is`), route-component gated `when` lifting,
/// non-resource `is` refusal (`type-outcome-subject`), exhaustive `match` over `Outcome`,
/// tagged `enum`, and string-vocab `enum` across views/actions/expressions, and stateful child
/// component inside multi-arm view `match` preserving `Owner::Arm` identity with +0 opcodes.
#[test]
fn llp1223_hygienic_outcome_and_exhaustive_match() {
    // 1. Shadowed `r.ok` inside a `for` binder & arrow callback does NOT rewrite into resource `r`.
    let shadow_src = r#"
shape Wrap { ok: string }
api itemApi {
  url "https://items.example"
  source fetch() -> string {
    get "/item"
  }
}
component App {
  state wraps = [Wrap(ok="shadowed-local")]
  resource r = itemApi.fetch()
  derive mapped = wraps.map(r => r.ok).join(",")
  view {
    column {
      text(r.ok ?? "loading", testId="real-r")
      text(mapped, testId="mapped-r")
      for r in wraps key=r.ok {
        text(r.ok, testId="shadow-r")
      }
    }
  }
}
"#;
    let (_plan, r) = boot(shadow_src, EmptySource);
    assert_eq!(text_of(&r, "real-r"), "loading");
    assert_eq!(text_of(&r, "mapped-r"), "shadowed-local");
    assert_eq!(text_of(&r, "shadow-r"), "shadowed-local");

    // 2. Non-resource `is Ok` is refused (`type-outcome-subject`).
    let bad_is = r#"
component App {
  state x = 1
  view {
    text(x is Ok ? "y" : "n")
  }
}
"#;
    assert_eq!(
        contract::compile(bad_is).unwrap_err().id,
        "type-outcome-subject"
    );

    // 3. Exhaustive view `match` over ungated resource `Outcome` hosting a stateful child
    //    component (`Counter`) inside `case Ok(v)` (proving `Owner::Arm` slot identity),
    //    plus tagged `enum` and string-vocab `enum` `match` across views/actions/expressions.
    let match_src = r#"
enum Sort = *"featured" | "price-asc" | "price-desc"

enum Status
  Ready(label: string)
  Paused

api catalogApi {
  url "https://shop.example"
  source product() -> string {
    get "/product"
  }
}

fn sortLabel(s: Sort): string = match s {
  case "featured" => "Top"
  case "price-asc" | "price-desc" => "By Price"
}

component App {
  state sort: Sort = "featured"
  state status: Status = Status.Ready("Live")
  state log = ""
  resource prod = catalogApi.product()

  action flipSort {
    match sort {
      case "featured" {
        sort = "price-asc"
        log = "asc"
      }
      case _ {
        sort = "featured"
        log = "feat"
      }
    }
  }

  view {
    column {
      text(sortLabel(sort), testId="sort-lbl")
      text(log, testId="sort-log")
      button("Flip", press=flipSort, testId="flip")
      match status {
        case Ready(lbl) { text(lbl, testId="status-lbl") }
        case Paused { text("Paused", testId="status-lbl") }
      }
      match prod {
        case Ok(name) { Counter(title=name) }
        case Pending { text("Loading...", testId="prod-state") }
        case Failed(err) { text(err.message, testId="prod-state") }
      }
    }
  }
}

component Counter(title: string) {
  state count = 0
  action inc {
    count = count + 1
  }
  view {
    row {
      text(`${title}:${count}`, testId="counter-val")
      button("+", press=inc, testId="counter-inc")
    }
  }
}
"#;
    let (_plan, mut r) = boot(match_src, EmptySource);
    assert_eq!(text_of(&r, "sort-lbl"), "Top");
    assert_eq!(text_of(&r, "status-lbl"), "Live");
    assert_eq!(text_of(&r, "prod-state"), "Loading...");

    let reqs = r.take_requests();
    assert_eq!(reqs.len(), 1);
    r.fulfill(
        reqs[0].ticket,
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: br#""Pour-Over Kettle""#.to_vec(),
        }),
    )
    .unwrap();
    assert_eq!(text_of(&r, "counter-val"), "Pour-Over Kettle:0");

    // Increment stateful child inside `case Ok(name)` arm; then flip sibling state and verify
    // `Counter`'s arm-owned state survives intact!
    let inc_id = view_id(&r, "counter-inc");
    r.dispatch(inc_id, Event::Press).unwrap();
    assert_eq!(text_of(&r, "counter-val"), "Pour-Over Kettle:1");
    let flip_id = view_id(&r, "flip");
    r.dispatch(flip_id, Event::Press).unwrap();
    assert_eq!(text_of(&r, "sort-lbl"), "By Price");
    assert_eq!(text_of(&r, "sort-log"), "asc");
    assert_eq!(text_of(&r, "counter-val"), "Pour-Over Kettle:1");

    // 4. Route-component gated `when` resource referencing route props lifts cleanly and starts
    //    `Idle` when the gate is false, then fires when navigated to a non-empty param!
    let gated_route_src = r#"
api detailApi {
  url "https://shop.example"
  source item(id: string) -> string {
    get "/item/{id}"
  }
}
routes nav
  home "/" HomeScreen
  detail "/item/:id" DetailScreen
component App {
  action goNone { nav = push(nav, path("detail", "none")) }
  action goReal { nav = push(nav, path("detail", "42")) }
  view {
    column {
      outlet(nav)
      button("Idle", press=goNone, testId="go-idle")
      button("Real", press=goReal, testId="go-real")
    }
  }
}
component HomeScreen {
  view { text("Home", testId="home") }
}
component DetailScreen(id: string) {
  resource item = detailApi.item(id) when id != "none"
  view {
    column {
      match item {
        case Idle { text("Waiting", testId="detail-state") }
        case Pending { text("Fetching", testId="detail-state") }
        case Ok(name) { text(name, testId="detail-state") }
        case Failed(e) { text(e.message, testId="detail-state") }
      }
    }
  }
}
"#;
    let (_p, mut r) = boot(gated_route_src, EmptySource);
    let go_idle = view_id(&r, "go-idle");
    r.dispatch(go_idle, Event::Press).unwrap();
    assert_eq!(text_of(&r, "detail-state"), "Waiting");
    assert!(
        r.take_requests().is_empty(),
        "gated resource must not fire while gate is false"
    );
    let go_real = view_id(&r, "go-real");
    r.dispatch(go_real, Event::Press).unwrap();
    let reqs = r.take_requests();
    assert_eq!(reqs.len(), 1);
    r.fulfill(
        reqs[0].ticket,
        Outcome::Failed {
            kind: FailureKind::Network,
            message: "offline".into(),
        },
    )
    .unwrap();
    let detail_texts: Vec<String> = r
        .kernel()
        .find_by_test_id("detail-state")
        .into_iter()
        .filter_map(|k| {
            r.kernel()
                .node_by_key(k)?
                .props
                .str(PropId::Text)
                .map(str::to_owned)
        })
        .collect();
    assert!(
        detail_texts.iter().any(|t| t.contains("offline")),
        "expected failed detail-state with 'offline', got {detail_texts:?}"
    );

    // 5. W1 seeds: unreachable `Idle` on ungated resource, missing `Idle` on gated resource,
    //    non-exhaustive tagged enum, non-exhaustive string-vocab enum.
    let unreachable_idle = r#"
api a {
  url "https://a.example"
  source getA() -> string { get "/a" }
}
component App {
  resource r = a.getA()
  view {
    match r {
      case Ok(v) { text(v) }
      case Pending { text("p") }
      case Failed(e) { text(e.message) }
      case Idle { text("i") }
    }
  }
}
"#;
    assert_eq!(
        contract::compile(unreachable_idle).unwrap_err().id,
        "type-match-unreachable"
    );

    let missing_idle = r#"
api a {
  url "https://a.example"
  source getA() -> string { get "/a" }
}
component App {
  state ready = false
  resource r = a.getA() when ready
  view {
    match r {
      case Ok(v) { text(v) }
      case Pending { text("p") }
      case Failed(e) { text(e.message) }
    }
  }
}
"#;
    assert_eq!(
        contract::compile(missing_idle).unwrap_err().id,
        "type-match-nonexhaustive"
    );

    let missing_enum_arm = r#"
enum Mode
  A
  B
component App {
  state m: Mode = Mode.A
  view {
    match m {
      case A { text("a") }
    }
  }
}
"#;
    assert_eq!(
        contract::compile(missing_enum_arm).unwrap_err().id,
        "type-match-nonexhaustive"
    );

    let missing_vocab_arm = r#"
enum Sort = *"a" | "b"
component App {
  state s: Sort = "a"
  view {
    match s {
      case "a" { text("a") }
    }
  }
}
"#;
    assert_eq!(
        contract::compile(missing_vocab_arm).unwrap_err().id,
        "type-match-nonexhaustive"
    );
}
