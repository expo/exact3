use super::harness;
use exact_core_engine::CoreEngine;
use exact_engine_api::*;
use std::collections::VecDeque;

struct SuspendedDoor {
    inner: CoreEngine,
    activity: SessionActivity,
    records: Vec<SessionRecord>,
    held_viewports: VecDeque<Viewport>,
    opened: bool,
}

impl SuspendedDoor {
    fn new(source: &str) -> Self {
        Self {
            inner: harness::core(source, 7),
            activity: SessionActivity::Running,
            records: Vec::new(),
            held_viewports: VecDeque::new(),
            opened: false,
        }
    }

    fn session_activity(&self) -> SessionActivity {
        self.activity
    }

    fn session_records(&self) -> &[SessionRecord] {
        &self.records
    }

    fn replay_delivery(
        &mut self,
        cap: &<CoreEngine as Engine>::Capability,
        reply: Reply,
    ) -> Verdict {
        self.deliver(cap, reply)
    }
}

impl Engine for SuspendedDoor {
    type Capability = <CoreEngine as Engine>::Capability;
    fn info(c: &Self::Capability) -> CapabilityInfo {
        <CoreEngine as Engine>::info(c)
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.opened = true;
        self.inner.open(url)
    }
    fn post(&mut self, event: Event) -> Verdict {
        if self.activity == SessionActivity::Suspended {
            return Verdict::Suspended;
        }
        self.inner.post(event)
    }
    fn deliver(&mut self, c: &Self::Capability, r: Reply) -> Verdict {
        if self.activity == SessionActivity::Suspended {
            let ticket = Self::info(c).ticket;
            self.records.push(SessionRecord {
                after_turns: self.inner.turns(0).len() as u64,
                input: SessionInput::Reply(ticket),
                verdict: Verdict::Suspended,
            });
            return Verdict::Suspended;
        }
        self.inner.deliver(c, r)
    }
    fn run(&mut self) -> Verdict {
        if self.activity == SessionActivity::Suspended {
            return Verdict::Suspended;
        }
        if let Some(vp) = self.held_viewports.pop_front() {
            return self.inner.resize(vp);
        }
        self.inner.run()
    }
    fn sync(&mut self, q: Question) -> Result<Answered, Verdict> {
        self.inner.sync(q)
    }
    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        if self.activity == SessionActivity::Suspended {
            return Vec::new();
        }
        self.inner.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        if self.activity == SessionActivity::Suspended {
            return Vec::new();
        }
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
    fn completions_held(&self) -> bool {
        self.activity == SessionActivity::Suspended
    }
}

impl SessionLifecycle for SuspendedDoor {
    fn post_session_activity(&mut self, activity: SessionActivity) -> Verdict {
        if self.activity != activity {
            self.activity = activity;
            self.records.push(SessionRecord {
                after_turns: self.inner.turns(0).len() as u64,
                input: SessionInput::Activity(activity),
                verdict: Verdict::Accepted,
            });
        }
        Verdict::Accepted
    }
    fn post_viewport(&mut self, viewport: Viewport) -> Verdict {
        if self.activity == SessionActivity::Suspended {
            self.held_viewports.push_back(viewport);
            Verdict::Queued
        } else {
            self.inner.resize(viewport)
        }
    }
}

fn show(engine: &mut impl Engine) -> Revision {
    let revision = engine.take_revision().unwrap().unwrap();
    let h = revision.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    revision
}

