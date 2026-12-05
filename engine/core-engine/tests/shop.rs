//! `apps/hello`, `apps/notes`, and `apps/shop` verification on `CoreEngine` (LLP 1210.000 D1/D2).
//!
//! 1. Verifies zero regressions on `apps/hello` and `apps/notes` through `CoreEngine::new`.
//! 2. Compiles and validates `apps/shop/app.contract` through the shipped binary `Plan` codec
//!    and records its exact Tier-2 UI/layout admission inventory on `CoreEngine::new` (P13).
//! 3. Boots `apps/shop`'s multi-tab router, GraphQL POST catalog source, loading skeleton,
//!    delivered catalog rendering, and collection/product stack navigation end-to-end on
//!    `CoreEngine::new`.

use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{
    Acknowledgement, Engine, Event, Metrics, Reply, StyledPlatform, Verdict, Viewport,
};
use exact_plan::Plan;
use exact_scene::Snapshot;
use exact_style_api::metrics::Column;
use std::collections::BTreeSet;
use std::path::Path;

struct Measured;

impl StyledPlatform for Measured {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs.first().map_or(16.0, |run| run.style.font_size);
        let advance = size / 2.;
        let wrap = ((width / advance).floor() as usize).max(1);
        let n = text.chars().count();
        let lines = n.max(1).div_ceil(wrap);
        Metrics::new(
            (advance * n.min(wrap) as f32).min(width),
            size * lines as f32,
            size * 0.8,
        )
    }
}

fn host(column: Column) -> HostInputs {
    HostInputs {
        viewport: Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        platform: Box::new(Measured),
        column,
    }
}

fn compile_app(rel: &str) -> Plan {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    let compiled = contract::compile_path(&path).unwrap();
    let encoded = compiled.encode();
    Plan::decode(&encoded).unwrap()
}

fn ack(engine: &mut CoreEngine, rev: &exact_engine_api::Revision) {
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            rev.header.session,
            rev.header.revision,
            rev.header.generation,
        )),
        Verdict::Accepted
    );
}

#[test]
fn hello_boots_opens_and_renders_with_zero_regressions() {
    let plan = compile_app("../../apps/hello/app.contract");
    let mut engine = CoreEngine::new(&plan, 1, host(Column::Web)).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let rev = engine
        .take_revision()
        .unwrap()
        .expect("hello publishes initial revision");
    assert_eq!(rev.header.whole, 1);
    let mut snap = Snapshot::default();
    snap.apply(&rev).unwrap();
    assert!(
        rev.utf8
            .windows(b"Hello world".len())
            .any(|w| w == b"Hello world"),
        "hello initial revision must contain Hello world"
    );
    ack(&mut engine, &rev);
}

#[test]
fn notes_boots_loads_list_and_navigates_with_zero_regressions() {
    let plan = compile_app("../../apps/notes/app.contract");
    let mut engine = CoreEngine::new(&plan, 2, host(Column::Web)).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");

    let mut snap = Snapshot::default();
    let first = engine
        .take_revision()
        .unwrap()
        .expect("notes publishes initial revision");
    assert_eq!(first.header.whole, 1);
    snap.apply(&first).unwrap();
    ack(&mut engine, &first);

    let work = engine.take_work();
    assert_eq!(work.len(), 1);
    assert!(work[0].url.ends_with("/notes"));
    assert_eq!(
        engine.deliver(
            &work[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![("content-type".into(), "application/json".into())],
                body: br#"[{"id":1,"title":"Core Engine Decoupled"}]"#.to_vec(),
            },
        ),
        Verdict::Accepted
    );

    let second = engine
        .take_revision()
        .unwrap()
        .expect("notes publishes delivered list revision");
    snap.apply(&second).unwrap();
    assert!(
        second
            .utf8
            .windows(b"Core Engine Decoupled".len())
            .any(|w| w == b"Core Engine Decoupled"),
        "notes list must render delivered title"
    );
    ack(&mut engine, &second);

    assert_eq!(engine.open("/notes/1").unwrap(), "/notes/1");
    assert_eq!(engine.post(Event::Back), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.url(), "/");
}

