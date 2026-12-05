#![allow(dead_code)]
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;
use exact_scene::Snapshot;

pub const SOURCE: &str = include_str!("app.contract");

pub const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 17.,
};

pub struct Fixed;
impl StyledPlatform for Fixed {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let size = r.runs.first().map_or(17.0, |run| run.style.font_size);
        Metrics::new(40., size, size)
    }
}

pub trait Inspect: Engine {
    fn state(&mut self) -> String;
}

impl Inspect for CoreEngine {
    fn state(&mut self) -> String {
        match self.sync(Question::Find {
            test_id: "state".into(),
        }) {
            Ok(Answered::Node(Some(node))) => match self.sync(Question::Text { node }) {
                Ok(Answered::Texts(lines)) => lines.join("\n"),
                _ => String::new(),
            },
            _ => String::new(),
        }
    }
}

pub fn core(source: &str, session: u64) -> CoreEngine {
    let plan = contract::compile(source).unwrap();
    CoreEngine::new(
        &plan,
        session,
        HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(Fixed),
            column: exact_style_api::metrics::Column::Ios,
        },
    )
    .unwrap()
}

pub fn calling(source: &str, session: u64) -> CoreEngine {
    let mut plan = contract::compile(source).unwrap();
    // The same typed source, answered by the app carrier instead of declared HTTP.
    plan.fetches.clear();
    CoreEngine::new(
        &plan,
        session,
        HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(Fixed),
            column: exact_style_api::metrics::Column::Ios,
        },
    )
    .unwrap()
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