#[test]
pub(super) fn reply_replays_through_the_same_suspension_door() {
    fn exercise(replay: Option<&[SessionRecord]>) -> Vec<SessionRecord> {
        let mut engine = SuspendedDoor::new(harness::SOURCE);
        engine.open("/").unwrap();
        show(&mut engine);
        let work = engine.take_work().pop().expect("one HTTP request");
        let ticket = <CoreEngine as Engine>::info(&work.capability).ticket;
        let before = engine.turns(0);
        let reply = harness::response(3);
        if let Some(tape) = replay {
            for record in tape {
                assert_eq!(record.after_turns, engine.turns(0).len() as u64);
                let verdict = match record.input {
                    SessionInput::Activity(activity) => engine.post_session_activity(activity),
                    SessionInput::Reply(original) if original == ticket => {
                        engine.replay_delivery(&work.capability, reply.clone())
                    }
                    ref input => panic!("unexpected recorded input {input:?}"),
                };
                assert_eq!(verdict, record.verdict);
            }
        } else {
            assert_eq!(
                engine.post_session_activity(SessionActivity::Suspended),
                Verdict::Accepted
            );
            assert_eq!(
                engine.post_session_activity(SessionActivity::Suspended),
                Verdict::Accepted
            );
            assert_eq!(engine.session_records().len(), 1);
            assert!(engine.completions_held());
            let held = engine.deliver(&work.capability, reply.clone());
            assert_eq!(held, Verdict::Suspended);
            assert!(!held.delivered());
            assert!(!Verdict::OwnerPaused.delivered());
            assert!(Verdict::CommitRefused.delivered());
            assert!(engine.take_work().is_empty());
            assert!(engine.take_cancelled().is_empty());
            assert_eq!(
                engine.post_session_activity(SessionActivity::Running),
                Verdict::Accepted
            );
        }
        assert_eq!(engine.turns(0), before);
        assert!(engine.take_revision().unwrap().is_none());
        assert_eq!(engine.session_records().len(), 3);
        let delivered = engine.deliver(&work.capability, reply.clone());
        assert_eq!(delivered, Verdict::Accepted);
        assert!(delivered.delivered());
        show(&mut engine);
        let duplicate = engine.deliver(&work.capability, reply);
        assert_eq!(duplicate, Verdict::Consumed);
        assert!(!duplicate.delivered());
        assert!(engine.take_revision().unwrap().is_none());
        assert_eq!(
            engine.session_records()[1],
            SessionRecord {
                after_turns: before.len() as u64,
                input: SessionInput::Reply(ticket),
                verdict: Verdict::Suspended,
            }
        );
        engine.session_records().to_vec()
    }

    let recorded = exercise(None);
    let encoded = serde_json::to_vec(&recorded).unwrap();
    let tape: Vec<SessionRecord> = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(exercise(Some(&tape)), tape);
}

#[test]
pub(super) fn suspension_before_open_keeps_boot_and_its_first_publication_available() {
    let mut engine = SuspendedDoor::new(harness::SOURCE);
    assert_eq!(
        engine.post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    assert_eq!(engine.session_activity(), SessionActivity::Suspended);
    engine.open("/").unwrap();
    let first = show(&mut engine);
    assert_eq!(first.header.revision, 1);
    assert_eq!(
        engine.post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    assert!(!engine.take_work().is_empty());
}

#[test]
pub(super) fn the_publication_door_settles_an_inflight_revision_while_suspended() {
    let mut engine = SuspendedDoor::new(harness::SOURCE);
    engine.open("/").unwrap();
    let inflight = engine.take_revision().unwrap().unwrap();
    assert_eq!(
        engine.post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let h = inflight.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    assert!(engine.take_revision().unwrap().is_none());
}

#[test]
pub(super) fn the_image_companion_settles_its_own_flight_while_suspended() {
    let mut engine = SuspendedDoor::new(harness::SOURCE);
    engine.open("/").unwrap();
    let first = engine.take_revision().unwrap().unwrap();
    assert_eq!(
        engine.post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let mut snapshot = exact_scene::Snapshot::default();
    snapshot.apply(&first).unwrap();
    let h = first.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    assert_eq!(snapshot.header.revision, h.revision);
}

#[test]
pub(super) fn posted_viewport_samples_keep_their_place_among_suspended_inputs() {
    let mut engine = SuspendedDoor::new(harness::SOURCE);
    engine.open("/").unwrap();
    show(&mut engine);
    assert_eq!(
        engine.post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let wider = Viewport {
        width: 500.,
        height: 900.,
        font: 17.,
    };
    assert_eq!(engine.post_viewport(wider), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Suspended);
    assert_eq!(
        engine.post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert!(engine.take_revision().unwrap().is_some());
}
