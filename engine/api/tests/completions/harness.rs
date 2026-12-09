use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::StyleColumn;
use exact_engine_api::*;
use exact_scene::text::{AxisOffer, Measurement, StyledPlatform};
use exact_scene::Snapshot;
use std::fmt::Debug;

pub const SOURCE: &str = include_str!("app.contract");

pub struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}
impl StyledPlatform for Fixed {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let size = request.runs.first().map_or(16., |r| r.style.font_size);
        let width = match request.width {
            AxisOffer::Definite(w) => 40.0f32.min(w),
            AxisOffer::MinContent | AxisOffer::MaxContent => 40.,
        };
        Metrics {
            width,
            height: size,
            baseline: size,
        }
    }
}

pub fn host() -> HostInputs {
    HostInputs {
        viewport: DEFAULT_VIEWPORT,
        platform: Box::new(Fixed),
        column: StyleColumn::Web,
    }
}

pub fn new_core(plan: exact_plan::Plan, session: u64) -> CoreEngine {
    CoreEngine::product(
        plan,
        session,
        host(),
        exact_core_link::dynamic_images(StyleColumn::Web),
    )
    .unwrap()
}

pub trait Inspect: Engine {
    fn state(&self) -> String;
}

impl Inspect for CoreEngine {
    fn state(&self) -> String {
        format!(
            "{:?}",
            CoreEngine::state(
                self,
                &[
                    "identity".into(),
                    "count".into(),
                    "draft".into(),
                    "visible".into()
                ]
            )
            .unwrap()
        )
    }
}

pub fn interim(source: &str, session: u64) -> CoreEngine {
    let plan = contract::compile(source).unwrap();
    let mut engine = new_core(plan, session);
    engine.set_plain_clock();
    engine
}

pub fn captured<const CLOCK: bool, const SHOWN: bool>(source: &str, session: u64) -> CoreEngine {
    let plan = contract::compile(source).unwrap();
    let mut engine = new_core(plan, session);
    engine.set_captured_mode(CLOCK, SHOWN);
    engine
}

pub fn calling(source: &str, session: u64) -> CoreEngine {
    let mut plan = contract::compile(source).unwrap();
    // The same typed source, answered by the app carrier instead of declared HTTP.
    plan.fetches.clear();
    let mut engine = new_core(plan, session);
    engine.set_plain_clock();
    engine
}

pub fn node<E: Engine>(e: &mut E, id: &str) -> Node {
    match e.sync(Question::Find { test_id: id.into() }).unwrap() {
        Answered::Node(Some(n)) => n,
        other => panic!("{id}: {other:?}"),
    }
}

pub fn event<E: Engine>(e: &mut E, event: Event) -> Verdict {
    assert_eq!(e.post(event), Verdict::Queued);
    e.run()
}

pub fn press<E: Engine>(e: &mut E, id: &str) -> Verdict {
    let node = node(e, id);
    event(e, Event::Press { node })
}

pub fn response(value: u8) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body: format!("{{\"value\":{value}}}").into_bytes(),
    }
}

#[derive(Clone, Debug)]
pub struct Kept {
    pub state: String,
    pub scene: Snapshot,
}

pub struct Drive<E> {
    pub e: E,
    pub shown: Snapshot,
}

impl<E: Inspect> Drive<E> {
    pub fn new(mut e: E) -> Self {
        e.open("/").unwrap();
        let mut drive = Self {
            e,
            shown: Snapshot::default(),
        };
        drive.capture();
        drive
    }
    pub fn capture(&mut self) -> Kept {
        while let Some(r) = self.e.take_revision().unwrap() {
            self.shown.apply(&r).unwrap();
            assert_eq!(
                self.e.acknowledge(Acknowledgement::new(
                    r.header.session,
                    r.header.revision,
                    r.header.generation
                )),
                Verdict::Accepted
            );
        }
        Kept {
            state: self.e.state(),
            scene: self.shown.clone(),
        }
    }
    pub fn usable(&mut self) {
        let before = self.capture();
        assert_eq!(press(&mut self.e, "add"), Verdict::Accepted);
        let after = self.capture();
        assert_ne!(
            before.state, after.state,
            "the next accepted event writes state"
        );
        assert!(
            after.scene.header.revision > before.scene.header.revision,
            "the next accepted event publishes a revision"
        );
    }
}

pub fn unchanged(before: &Kept, after: &Kept, verdict: Verdict) -> Result<(), String> {
    if verdict == Verdict::Accepted {
        return Err("delivery was accepted".into());
    }
    if before.state != after.state {
        return Err("refusal changed committed state".into());
    }
    if format!("{:?}", before.scene) != format!("{:?}", after.scene) {
        return Err("refusal changed scene or revision".into());
    }
    Ok(())
}
