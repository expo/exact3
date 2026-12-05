//! `apps/hello`, `apps/notes`, and `apps/shop` verification on `CoreEngine` (LLP 1210.000 D1/D2).
//!
//! 1. Verifies zero regressions on `apps/hello` and `apps/notes` through `CoreEngine::new`.
//! 2. Compiles, validates, and admits the real `apps/shop/app.contract` through `exact_core_link::admit`
//!    with zero missing items.
//! 3. Boots the real `apps/shop/app.contract` through `CoreEngine::new`, delivers GraphQL catalog,
//!    collection, and product responses, verifies rendered shop views, navigates tabs and stack
//!    routes, and handles `Event::Back` cleanly.

use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{
    Acknowledgement, Answered, Engine, Event, Metrics, Question, Reply, StyledPlatform, Verdict,
    Viewport,
};
use exact_plan::Plan;
use exact_scene::Snapshot;
use exact_style_api::metrics::Column;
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

fn contains_utf8(rev: &exact_engine_api::Revision, needle: &str) -> bool {
    rev.utf8
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

fn json_reply(body: &[u8]) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.to_vec(),
    }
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
        contains_utf8(&rev, "Hello world"),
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
            json_reply(br#"[{"id":1,"title":"Core Engine Decoupled"}]"#),
        ),
        Verdict::Accepted
    );

    let second = engine
        .take_revision()
        .unwrap()
        .expect("notes publishes delivered list revision");
    snap.apply(&second).unwrap();
    assert!(
        contains_utf8(&second, "Core Engine Decoupled"),
        "notes list must render delivered title"
    );
    ack(&mut engine, &second);

    assert_eq!(engine.open("/notes/1").unwrap(), "/notes/1");
    assert_eq!(engine.post(Event::Back), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.url(), "/");
}

#[test]
fn shop_admits_with_zero_missing_items() {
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
    assert!(
        admission.missing.is_empty(),
        "apps/shop must have 0 missing admission items, got: {:?}",
        admission.missing
    );
}

