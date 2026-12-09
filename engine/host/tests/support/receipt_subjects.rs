//! Correctness runs independently of instruction measurement.
#[allow(dead_code)]
#[path = "receipt_reference.rs"]
pub(crate) mod reference;
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{
    Engine, Event, Measurement, Metrics, Reply, StyledPlatform, Verdict, Viewport,
};
use exact_kernel::{Kernel, Offer};
use exact_scene::{Acknowledgement, Facts, Producer};

struct Mono;
impl StyledPlatform for Mono {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let size = r.runs.first().map_or(16., |run| run.style.font_size);
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let advance = size * 0.5;
        let per_line = ((width / advance).floor() as usize).max(1);
        let (mut widest, mut lines) = (0usize, 0usize);
        for line in text.split('\n') {
            let chars = line.chars().count();
            widest = widest.max(chars.min(per_line));
            lines += chars.max(1).div_ceil(per_line);
        }
        Metrics::new(
            (advance * widest as f32).min(width),
            size * 1.25 * lines as f32,
            size * 0.75,
        )
    }
}

fn current_visits(engine: &CoreEngine) -> Vec<(u64, String)> {
    let plan = engine.plan();
    let Some(router_slot) = plan.router else {
        return Vec::new();
    };
    let Ok(routes) = exact_core_route::Routes::new(plan) else {
        return Vec::new();
    };
    let Some(val) = engine.slot_by_name(plan.str(plan.slot(router_slot).name)) else {
        return Vec::new();
    };
    let Some(router) = routes.router(val) else {
        return Vec::new();
    };
    router
        .tabs
        .iter()
        .find(|t| t.name == router.tab)
        .map(|t| t.stack.iter().map(|e| (e.id, e.name.clone())).collect())
        .unwrap_or_default()
}

struct Subject {
    engine: CoreEngine,
    kernel: Kernel,
    actual: Producer,
    expected: reference::Producer,
    turns: usize,
    visits: Vec<(u64, String)>,
}

impl Subject {
    fn boot(plan: exact_plan::Plan) -> Self {
        let mut engine = CoreEngine::new(
            plan,
            1,
            HostInputs {
                viewport: Viewport {
                    width: 390.,
                    height: 844.,
                    font: 16.,
                },
                platform: Box::new(Mono),
                column: exact_kernel::style::metrics::column(),
            },
        )
        .unwrap();
        engine.open("/").unwrap();
        let kernel = Kernel::with_monospace();
        Self {
            engine,
            kernel,
            actual: Producer::new(1, 1).unwrap(),
            expected: reference::Producer::new(1, 1).unwrap(),
            turns: 0,
            visits: vec![],
        }
    }

    fn check(&mut self) {
        if let Some(rev) = self.engine.take_revision().unwrap() {
            let _ = self.engine.acknowledge(Acknowledgement::new(
                rev.header.session,
                rev.header.revision,
                rev.header.generation,
            ));
        }
        self.visits = current_visits(&self.engine);
        let mut kernel = self.engine.style_snapshot().unwrap().into_kernel();
        for root in kernel.roots() {
            kernel
                .compute_layout(root, Offer::definite(390., 844.))
                .unwrap();
        }
        self.kernel = kernel;
        let facts = Facts {
            visits: &self.visits,
            ..Facts::default()
        };
        for _ in 0..2 {
            let a = self.actual.publish(&self.kernel, &facts).unwrap();
            let b = self.expected.publish(&self.kernel, &facts).unwrap();
            assert_eq!(
                serde_json::to_vec(&a).unwrap(),
                serde_json::to_vec(&b).unwrap(),
                "turn {}",
                self.turns
            );
            if let Some(r) = a {
                let ack = Acknowledgement::new(1, r.header.revision, 1);
                self.actual.acknowledge(&ack).unwrap();
                self.expected.acknowledge(&ack).unwrap();
            }
            self.turns += 1;
        }
    }

    fn press(&mut self, id: &str) {
        let node = self
            .engine
            .style_snapshot()
            .unwrap()
            .find_by_test_id(id)
            .unwrap();
        assert_eq!(self.engine.post(Event::Press { node }), Verdict::Queued);
        let _ = self.engine.run();
        self.check();
    }

    fn back(&mut self) {
        assert_eq!(self.engine.post(Event::Back), Verdict::Queued);
        assert_eq!(self.engine.run(), Verdict::Accepted);
        self.check();
    }

    fn reply(&mut self, body: &[u8]) {
        let requests = self.engine.take_work();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            self.engine.deliver(
                &requests[0].capability,
                Reply::Response {
                    status: 200,
                    headers: vec![],
                    body: body.to_vec()
                },
            ),
            Verdict::Accepted
        );
        self.check();
    }
}

#[test]
fn every_cost_subject_turn_compares_both_producers_and_empty_attempts() {
    let mut attempts = 0;
    for rows in [false, true] {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes/app.contract");
        let base = if rows {
            include_str!("../../../cost/src/rows.contract").to_string()
        } else {
            std::fs::read_to_string(&path)
                .unwrap()
                .replace("color=\"note.ink\"", "color=\"black\"")
        };
        // The same refused-action subject used by the cost laws.
        let base = base.replacen("  view\n", "  state divisor = 1\n  derive checked = 1 / divisor\n  action refuse\n    divisor = 0\n  view\n", 1);
        let marker = if rows {
            "      for item in list"
        } else {
            "      for e in stack"
        };
        let source = base.replacen(marker, &format!("      button press=refuse testId=\"refuse\"\n        text `${{checked}}`\n{marker}"), 1);
        let plan = contract::compile(&source).unwrap();
        for n in [10, 100, 1000] {
            let mut s = Subject::boot(plan.clone());
            s.check();
            let body = |change: usize| {
                serde_json::to_vec(&(1..=n).map(|id|
                serde_json::json!({"id":id,"title":format!("Note {id}{}", if change == 2 || (change == 1 && id == 1) { "x" } else { "" })})
            ).collect::<Vec<_>>()).unwrap()
            };
            s.reply(&body(0));
            if rows {
                s.press("row-1");
                for change in [0, 1, 2] {
                    s.press("refresh");
                    s.reply(br#"{"id":1,"title":"Note 1"}"#);
                    s.reply(&body(change));
                }
            } else {
                s.press("row-1");
                s.reply(br#"{"id":1,"title":"Note 1"}"#);
                s.press("save");
                s.reply(br#"{"id":1,"title":"Note 1"}"#);
                s.reply(&body(1));
                s.back();
                for change in [1, 0] {
                    s.press("row-1");
                    s.reply(br#"{"id":1,"title":"Note 1"}"#);
                    s.press("save");
                    s.reply(br#"{"id":1,"title":"Note 1"}"#);
                    s.reply(&body(change));
                    s.back();
                }
            }
            let refuse = s
                .engine
                .style_snapshot()
                .unwrap()
                .find_by_test_id("refuse")
                .unwrap();
            assert_eq!(
                s.engine.post(Event::Press { node: refuse }),
                Verdict::Queued
            );
            assert_eq!(s.engine.run(), Verdict::CommitRefused);
            s.check();
            attempts += s.turns;
        }
    }
    println!("cost subjects: {attempts} publication attempts");
}
