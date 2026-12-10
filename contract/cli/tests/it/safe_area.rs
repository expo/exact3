//! LLP 1123 D3, D4, D9 as an app writes them: `-exact-safe-area` on a route,
//! `var(--exact-safe-area-inset-*)` in a length and `--exact-safe-area-inset-*`
//! declared on a box, through the compiler to the kernel's layout.

use crate::exact_runner::Runner;
use exact_kernel::{HostCover, Kernel, Offer};
use exact_plan::Plan;

const APP: &str = r#"routes nav
  home "/"

component App
  view
    main navigationKey=`${top(nav).id}` width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` SAFE testId="route" position="absolute" inset=0
          column margin-top="calc(-1 * var(--exact-safe-area-inset-top))" padding-top="var(--exact-safe-area-inset-top)" testId="hero"
            text "Hero" testId="hero-text"
          column --exact-safe-area-inset-top="8px" testId="own"
            column height="var(--exact-safe-area-inset-top)" testId="own-probe"
"#;

fn boot(safe: &str) -> Runner<()> {
    let source = APP.replace("SAFE", safe);
    let plan = contract::compile(&source).unwrap_or_else(|e| panic!("{e}"));
    let plan = Plan::decode(&plan.encode()).unwrap();
    Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap()
}

/// The route as a host bar covers it: 106 points of clearance at its top,
/// its local inset.
fn covered(runner: &mut Runner<()>) -> exact_kernel::ViewId {
    let kernel = runner.kernel_mut();
    let route = kernel
        .node_by_key(kernel.find_by_test_id("route")[0])
        .unwrap()
        .id;
    kernel
        .set_local_insets(route, Some([106.0, 0.0, 0.0, 0.0]))
        .unwrap();
    kernel
        .set_host_cover(route, Some(HostCover::Edges([106.0, 0.0, 0.0, 0.0])))
        .unwrap();
    kernel
        .compute_layout(1, Offer::definite(390.0, 844.0))
        .unwrap();
    route
}

fn y(runner: &Runner<()>, test_id: &str) -> (f32, f32) {
    let kernel = runner.kernel();
    let node = kernel
        .node_by_key(kernel.find_by_test_id(test_id)[0])
        .unwrap();
    let parent = node
        .parent
        .and_then(|p| kernel.node(p))
        .map_or(0.0, |p| p.frame.y);
    (node.frame.y + parent, node.frame.height)
}

#[test]
fn a_background_reaches_under_the_bar_and_a_box_reads_its_own_inset() {
    let mut runner = boot("");
    covered(&mut runner);
    assert_eq!(y(&runner, "hero").0, 0.0, "the background under the bar");
    assert_eq!(y(&runner, "hero-text").0, 106.0, "its text below it");
    assert_eq!(y(&runner, "own-probe").1, 8.0, "the box's own, declared");
}

#[test]
fn a_route_opted_out_of_its_top_starts_under_the_bar() {
    let mut runner = boot(r#"-exact-safe-area="top""#);
    covered(&mut runner);
    assert_eq!(
        y(&runner, "hero").0,
        -106.0,
        "nothing cleared: pulled above"
    );
    // The opt-out's idiom: the box pads the inset, and needs no margin
    let source = APP.replace("SAFE", r#"-exact-safe-area="top""#).replace(
        r#"margin-top="calc(-1 * var(--exact-safe-area-inset-top))" "#,
        "",
    );
    let plan = contract::compile(&source).unwrap_or_else(|e| panic!("{e}"));
    let plan = Plan::decode(&plan.encode()).unwrap();
    let mut runner =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    covered(&mut runner);
    assert_eq!(y(&runner, "hero").0, 0.0);
    assert_eq!(y(&runner, "hero-text").0, 106.0);
}

/// `auto`, the row's initial value as `contract vocab` lists it, is a
/// keyword of the row's bits like `none`: written alone or as a ternary's
/// arm, every edge is cleared, as with nothing written.
#[test]
fn auto_clears_every_edge_alone_or_as_a_ternary_arm() {
    for safe in [
        r#"-exact-safe-area="auto""#,
        r#"-exact-safe-area=(e.id == 99 ? "top" : "auto")"#,
    ] {
        let mut runner = boot(safe);
        covered(&mut runner);
        assert_eq!(
            y(&runner, "hero").0,
            0.0,
            "{safe}: the background under the bar"
        );
        assert_eq!(
            y(&runner, "hero-text").0,
            106.0,
            "{safe}: its text below it"
        );
        assert_eq!(edges(safe), COVER, "{safe}: every edge cleared");
    }
    // The probe tells each edge apart: one keyword leaves that edge alone.
    for (i, edge) in ["top", "right", "bottom", "left"].into_iter().enumerate() {
        let mut want = COVER;
        want[i] = 0.0;
        let safe = format!("-exact-safe-area=\"{edge}\"");
        assert_eq!(edges(&safe), want, "{safe}");
    }
}

/// A host cover's four edges, top right bottom left, each its own figure.
const COVER: [f32; 4] = [11.0, 13.0, 17.0, 19.0];

/// The clearance a route given `safe` lays out on each edge, top right
/// bottom left, under [`COVER`]: where a child that fills the route sits
/// inside it.
fn edges(safe: &str) -> [f32; 4] {
    let source = format!("routes nav\n  home \"/\"\n\ncomponent App\n  view\n    main navigationKey=`${{top(nav).id}}` width=\"100%\" height=\"100%\"\n      for e in stack(nav) key=e.id\n        column navigationKey=`${{e.id}}` {safe} testId=\"route\" position=\"absolute\" inset=0\n          column flex-grow=1 testId=\"fill\"\n");
    let plan = contract::compile(&source).unwrap_or_else(|e| panic!("{e}"));
    let plan = Plan::decode(&plan.encode()).unwrap();
    let mut runner =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    let kernel = runner.kernel_mut();
    let route = kernel.find_by_test_id("route")[0];
    let id = kernel.node_by_key(route).unwrap().id;
    kernel.set_local_insets(id, Some(COVER)).unwrap();
    kernel
        .set_host_cover(id, Some(HostCover::Edges(COVER)))
        .unwrap();
    kernel
        .compute_layout(1, Offer::definite(390.0, 844.0))
        .unwrap();
    let outer = kernel.node_by_key(route).unwrap().frame;
    let fill = (kernel.node_by_key(kernel.find_by_test_id("fill")[0]))
        .unwrap()
        .frame;
    [
        fill.y,
        outer.width - fill.x - fill.width,
        outer.height - fill.y - fill.height,
        fill.x,
    ]
}

/// A row of keyword bits whose keywords do not list `auto` still refuses it,
/// naming its own keywords.
#[test]
fn a_keyword_row_without_auto_refuses_it_with_its_keywords() {
    for value in [r#""auto""#, r#"(1 == 2 ? "normal" : "auto")"#] {
        let source =
            format!("component App\n  view\n    text \"1\" font-variant-numeric={value}\n");
        let e = contract::compile(&source).unwrap_err();
        assert_eq!(e.id, "lower-attr-value", "{value}: {e}");
        assert!(e.message.contains("tabular-nums"), "{value}: {}", e.message);
    }
}

#[test]
fn the_opt_out_belongs_to_a_content_owner() {
    let source = r#"component App
  view
    column -exact-safe-area="top"
      text "x"
"#;
    let error = contract::compile(source).unwrap_err().to_string();
    assert!(error.contains("navigationKey"), "{error}");
    let tab = r#"component App
  view
    column role="tabpanel" -exact-safe-area="bottom left"
      text "x"
"#;
    contract::compile(tab).unwrap_or_else(|e| panic!("{e}"));
    for bad in [r#""top top""#, r#""middle""#] {
        let source = APP.replace("SAFE", &format!("-exact-safe-area={bad}"));
        assert!(contract::compile(&source).is_err(), "{bad}");
    }
    // Another `--exact-` custom property is no design token and no host's
    let other = APP.replace("SAFE", r#"padding-left="var(--exact-gutter)""#);
    assert!(contract::compile(&other).is_err());
}
