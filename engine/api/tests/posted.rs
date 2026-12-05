use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;

struct Fixed;

impl StyledPlatform for Fixed {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let size = r.runs.first().map_or(17.0, |run| run.style.font_size);
        Metrics::new(size, size, size)
    }
}

const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 17.,
};

const APP: &str = r#"component App
  state count = 0
  action add
    count = count + 1
  view
    column
      button "Add" press=add testId="add"
      text `${count}` testId="count"
"#;

struct ShownCore {
    inner: CoreEngine,
    construction: Construction,
}

impl ShownCore {
    fn new(source: &str, session: u64) -> Self {
        let plan = contract::compile(source).unwrap();
        let inner = CoreEngine::new(
            &plan,
            session,
            HostInputs {
                viewport: DEFAULT_VIEWPORT,
                platform: Box::new(Fixed),
                column: exact_style_api::metrics::Column::Ios,
            },
        )
        .unwrap();
        let construction =
            exact_engine_api::reply_authority::ReplyEpoch::default().construction(session);
        Self {
            inner,
            construction,
        }
    }
}

impl Engine for ShownCore {
    type Capability = <CoreEngine as Engine>::Capability;
    fn info(c: &Self::Capability) -> CapabilityInfo {
        <CoreEngine as Engine>::info(c)
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.inner.open(url)
    }
    fn post(&mut self, event: Event) -> Verdict {
        self.inner.post(event)
    }
    fn deliver(&mut self, c: &Self::Capability, r: Reply) -> Verdict {
        self.inner.deliver(c, r)
    }
    fn run(&mut self) -> Verdict {
        self.inner.run()
    }
    fn sync(&mut self, q: Question) -> Result<Answered, Verdict> {
        self.inner.sync(q)
    }
    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        self.inner.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.inner.take_cancelled()
    }
    fn resize(&mut self, v: Viewport) -> Verdict {
        self.inner.resize(v)
    }
    fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        self.inner.acknowledge(a)
    }
    fn refuse(&mut self, a: Acknowledgement) -> Verdict {
        self.inner.refuse(a)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.inner.take_revision()
    }
    fn url(&self) -> String {
        self.inner.url()
    }
    fn turns(&self, since: u64) -> Vec<Turn> {
        self.inner.turns(since)
    }
}

impl ShownInputs for ShownCore {
    fn shown_identity(&mut self) -> ShownIdentity {
        ShownIdentity {
            construction: self.construction,
        }
    }
    fn post_shown(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: impl Into<ShownInput>,
    ) -> Verdict {
        if identity.construction.session != self.construction.session {
            return Verdict::WrongSession;
        }
        if identity.construction != self.construction {
            return Verdict::StaleGeneration;
        }
        let (event, _) = input.into().into_parts();
        self.inner.post(Event::Shown {
            revision,
            generation,
            input: Box::new(event),
        })
    }
}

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

#[test]
fn core_engine_queues_shown_and_direct_events_in_order() {
    let mut engine = ShownCore::new(APP, 7);
    let (revision, generation, node) = presented(&mut engine);
    let shown = engine.shown_identity();
    let press = Event::Press { node };
    assert_eq!(
        engine.post_shown(shown, revision, generation, press.clone()),
        Verdict::Queued
    );
    assert_eq!(engine.post(press.clone()), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.run(), Verdict::Idle);

    let turns = engine.turns(1);
    assert_eq!(turns.len(), 2);
    assert_eq!(
        turns[0].cause,
        Cause::Event(Event::Shown {
            revision,
            generation,
            input: Box::new(press.clone()),
        })
    );
    assert_eq!(turns[1].cause, Cause::Event(press));
    let count_node = match engine
        .sync(Question::Find {
            test_id: "count".into(),
        })
        .unwrap()
    {
        Answered::Node(Some(n)) => n,
        other => panic!("expected count node, got {other:?}"),
    };
    assert_eq!(
        engine.sync(Question::Text { node: count_node }).unwrap(),
        Answered::Texts(vec!["2".into()])
    );
}

#[test]
fn shown_identity_rejects_foreign_session_and_reopened_construction() {
    let mut origin = ShownCore::new(APP, 8);
    let mut reopened = ShownCore::new(APP, 7);
    let mut target = ShownCore::new(APP, 7);
    let _ = presented(&mut origin);
    let _ = presented(&mut reopened);
    let (revision, generation, node) = presented(&mut target);
    let current = target.shown_identity();
    let foreign = origin.shown_identity();
    let stale = reopened.shown_identity();
    let press = Event::Press { node };

    assert_eq!(
        target.post_shown(foreign, revision, generation, press.clone()),
        Verdict::WrongSession
    );
    assert_eq!(
        target.post_shown(stale, revision, generation, press.clone()),
        Verdict::StaleGeneration
    );
    assert_eq!(target.run(), Verdict::Idle);
    assert_eq!(
        target.post_shown(current, revision, generation, press),
        Verdict::Queued
    );
    assert_eq!(target.run(), Verdict::Accepted);
}

#[test]
fn clockless_core_records_no_arrival_timestamp() {
    let mut engine = ShownCore::new(APP, 7);
    let (_, _, node) = presented(&mut engine);
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.run(), Verdict::Idle);
    assert!(engine
        .turns(1)
        .into_iter()
        .all(|turn| turn.arrival.is_none()));
}

#[test]
fn live_clock_installs_on_core_engine_and_arrival_round_trips() {
    let mut engine = ShownCore::new(APP, 7);
    let (_, _, node) = presented(&mut engine);
    let origin = std::time::Instant::now();
    assert_eq!(
        engine
            .inner
            .live_clock(Box::new(move || origin.elapsed().as_secs_f64() * 1000.)),
        Verdict::Accepted
    );
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);

    let arrival = Arrival::try_from(1.5)
        .unwrap()
        .with_observation(2.5)
        .unwrap();
    let encoded = serde_json::to_value(arrival).unwrap();
    assert_eq!(serde_json::from_value::<Arrival>(encoded).unwrap(), arrival);
    let legacy: Arrival = serde_json::from_str("3.0").unwrap();
    assert_eq!((legacy.ms(), legacy.observed_ms()), (3., None));
}