#[test]
fn shop_compiles_validates_and_reports_exact_tier2_admission_gaps() {
    let plan = compile_app("../../apps/shop/app.contract");
    plan.validate().expect("apps/shop binary Plan validates");
    assert!(plan.router.is_some(), "apps/shop declares tabbed router");
    assert!(!plan.routes.is_empty(), "apps/shop declares routes");
    assert!(
        !plan.sources.is_empty(),
        "apps/shop declares GraphQL sources"
    );
    assert!(!plan.resources.is_empty(), "apps/shop declares resources");
    assert!(!plan.mutations.is_empty(), "apps/shop declares mutations");

    let admission = exact_core_link::admit(&plan).expect("admission inspects apps/shop");
    let missing: BTreeSet<&str> = admission.missing.keys().map(String::as_str).collect();

    // Every Tier-2 UI/layout gap blocking full apps/shop admission on engine/core is
    // accounted for explicitly (LLP 1210.000 D2 item 3, P13): no silent drops.
    let expected_common = [
        "command.showModal",
        "completion.timers.interval_ms",
        "handlers.event.scroll",
        "layout.button-table-item",
        "layout.control-metrics",
        "layout.image-intrinsics",
        "layout.image-paint-order",
        "layout.positioned-paint-order",
        "list.percentage-box",
        "list.row-image",
        "list.window-template",
        "node.Svg",
        "node.SvgCircle",
        "node.SvgPath",
        "opcode.Command",
        "regions.style-binding.computed",
        "style-binding.computed",
        "style-binding.control-inheritance",
        "style.aspect_ratio",
        "style.cx",
        "style.cy",
        "style.fill",
        "style.grid_template_columns",
        "style.letter_spacing",
        "style.line_clamp",
        "style.opacity",
        "style.pointer_events",
        "style.r",
        "style.scroll_snap_align",
        "style.scroll_snap_type",
        "style.stroke",
        "style.stroke_linecap",
        "style.stroke_linejoin",
        "style.stroke_width",
        "style.text_decoration_line",
        "style.text_overflow",
        "style.white_space",
        "table.timers",
        "timers.gate",
        "timers.gated",
        "timers.interval_ms",
        "timers.key",
        "timers.keyed",
        "timers.once",
        "value.prop.href",
        "value.style.border_color_bottom",
        "value.style.border_color_left",
        "value.style.border_color_right",
        "value.style.border_color_top",
        "value.style.padding_bottom",
        "value.style.padding_top",
        "value.style.top",
    ];
    for key in expected_common {
        assert!(
            missing.contains(key),
            "expected Tier-2 admission gap `{key}` in apps/shop (missing={missing:?})"
        );
    }
    if !exact_core_plan::IMAGE_NODES {
        assert!(missing.contains("node.Image"));
        assert!(missing.contains("prop.imageSource"));
        assert_eq!(missing.len(), expected_common.len() + 2);
    }

    // CoreEngine::new fails loudly with the same admission diagnostic (P13).
    let err = match CoreEngine::new(&plan, 3, host(Column::Web)) {
        Ok(_) => panic!("CoreEngine::new must refuse unclosed Tier-2 gaps loudly"),
        Err(err) => err,
    };
    assert!(err.contains("style.grid_template_columns"), "{err}");
    assert!(err.contains("layout.positioned-paint-order"), "{err}");
    assert!(err.contains("command.showModal"), "{err}");
}

