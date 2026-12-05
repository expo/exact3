//! Integration verification for `exact-text` UAX #14/#9 Android shaping and
//! `apps/hello`, `apps/notes`, and `apps/shop` plans on `engine/core`
//! (LLP 1210.000 D4 Step 1 + LLP 1186 Q6).
//! Physical Android device execution is pending USB hardware.
use exact_android_session::{
    app_create, app_destroy, measure_android_text, session_acknowledge, session_create,
    session_drain, session_revision, AndroidStyledPlatform, Links,
};
use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::StyleColumn;
use exact_engine_api::{Acknowledgement, Engine, Event, Reply, Verdict, Viewport};
use exact_scene::{Array, Snapshot, Text};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

fn compile_app(rel: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    contract::compile_path(&path).unwrap().encode()
}

fn material_host() -> HostInputs {
    HostInputs {
        viewport: Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        platform: Box::new(AndroidStyledPlatform::deterministic()),
        column: StyleColumn::Material,
    }
}

#[test]
fn android_text_shaping_honors_uax14_line_breaks_and_uax9_bidi() {
    // Forced line break splits into two lines even with infinite width.
    let forced = measure_android_text("Hello\nWorld", 16.0, f32::INFINITY, 0);
    assert_eq!(forced.height, 32.0);
    assert_eq!(forced.width, 40.0);

    // Non-breaking space (U+00A0) keeps two tokens together at min-content.
    let nbsp = measure_android_text("Hi\u{00A0}There", 16.0, 0.0, 0);
    let spaced = measure_android_text("Hi There", 16.0, 0.0, 0);
    assert!(
        nbsp.width > spaced.width,
        "NBSP must not create a UAX #14 break: nbsp={nbsp:?} spaced={spaced:?}"
    );

    // Definite width wraps at UAX #14 space boundary.
    let wrapped = measure_android_text("Hello Android World", 16.0, 80.0, 0);
    assert!(wrapped.width <= 80.0);
    assert!(wrapped.height >= 32.0);

    // Mixed LTR + RTL (Arabic/Hebrew) resolves deterministically through UAX #9.
    let bidi_ltr = measure_android_text(
        "Order \u{0645}\u{0631}\u{062d}\u{0628}\u{0627} 42",
        16.0,
        120.0,
        0,
    );
    let bidi_rtl = measure_android_text(
        "Order \u{0645}\u{0631}\u{062d}\u{0628}\u{0627} 42",
        16.0,
        120.0,
        1,
    );
    assert!(bidi_ltr.width > 0.0 && bidi_ltr.height >= 16.0);
    assert_eq!(bidi_ltr.height, bidi_rtl.height);
}

#[test]
fn hello_app_boots_and_presents_on_engine_core_for_android() {
    let bytes = compile_app("../../apps/hello/app.contract");
    let app = app_create(&bytes, "files".into(), "cache".into()).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut session = session_create(
        &app,
        Links::CORE,
        101,
        780.0,
        1688.0,
        2.0,
        1.15, // Off-1/64-grid Android system fontScale snaps cleanly to 1/64 pt.
        [0; 24],
        move || {
            let _ = tx.send(());
        },
    )
    .unwrap();
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let loan = session_drain(&mut session)
        .unwrap()
        .revision
        .unwrap()
        .unwrap();
    let view = session_revision(&session, loan.ticket).unwrap();
    let utf8 = unsafe {
        std::slice::from_raw_parts(
            view.array(Array::Utf8).address,
            view.array(Array::Utf8).byte_len,
        )
    };
    let texts = unsafe {
        let range = view.array(Array::Texts);
        std::slice::from_raw_parts(
            range.address.cast::<Text>(),
            range.byte_len / size_of::<Text>(),
        )
    };
    assert_eq!(texts.len(), 1);
    let start = texts[0].text_offset as usize;
    let end = start + texts[0].text_count as usize;
    assert_eq!(&utf8[start..end], b"Hello world");
    session_acknowledge(
        &mut session,
        loan.ticket,
        loan.header.revision,
        loan.header.generation,
        10,
        true,
    )
    .unwrap();
    app_destroy(app);
}