#[test]
fn shop_boots_fetches_renders_and_navigates_natively_on_core_engine() {
    let plan = compile_app("../../apps/shop/app.contract");
    let mut engine = CoreEngine::new(&plan, 3, host(Column::Web))
        .expect("apps/shop boots natively on CoreEngine");
    assert_eq!(engine.open("/").unwrap(), "/");

    let mut snap = Snapshot::default();
    let first = engine
        .take_revision()
        .unwrap()
        .expect("apps/shop publishes initial loading revision");
    assert_eq!(first.header.whole, 1);
    snap.apply(&first).unwrap();
    assert!(
        contains_utf8(&first, "Alder & Spindle"),
        "initial shop frame must include brand header"
    );
    ack(&mut engine, &first);

    // Deliver the GraphQL POST HomeData catalog response through /data.
    let work = engine.take_work();
    assert_eq!(work.len(), 1, "expected initial homeRequest work item");
    assert_eq!(work[0].method, "POST");
    let home_body = br#"{
        "data": {
            "collections": {
                "nodes": [
                    {
                        "id": "gid://shop/Collection/1",
                        "handle": "ceramics",
                        "title": "Ceramics",
                        "image": {"url": "https://cdn.example/ceramics.jpg", "altText": "Ceramics"}
                    },
                    {
                        "id": "gid://shop/Collection/2",
                        "handle": "linens",
                        "title": "Linens",
                        "image": {"url": "https://cdn.example/linens.jpg", "altText": "Linens"}
                    }
                ]
            },
            "products": {
                "nodes": [
                    {
                        "id": "gid://shop/Product/1",
                        "handle": "spindle-mug",
                        "title": "Spindle Mug",
                        "featuredImage": {"url": "https://cdn.example/mug.jpg", "altText": "Mug"},
                        "priceRange": {"minVariantPrice": {"amount": "28.00", "currencyCode": "USD"}},
                        "compareAtPriceRange": {"minVariantPrice": {"amount": "34.00", "currencyCode": "USD"}}
                    },
                    {
                        "id": "gid://shop/Product/2",
                        "handle": "alder-bowl",
                        "title": "Alder Bowl",
                        "featuredImage": {"url": "https://cdn.example/bowl.jpg", "altText": "Bowl"},
                        "priceRange": {"minVariantPrice": {"amount": "44.00", "currencyCode": "USD"}},
                        "compareAtPriceRange": {"minVariantPrice": {"amount": "0.00", "currencyCode": "USD"}}
                    }
                ]
            }
        }
    }"#;
    assert_eq!(
        engine.deliver(&work[0].capability, json_reply(home_body)),
        Verdict::Accepted
    );

    let catalog = engine
        .take_revision()
        .unwrap()
        .expect("apps/shop publishes rendered catalog revision");
    snap.apply(&catalog).unwrap();
    for expected in [
        "Ceramics",
        "Linens",
        "Best sellers",
        "Spindle Mug",
        "$28.00",
        "Alder Bowl",
        "$44.00",
    ] {
        assert!(
            contains_utf8(&catalog, expected),
            "rendered catalog revision must include `{expected}`"
        );
    }
    ack(&mut engine, &catalog);

    // Navigate tabs (/search, /cart, /) via tab bar buttons and URL open.
    assert_eq!(engine.open("/search").unwrap(), "/search");
    assert_eq!(engine.url(), "/search");
    if let Some(rev) = engine.take_revision().unwrap() {
        snap.apply(&rev).unwrap();
        assert!(contains_utf8(&rev, "Search products by name."));
        ack(&mut engine, &rev);
    }

    // Typing into the search input arms the 300 ms gated/keyed debounce timer; advancing
    // the clock fires `commitQuery` and issues the GraphQL `searchRequest`.
    let Answered::Node(Some(search_input)) = engine
        .sync(Question::Find {
            test_id: "search-input".into(),
        })
        .unwrap()
    else {
        panic!("expected mounted search-input field");
    };
    assert_eq!(
        engine.post(Event::Text {
            node: search_input,
            text: "mug".into(),
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    if let Some(rev) = engine.take_revision().unwrap() {
        snap.apply(&rev).unwrap();
        ack(&mut engine, &rev);
    }
    assert!(
        engine.take_work().is_empty(),
        "debounce timer must wait 300 ms before issuing searchRequest"
    );
    assert_eq!(
        engine.post(Event::Clock { by_ms: Some(300.0) }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let search_work = engine.take_work();
    assert_eq!(
        search_work.len(),
        1,
        "300 ms clock advance must fire debounce timer and issue searchRequest"
    );
    assert_eq!(search_work[0].method, "POST");
    if let Some(rev) = engine.take_revision().unwrap() {
        snap.apply(&rev).unwrap();
        ack(&mut engine, &rev);
    }

    assert_eq!(engine.open("/cart").unwrap(), "/cart");
    assert_eq!(engine.url(), "/cart");
    if let Some(rev) = engine.take_revision().unwrap() {
        snap.apply(&rev).unwrap();
        assert!(contains_utf8(&rev, "Your cart is empty"));
        ack(&mut engine, &rev);
    }

    assert_eq!(engine.open("/").unwrap(), "/");
    assert_eq!(engine.url(), "/");
    if let Some(rev) = engine.take_revision().unwrap() {
        snap.apply(&rev).unwrap();
        ack(&mut engine, &rev);
    }

    // Push collection route via chip press and deliver CollectionData.
    let Answered::Node(Some(chip)) = engine
        .sync(Question::Find {
            test_id: "collection-chip-0".into(),
        })
        .unwrap()
    else {
        panic!("expected mounted collection-chip-0 button");
    };
    assert_eq!(engine.post(Event::Press { node: chip }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.url(), "/collection/ceramics");
    if let Some(rev) = engine.take_revision().unwrap() {
        snap.apply(&rev).unwrap();
        ack(&mut engine, &rev);
    }

    let coll_work = engine.take_work();
    assert_eq!(coll_work.len(), 1, "expected collectionRequest work item");
    let coll_body = br#"{
        "data": {
            "collection": {
                "id": "gid://shop/Collection/1",
                "title": "Ceramics",
                "description": "Wheel-thrown stoneware.",
                "products": {
                    "nodes": [
                        {
                            "id": "gid://shop/Product/1",
                            "handle": "spindle-mug",
                            "title": "Spindle Mug",
                            "featuredImage": {"url": "https://cdn.example/mug.jpg", "altText": "Mug"},
                            "priceRange": {"minVariantPrice": {"amount": "28.00", "currencyCode": "USD"}},
                            "compareAtPriceRange": {"minVariantPrice": {"amount": "0.00", "currencyCode": "USD"}}
                        }
                    ],
                    "pageInfo": {"hasNextPage": false, "endCursor": null}
                }
            }
        }
    }"#;
    assert_eq!(
        engine.deliver(&coll_work[0].capability, json_reply(coll_body)),
        Verdict::Accepted
    );
    let coll_rev = engine
        .take_revision()
        .unwrap()
        .expect("apps/shop publishes delivered collection revision");
    snap.apply(&coll_rev).unwrap();
    assert!(contains_utf8(&coll_rev, "Wheel-thrown stoneware."));
    ack(&mut engine, &coll_rev);

    // Push product route and deliver ProductData.
    assert_eq!(
        engine.open("/product/spindle-mug").unwrap(),
        "/product/spindle-mug"
    );
    if let Some(rev) = engine.take_revision().unwrap() {
        snap.apply(&rev).unwrap();
        ack(&mut engine, &rev);
    }
    let prod_work = engine.take_work();
    assert_eq!(prod_work.len(), 1, "expected productRequest work item");
    let prod_body = br#"{
        "data": {
            "product": {
                "id": "gid://shop/Product/1",
                "handle": "spindle-mug",
                "title": "Spindle Mug",
                "description": "Hand-glazed morning mug.",
                "images": {"nodes": [{"url": "https://cdn.example/mug.jpg", "altText": "Mug"}]},
                "options": [{"name": "Glaze", "optionValues": [{"name": "Oat"}, {"name": "Slate"}]}],
                "variants": {
                    "nodes": [
                        {
                            "id": "gid://shop/Variant/1",
                            "title": "Oat",
                            "availableForSale": true,
                            "selectedOptions": [{"name": "Glaze", "value": "Oat"}],
                            "price": {"amount": "28.00", "currencyCode": "USD"},
                            "compareAtPrice": null
                        }
                    ]
                }
            },
            "productRecommendations": []
        }
    }"#;
    assert_eq!(
        engine.deliver(&prod_work[0].capability, json_reply(prod_body)),
        Verdict::Accepted
    );
    let prod_rev = engine
        .take_revision()
        .unwrap()
        .expect("apps/shop publishes delivered product revision");
    snap.apply(&prod_rev).unwrap();
    for expected in ["Hand-glazed morning mug.", "Oat", "Slate", "Add to cart"] {
        assert!(
            contains_utf8(&prod_rev, expected),
            "rendered product revision must include `{expected}`"
        );
    }
    ack(&mut engine, &prod_rev);

    // Back unwinds product -> collection -> home cleanly.
    assert_eq!(engine.post(Event::Back), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.url(), "/collection/ceramics");
    if let Some(rev) = engine.take_revision().unwrap() {
        snap.apply(&rev).unwrap();
        ack(&mut engine, &rev);
    }

    assert_eq!(engine.post(Event::Back), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.url(), "/");
}
