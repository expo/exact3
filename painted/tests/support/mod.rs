#![allow(dead_code)]
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{Engine, Event, Reply, Verdict, Viewport};
use exact_scene::{Acknowledgement, Revision, Snapshot};
use std::path::Path;

pub struct Harness {
    pub engine: CoreEngine,
    pub scene: Snapshot,
    pub last_revision: Option<Revision>,
}

impl Harness {
    pub fn sync_scene(&mut self) {
        if let Some(rev) = self.engine.take_revision().unwrap() {
            let ack = Acknowledgement::new(
                rev.header.session,
                rev.header.revision,
                rev.header.generation,
            );
            if self.scene.header.revision != 0
                && (self.scene.header.session != rev.header.session
                    || self.scene.header.generation != rev.header.generation)
            {
                self.scene = Snapshot::default();
            }
            self.scene.apply(&rev).unwrap();
            let _ = self.engine.acknowledge(ack);
            self.last_revision = Some(rev);
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.scene
    }

    pub fn find(&self, test_id: &str) -> u32 {
        self.engine
            .style_snapshot()
            .unwrap()
            .find_by_test_id(test_id)
            .unwrap_or_else(|| panic!("testId={test_id} not found"))
    }
}

pub fn boot(path: &str) -> Harness {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path);
    start(contract::compile_path(&path).unwrap())
}

pub fn source(text: &str) -> Harness {
    start(contract::compile(text).unwrap())
}

pub fn start(plan: exact_plan::Plan) -> Harness {
    let host = HostInputs {
        viewport: Viewport {
            width: 390.,
            height: 844.,
            font: 17.,
        },
        platform: Box::new(Mono),
        column: exact_core_plan::StyleColumn::Web,
    };
    let mut engine = CoreEngine::new(plan, 1, host).unwrap();
    engine.open("/").unwrap();
    let mut h = Harness {
        engine,
        scene: Snapshot::default(),
        last_revision: None,
    };
    h.sync_scene();
    h
}

pub fn press(r: &mut Harness, test_id: &str) {
    let node = r.find(test_id);
    assert_eq!(r.engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(r.engine.run(), Verdict::Accepted);
    r.sync_scene();
}

pub fn reply(r: &mut Harness, target: &str, file: &str) {
    let requests = r.engine.take_work();
    let request = requests.iter().find(|req| req.target == target).unwrap();
    let body = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../apps/notes/data")
            .join(file),
    )
    .unwrap();
    assert_eq!(
        r.engine.deliver(
            &request.capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body,
            },
        ),
        Verdict::Accepted
    );
    r.sync_scene();
}

pub struct Mono;

impl exact_engine_api::Platform for Mono {
    fn measure(&self, text: &str, size: f32, width: f32) -> exact_scene::Metrics {
        let advance = size * 0.6;
        let line_height = (size * 1.2).max(1.0);
        let mut lines = 1usize;
        let mut max_w = 0.0f32;
        let mut cur_w = 0.0f32;
        for word in text.split_inclusive(|c: char| c.is_whitespace()) {
            let w = word.chars().count() as f32 * advance;
            if width.is_finite() && cur_w > 0.0 && cur_w + w > width {
                max_w = max_w.max(cur_w);
                cur_w = w;
                lines += 1;
            } else {
                cur_w += w;
            }
        }
        max_w = max_w.max(cur_w);
        exact_scene::Metrics::new(max_w, lines as f32 * line_height, line_height * 0.8)
    }
}

impl exact_scene::text::StyledPlatform for Mono {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> exact_scene::Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let size = r.runs.first().map_or(17.0, |run| run.style.font_size);
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        exact_engine_api::Platform::measure(self, &text, size, width)
    }
}

// Different borders distinguish the padding edge from every border edge.
pub const BORDERED: &str = "component Bordered\n  view\n    scroll testId=\"bordered\" width=120 height=80 border-top-width=3 border-right-width=5 border-bottom-width=7 border-left-width=11 border-color=\"#000000\" border-style=\"solid\" border-left-style=\"solid\"\n      box width=200 height=140 flex-shrink=0\n";