#[test]
fn notes_app_boots_loads_list_and_navigates_on_engine_core_material() {
    let bytes = compile_app("../../apps/notes/app.contract");
    let app = app_create(&bytes, "files".into(), "cache".into()).unwrap();
    let mut engine = CoreEngine::new(app.plan(), 202, material_host()).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");

    let mut snap = Snapshot::default();
    let first = engine
        .take_revision()
        .unwrap()
        .expect("initial notes revision");
    assert_eq!(first.header.whole, 1);
    snap.apply(&first).unwrap();
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            first.header.session,
            first.header.revision,
            first.header.generation
        )),
        Verdict::Accepted
    );

    let work = engine.take_work();
    assert_eq!(work.len(), 1, "notes boot should issue allNotes request");
    assert!(work[0].url.ends_with("/notes"));
    let reply = Reply::Response {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: br#"[{"id":1,"title":"Android Core Cutover"}]"#.to_vec(),
    };
    assert_eq!(
        engine.deliver(&work[0].capability, reply),
        Verdict::Accepted
    );

    let updated = engine
        .take_revision()
        .unwrap()
        .expect("revision after allNotes reply");
    snap.apply(&updated).unwrap();
    assert!(
        updated
            .utf8
            .windows(b"Android Core Cutover".len())
            .any(|w| w == b"Android Core Cutover"),
        "notes list should render delivered title"
    );
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            updated.header.session,
            updated.header.revision,
            updated.header.generation
        )),
        Verdict::Accepted
    );

    // Navigate to /notes/1 and back to /.
    assert_eq!(engine.open("/notes/1").unwrap(), "/notes/1");
    assert_eq!(engine.post(Event::Back), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.url(), "/");
    app_destroy(app);
}

#[test]
fn shop_app_boots_loads_catalog_and_navigates_on_engine_core_material() {
    let bytes = compile_app("../../apps/shop/app.contract");
    let app = app_create(&bytes, "files".into(), "cache".into()).unwrap();
    assert!(app.plan().router.is_some());
    assert!(!app.plan().nodes.is_empty());

    let mut engine = CoreEngine::new(app.plan(), 303, material_host())
        .expect("apps/shop must boot on CoreEngine Material host");
    assert_eq!(engine.open("/").unwrap(), "/");

    let mut snap = Snapshot::default();
    let first = engine
        .take_revision()
        .unwrap()
        .expect("initial shop revision");
    assert_eq!(first.header.whole, 1);
    snap.apply(&first).unwrap();
    assert!(
        first
            .utf8
            .windows(b"Alder & Spindle".len())
            .any(|w| w == b"Alder & Spindle"),
        "initial shop revision must include brand title"
    );
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            first.header.session,
            first.header.revision,
            first.header.generation
        )),
        Verdict::Accepted
    );

    let work = engine.take_work();
    assert_eq!(work.len(), 1, "shop boot should issue homeRequest");
    assert_eq!(work[0].method, "POST");
    let reply = Reply::Response {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: br#"{
            "data": {
                "collections": {
                    "nodes": [{
                        "id": "gid://shop/Collection/1",
                        "handle": "ceramics",
                        "title": "Ceramics",
                        "image": {"url": "https://cdn.example/ceramics.jpg", "altText": null}
                    }]
                },
                "products": {
                    "nodes": [{
                        "id": "gid://shop/Product/1",
                        "handle": "spindle-mug",
                        "title": "Spindle Mug",
                        "featuredImage": {"url": "https://cdn.example/mug.jpg", "altText": null},
                        "priceRange": {"minVariantPrice": {"amount": "28.00", "currencyCode": "USD"}},
                        "compareAtPriceRange": {"minVariantPrice": {"amount": "0.00", "currencyCode": "USD"}}
                    }]
                }
            }
        }"#
        .to_vec(),
    };
    assert_eq!(
        engine.deliver(&work[0].capability, reply),
        Verdict::Accepted
    );

    let catalog = engine
        .take_revision()
        .unwrap()
        .expect("revision after homeRequest reply");
    snap.apply(&catalog).unwrap();
    assert!(
        catalog
            .utf8
            .windows(b"Spindle Mug".len())
            .any(|w| w == b"Spindle Mug"),
        "shop catalog should render delivered product"
    );
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            catalog.header.session,
            catalog.header.revision,
            catalog.header.generation
        )),
        Verdict::Accepted
    );

    assert_eq!(engine.open("/cart").unwrap(), "/cart");
    assert_eq!(engine.url(), "/cart");
    assert_eq!(engine.open("/").unwrap(), "/");
    assert_eq!(engine.url(), "/");
    app_destroy(app);
}