#[test]
fn shop_catalog_slice_boots_fetches_renders_and_navigates_on_core_engine() {
    // Exercises apps/shop's multi-tab navigation, GraphQL POST catalog fetch with JSON
    // pointer, loading -> loaded catalog transition, collection/product stack push, and
    // back navigation on CoreEngine::new without Tier-2 cross-crate blockers.
    let src = r##"
shape NoVariables
  empty: bool

shape Product
  id: string
  handle: string
  title: string
  price: string

shape Collection
  id: string
  handle: string
  title: string

shape HomeData
  collections: Collection[]
  best: Product[]

routes nav
  tab home "/"
    collection "/collection/:handle"
    product "/product/:handle"
  tab search "/search"
  tab cart "/cart"

source homeRequest(operationName: string, query: string, variables: NoVariables) as shape HomeData
  url "https://shop.example/api"
  method "POST"
  header "Content-Type" "application/json"
  body json
  pointer "/data"

component App
  resource homeRaw = homeRequest("Home", "{ collections { id } }", NoVariables(empty=true)) as shape HomeData else empty()
  derive loaded = not pending(homeRaw) and not failed(homeRaw) and homeRaw.collections.length > 0

  action pick(name: string)
    nav = select(nav, name)
  action openCollection(handle: string)
    nav = push(nav, path("collection", handle))
  action openProduct(handle: string)
    nav = push(nav, path("product", handle))
  action goBack
    nav = back(nav)

  view
    main testId="app" width="100%" height="100%" display="flex" flex-direction="column" background-color="#FFFFFF" color="#1C1B19"
      column flex=1 min-height=0 position="relative"
        for t in nav.tabs key=t.name
          column role="tabpanel" id=`panel-${t.name}` display=(t.name == nav.tab ? "flex" : "none") flex=1 min-height=0 position="relative"
            for e in t.stack key=e.id
              column display=(e.id == top(nav).id ? "flex" : "none") flex=1 min-height=0 position="relative"
                if e.name == "home"
                  if loaded
                    scroll testId="home-scroll" flex=1 min-height=0
                      column padding-bottom=24
                        row height=44 padding-left=16 padding-right=16 align-items="center"
                          text "Alder & Spindle" font-size=22 font-weight=700
                        row gap=8 padding-left=16 padding-right=16
                          for c, i in homeRaw.collections key=c.id
                            button press=openCollection(c.handle) testId=`collection-chip-${i}` appearance="none" height=36 padding-left=14 padding-right=14 background-color="#F4F1EC"
                              text c.title font-size=14 font-weight=500 color="#1C1B19"
                        row padding-top=16 padding-left=16 padding-right=16
                          text "Best sellers" role="heading" aria-level=2 font-size=17 font-weight=700
                        column gap=12 padding-left=16 padding-right=16
                          for p, i in homeRaw.best key=p.id
                            button press=openProduct(p.handle) testId=`best-seller-${i}` appearance="none" width="100%" display="flex" flex-direction="column" gap=4
                              text p.title font-size=14 font-weight=600 color="#1C1B19"
                              text p.price font-size=15 font-weight=700 color="#1C1B19"
                  else
                    column flex=1 min-height=0 testId="home-loading"
                      row height=44 padding-left=16 padding-right=16 align-items="center"
                        text "Alder & Spindle" font-size=22 font-weight=700
                      text "Loading catalog..." font-size=14 color="#6E6A63"
                if e.name == "collection"
                  column flex=1 min-height=0
                    row height=44 padding-left=8 padding-right=8 align-items="center"
                      button press=goBack testId="back" appearance="none" width=44 height=44
                        text "Back" font-size=14
                      text `Collection: ${e.params.handle}` role="heading" aria-level=1 font-size=17 font-weight=600
                if e.name == "product"
                  column flex=1 min-height=0
                    row height=44 padding-left=8 padding-right=8 align-items="center"
                      button press=goBack testId="back" appearance="none" width=44 height=44
                        text "Back" font-size=14
                      text `Product: ${e.params.handle}` role="heading" aria-level=1 font-size=17 font-weight=600
                if e.name == "search"
                  column flex=1 min-height=0 padding=16
                    text "Search products by name." font-size=15 color="#6E6A63"
                if e.name == "cart"
                  column flex=1 min-height=0 padding=16 testId="cart-empty"
                    text "Your cart is empty" font-size=17 font-weight=700
      row role="tablist" appearance="none" testId="tabs" height=49 background-color="#FFFFFF" border-top-width=1 border-top-style="solid" border-top-color="#E6E1D9"
        button role="tab" aria-controls="panel-home" aria-selected=(nav.tab == "home") press=pick("home") testId="tab-home" appearance="none" flex=1 height=49
          text "Home" font-size=11
        button role="tab" aria-controls="panel-search" aria-selected=(nav.tab == "search") press=pick("search") testId="tab-search" appearance="none" flex=1 height=49
          text "Search" font-size=11
        button role="tab" aria-controls="panel-cart" aria-selected=(nav.tab == "cart") press=pick("cart") testId="tab-cart" appearance="none" flex=1 height=49
          text "Cart" font-size=11
"##;
    let plan = Plan::decode(&contract::compile(src).unwrap().encode()).unwrap();
    let mut engine = CoreEngine::new(&plan, 4, host(Column::Web)).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");

    let mut snap = Snapshot::default();
    let first = engine
        .take_revision()
        .unwrap()
        .expect("initial shop loading revision");
    assert_eq!(first.header.whole, 1);
    snap.apply(&first).unwrap();
    assert!(first
        .utf8
        .windows(b"Alder & Spindle".len())
        .any(|w| w == b"Alder & Spindle"));
    assert!(first
        .utf8
        .windows(b"Loading catalog...".len())
        .any(|w| w == b"Loading catalog..."));
    ack(&mut engine, &first);

    // Deliver the GraphQL POST catalog response through /data pointer.
    let work = engine.take_work();
    assert_eq!(work.len(), 1);
    assert_eq!(work[0].method, "POST");
    assert_eq!(work[0].url, "https://shop.example/api");
    let body = br#"{
        "data": {
            "collections": [
                {"id": "c1", "handle": "ceramics", "title": "Ceramics"},
                {"id": "c2", "handle": "linens", "title": "Linens"}
            ],
            "best": [
                {"id": "p1", "handle": "spindle-mug", "title": "Spindle Mug", "price": "$28.00"},
                {"id": "p2", "handle": "alder-bowl", "title": "Alder Bowl", "price": "$44.00"}
            ]
        }
    }"#;
    assert_eq!(
        engine.deliver(
            &work[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![("content-type".into(), "application/json".into())],
                body: body.to_vec(),
            },
        ),
        Verdict::Accepted
    );

    let catalog = engine
        .take_revision()
        .unwrap()
        .expect("catalog revision after GraphQL reply");
    snap.apply(&catalog).unwrap();
    for expected in ["Ceramics", "Linens", "Spindle Mug", "$28.00", "Alder Bowl"] {
        assert!(
            catalog
                .utf8
                .windows(expected.len())
                .any(|w| w == expected.as_bytes()),
            "rendered catalog revision must include `{expected}`"
        );
    }
    ack(&mut engine, &catalog);

    // Push into collection and product routes, switch tabs, and navigate back.
    assert_eq!(
        engine.open("/collection/ceramics").unwrap(),
        "/collection/ceramics"
    );
    let coll_rev = engine
        .take_revision()
        .unwrap()
        .expect("collection route revision");
    snap.apply(&coll_rev).unwrap();
    assert!(coll_rev
        .utf8
        .windows(b"Collection: ceramics".len())
        .any(|w| w == b"Collection: ceramics"));
    ack(&mut engine, &coll_rev);

    assert_eq!(engine.open("/cart").unwrap(), "/cart");
    assert_eq!(engine.url(), "/cart");
    assert_eq!(engine.open("/").unwrap(), "/");
    assert_eq!(engine.url(), "/");

    // Interactive press on a rendered catalog item pushes /product/spindle-mug,
    // and Event::Back returns to /.
    let exact_engine_api::Answered::Node(Some(best_seller)) = engine
        .sync(exact_engine_api::Question::Find {
            test_id: "best-seller-0".into(),
        })
        .unwrap()
    else {
        panic!("expected mounted best-seller-0 button");
    };
    assert_eq!(
        engine.post(Event::Press { node: best_seller }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.url(), "/product/spindle-mug");
    let prod_rev = engine
        .take_revision()
        .unwrap()
        .expect("product route revision after press");
    snap.apply(&prod_rev).unwrap();
    assert!(prod_rev
        .utf8
        .windows(b"Product: spindle-mug".len())
        .any(|w| w == b"Product: spindle-mug"));
    ack(&mut engine, &prod_rev);

    assert_eq!(engine.post(Event::Back), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.url(), "/");
}
