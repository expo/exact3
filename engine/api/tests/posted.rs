#[path = "completions/image_scene.rs"]
mod image_scene;

use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::StyleColumn;
use exact_engine_api::*;
use exact_scene::text::{AxisOffer, Measurement, StyledPlatform};
use image_scene::Imaged;

struct Fixed;

impl StyledPlatform for Fixed {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let size = request.runs.first().map_or(16., |r| r.style.font_size);
        let width = match request.width {
            AxisOffer::Definite(w) => size.min(w),
            AxisOffer::MinContent | AxisOffer::MaxContent => size,
        };
        Metrics {
            width,
            height: size,
            baseline: size,
        }
    }
}

fn core_for(source: &str, clock: bool, shown: bool) -> CoreEngine {
    let plan = contract::compile(source).unwrap();
    let host = HostInputs {
        viewport: DEFAULT_VIEWPORT,
        platform: Box::new(Fixed),
        column: StyleColumn::Web,
    };
    let mut engine = CoreEngine::product(
        plan,
        7,
        host,
        exact_core_link::dynamic_images(StyleColumn::Web),
    )
    .unwrap();
    engine.set_captured_mode(clock, shown);
    engine
}

const APP: &str = r#"component App
  state count = 0
  action add
    count = count + 1
  view
    column
      button "Add" press=add testId="add"
"#;

#[test]
fn compact_arrival_records_keep_the_scalar_and_observed_wire_forms() {
    assert_eq!(std::mem::size_of::<Option<Arrival>>(), 16);
    for ms in [0., -0., f64::MAX] {
        let ingress = Arrival::try_from(ms).unwrap();
        let observed = ingress.with_observation(ms).unwrap();
        for (arrival, sample) in [(ingress, None), (observed, Some(ms))] {
            let json = serde_json::to_string(&arrival).unwrap();
            assert_eq!(json.starts_with('{'), sample.is_some());
            let decoded: Arrival = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, arrival);
            assert_eq!(decoded.ms().to_bits(), ms.to_bits());
            assert_eq!(
                decoded.observed_ms().map(f64::to_bits),
                sample.map(f64::to_bits)
            );
        }
    }
    assert_eq!(
        Arrival::try_from(0.).unwrap(),
        Arrival::try_from(-0.).unwrap()
    );
    assert!(Arrival::try_from(0.)
        .unwrap()
        .with_observation(f64::NAN)
        .is_err());
}

fn presented<E: Engine>(engine: &mut E) -> (u64, u32, Node) {
    engine.open("/").unwrap();
    let revision = engine.take_revision().unwrap().unwrap();
    let header = revision.header;
    let mut snapshot = exact_scene::Snapshot::default();
    snapshot.apply(&revision).unwrap();
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            header.session,
            header.revision,
            header.generation
        )),
        Verdict::Accepted
    );
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "add".into(),
        })
        .unwrap()
    else {
        panic!("the button is mounted");
    };
    (
        header.revision,
        snapshot.item(node).unwrap().node.generation,
        node,
    )
}

fn check<E: Engine + ShownInputs>(
    engine: &mut E,
    core: impl Fn(&mut E) -> &mut CoreEngine,
    timed: bool,
    present: impl FnOnce(&mut E) -> (u64, u32, Node),
) {
    let (revision, generation, node) = present(engine);
    let shown = engine.shown_identity();
    let press = Event::Press { node };
    let expected = queue_pair(engine, &core, shown, (revision, generation), &press, timed);
    carry(core(engine));
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.run(), Verdict::Idle);
    check_turns(engine, Some((revision, generation)), &press, expected);
}

fn queue_pair<E: Engine + ShownInputs>(
    engine: &mut E,
    core: impl Fn(&mut E) -> &mut CoreEngine,
    shown: ShownIdentity,
    (revision, generation): (u64, u32),
    press: &Event,
    timed: bool,
) -> [Option<f64>; 2] {
    if timed {
        let engine = core(engine);
        assert_eq!(
            engine.post_shown_at(shown, revision, generation, press.clone(), 3.),
            Verdict::Queued
        );
        assert_eq!(engine.post_at(press.clone(), 4.), Verdict::Queued);
        [Some(3.), Some(4.)]
    } else {
        assert_eq!(
            engine.post_shown(shown, revision, generation, press.clone()),
            Verdict::Queued
        );
        assert_eq!(engine.post(press.clone()), Verdict::Queued);
        assert_eq!(core(engine).post_at(press.clone(), 4.), Verdict::AppRefused);
        [None, None]
    }
}

fn carry(engine: &mut CoreEngine) {
    assert_eq!(engine.posted_len(), 2);
    let carrier = engine.take_posted().unwrap();
    assert_eq!(carrier.len(), 2);
    assert!(engine.posted_is_empty());
    assert!(engine.restore_posted(carrier).is_ok());
}

