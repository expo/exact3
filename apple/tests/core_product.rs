//! Hello on the incremental core through the Apple session, built as the tool builds a
//! product on the core (`--cfg exact_core_product`, the plan's links in
//! `EXACT_CORE_LINKS`), beside the current engine as the session constructs it for the
//! default product: the same rows, applied scene and verdicts at boot, at a press and
//! through a resize that breaks the label and back (LLP 1190 C8, C10).
#![cfg(exact_core_product)]
use exact_apple_session::Session;
use exact_core_engine::CoreEngine;
use exact_engine_api::*;
use exact_scene::Snapshot;

/// A plain measurer whose answer depends on the size and the offered width: half the size
/// a character, broken into lines at the offer.
struct Measured;
impl Platform for Measured {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let advance = size / 2.;
        let wrap = ((width / advance).floor() as usize).max(1);
        let n = text.chars().count();
        Metrics::new(
            (advance * n.min(wrap) as f32).min(width),
            size * n.max(1).div_ceil(wrap) as f32,
            size * 0.8,
        )
    }
}

fn viewport(width: f32) -> Viewport {
    Viewport {
        width,
        height: 844.,
        font: 17.,
    }
}

/// Hello's plan as the Apple tool compiles it for the product.
fn plan() -> Vec<u8> {
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello/app.contract");
    contract::compile_path_mapped(&source).unwrap().0.encode()
}

/// Take, apply and acknowledge what the engine publishes: its rows with the document
/// generation left out (each engine numbers its own) and the scene the host then holds.
fn present<E: Engine>(e: &mut E, scene: &mut Snapshot, seen: &mut Vec<String>) -> Acknowledgement {
    let revision = e.take_revision().unwrap().expect("a revision");
    let h = revision.header;
    let mut rows = serde_json::to_value(&revision).unwrap();
    rows["header"]["generation"] = 0.into();
    seen.push(rows.to_string());
    scene.apply(&revision).unwrap();
    seen.push(format!("{:?}", scene.tables()));
    let receipt = Acknowledgement::new(h.session, h.revision, h.generation);
    seen.push(format!("acknowledge {:?}", e.acknowledge(receipt)));
    receipt
}

/// What a host sees of an opened engine: the first frame, a press on the root as the host
/// shows it, a narrow offer that breaks the label, and the first offer again.
fn script<E: Engine>(e: &mut E) -> Vec<String> {
    let (mut scene, mut seen) = (Snapshot::default(), vec![e.url()]);
    let shown = present(e, &mut scene, &mut seen);
    let root = scene.tables().roots[0];
    let press = Event::Shown {
        revision: shown.revision,
        generation: scene.item(root).unwrap().node.generation,
        input: Box::new(Event::Press { node: root }),
    };
    seen.push(format!("post {:?}", e.post(press)));
    seen.push(format!("run {:?}", e.run()));
    seen.push(format!(
        "after the press {:?}",
        e.take_revision().unwrap().is_none()
    ));
    for width in [60., 390.] {
        seen.push(format!("resize {:?}", e.resize(viewport(width))));
        present(e, &mut scene, &mut seen);
    }
    seen
}

/// The script on the core, through the session a core product's host creates.
fn on_core(measure: Box<dyn Platform>) -> Vec<String> {
    let mut session = Session::boot_core(&plan(), 1, viewport(390.), measure, true).unwrap();
    script(session.engine().unwrap())
}

/// The script on the dynamic core engine for comparison against the generated-links product.
fn on_dynamic() -> Vec<String> {
    let mut dynamic =
        CoreEngine::from_plan_plain(&plan(), 1, Box::new(Measured), viewport(390.)).unwrap();
    assert_eq!(dynamic.open("/").unwrap(), "/");
    script(&mut dynamic)
}

#[test]
fn hello_on_the_core_presents_what_the_current_engine_presents() {
    let (core, dynamic) = (on_core(Box::new(Measured)), on_dynamic());
    assert_eq!(core.len(), dynamic.len());
    for (n, (core, dynamic)) in core.iter().zip(&dynamic).enumerate() {
        assert_eq!(core, dynamic, "observation {n}");
    }
    // The first frame holds the label, the press reaches no handler, and the narrow offer
    // breaks the label into another scene.
    assert!(core[2].contains("Hello world"), "{}", core[2]);
    assert_eq!(
        core[4..7],
        ["post Queued", "run Dropped", "after the press true"]
    );
    assert_ne!(core[2], core[9], "the narrow offer's scene");
}

/// A session whose first open is its host's publishes nothing until that open, and then
/// presents what a session opened at creation presents.
#[test]
fn a_session_its_host_opens_presents_the_same_after_that_one_open() {
    let mut session =
        Session::boot_core(&plan(), 1, viewport(390.), Box::new(Measured), false).unwrap();
    let engine = session.engine().unwrap();
    assert!(matches!(engine.take_revision(), Ok(None)));
    assert_eq!(engine.open("/").unwrap(), "/");
    assert_eq!(script(engine), on_core(Box::new(Measured)));
}

/// A measurer that answers twice the advance, behind the session's plain measurer.
struct Wide;
impl Platform for Wide {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        Measured.measure(text, size * 2., width)
    }
}

/// The comparison reads the frame the session's measurer gave: a core session whose
/// platform measures wider presents another first frame than the current engine's.
#[test]
fn a_session_measured_wider_presents_another_frame() {
    assert_ne!(on_core(Box::new(Wide))[1], on_dynamic()[1]);
}