fn check_turns(
    engine: &impl Engine,
    shown: Option<(u64, u32)>,
    press: &Event,
    time: [Option<f64>; 2],
) {
    let turns = engine.turns(1);
    assert_eq!(turns.len(), 2);
    let first = shown.map_or_else(
        || press.clone(),
        |(revision, generation)| Event::Shown {
            revision,
            generation,
            input: Box::new(press.clone()),
        },
    );
    assert_eq!(turns[0].cause, Cause::Event(first));
    assert_eq!(turns[1].cause, Cause::Event(press.clone()));
    assert_eq!(
        [
            turns[0].arrival.map(Arrival::ms),
            turns[1].arrival.map(Arrival::ms)
        ],
        time
    );
}

#[test]
fn core_and_calling_keep_the_selected_record() {
    let mut captured = core_for(APP, true, true);
    check(&mut captured, |engine| engine, true, presented);
    let mut shown_only = core_for(APP, false, true);
    check(&mut shown_only, |engine| engine, false, presented);
}

#[test]
fn image_carrier_returns_the_same_posted_input() {
    image_transfer::<false>();
    image_transfer::<true>();
}

fn image_transfer<const CLOCK: bool>() {
    let mut core = core_for(APP, CLOCK, true);
    let (revision, generation, node) = presented(&mut core);
    let mut image = Imaged::new(core, 7).unwrap();
    assert!(image.take_revision().unwrap().is_some());
    let shown = image.shown_identity();
    let press = Event::Press { node };
    let expected = queue_pair(
        &mut *image,
        |engine| engine,
        shown,
        (revision, generation),
        &press,
        CLOCK,
    );
    carry(&mut image);
    assert_eq!(image.run(), Verdict::Accepted);
    assert_eq!(image.run(), Verdict::Accepted);
    assert_eq!(image.run(), Verdict::Idle);
    check_turns(&*image, Some((revision, generation)), &press, expected);
}

#[cfg(exact_canvas_draw)]
#[test]
fn drawing_carrier_returns_the_same_posted_input() {
    drawing_transfer::<false>();
    drawing_transfer::<true>();
}

#[cfg(exact_canvas_draw)]
fn drawing_transfer<const CLOCK: bool>() {
    use exact_core_engine::CoreDrawing;
    let mut source = APP.to_owned();
    source.push_str("      canvas surface=rectangle(2) width=20 height=10\n");
    let core = core_for(&source, CLOCK, true);
    let incarnation = DrawSession::new(7).advance();
    let mut drawing = CoreDrawing::new(core, incarnation, &["rectangle"], 2.).unwrap();
    check(
        &mut drawing,
        |engine| engine,
        CLOCK,
        |drawing| {
            drawing.open("/").unwrap();
            let publication = drawing.take_canvas_revision().unwrap().unwrap();
            let mut shown = exact_scene::Snapshot::default();
            shown.apply(&publication.scene).unwrap();
            assert_eq!(
                drawing.acknowledge_canvas(&publication.acknowledgement),
                Verdict::Accepted
            );
            let Answered::Node(Some(node)) = drawing
                .sync(Question::Find {
                    test_id: "add".into(),
                })
                .unwrap()
            else {
                panic!("the canvas publication has the button");
            };
            (
                publication.scene.header.revision,
                shown.item(node).unwrap().node.generation,
                node,
            )
        },
    );
}

#[test]
fn clockless_core_carries_only_the_event() {
    let mut core = core_for(APP, false, false);
    let (_, _, node) = presented(&mut core);
    assert_eq!(core.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(core.post(Event::Press { node }), Verdict::Queued);
    let first = core.take_posted().unwrap();
    assert!(core.restore_posted(first).is_ok());
    assert_eq!(core.run(), Verdict::Accepted);
    assert_eq!(core.run(), Verdict::Accepted);
    assert_eq!(core.run(), Verdict::Idle);
    assert!(core.turns(1).into_iter().all(|turn| turn.arrival.is_none()));
}

#[test]
fn a_real_live_clock_is_read_once_at_ingress() {
    let mut core = core_for(APP, true, false);
    let (_, _, node) = presented(&mut core);
    let origin = std::time::Instant::now();
    let reads = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = reads.clone();
    let ingress = std::rc::Rc::new(std::cell::Cell::new(0.));
    let sample = ingress.clone();
    assert_eq!(
        core.live_clock(Box::new(move || {
            count.set(count.get() + 1);
            let at = origin.elapsed().as_secs_f64() * 1000.;
            sample.set(at);
            at
        })),
        Verdict::Accepted
    );
    assert_eq!(core.post(Event::Press { node }), Verdict::Queued);
    let transfer = core.take_posted().unwrap();
    assert!(core.restore_posted(transfer).is_ok());
    assert_eq!(reads.get(), 1);
    let admitted = ingress.get();
    assert_eq!(core.run(), Verdict::Accepted);
    assert_eq!(reads.get(), 2);
    assert_eq!(core.turns(1)[0].arrival.map(Arrival::ms), Some(admitted));
    let arrival = core.turns(1)[0].arrival.unwrap();
    assert_eq!(arrival.observed_ms(), Some(ingress.get()));
    let encoded = serde_json::to_value(arrival).unwrap();
    assert_eq!(serde_json::from_value::<Arrival>(encoded).unwrap(), arrival);
    let legacy: Arrival = serde_json::from_str("3.0").unwrap();
    assert_eq!((legacy.ms(), legacy.observed_ms()), (3., None));
}
