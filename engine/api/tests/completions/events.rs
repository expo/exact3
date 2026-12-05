use super::harness::*;
use exact_engine_api::*;
use exact_scene::{Observed, Phase};

#[derive(Clone, Copy, Debug)]
enum Fault {
    Session,
    Generation,
    Owner,
    Revision,
    ValueRange,
    Malformed,
}

fn observation<E: Inspect>(d: &mut Drive<E>, id: &str, kind: Observed, value: &str) -> Event {
    let node = node(&mut d.e, id);
    let generation = d.shown.item(node).unwrap().node.generation;
    Event::Observed {
        record: Observation {
            session: d.shown.header.session,
            generation: d.shown.header.generation,
            revision: d.shown.header.revision,
            node,
            node_generation: generation,
            interaction: 1,
            kind: kind as u32,
            phase: Phase::Completed as u32,
            value_offset: 0,
            value_count: value.len() as u32,
        },
        value: value.as_bytes().to_vec(),
    }
}

fn observed<E: Inspect>(mut d: Drive<E>, fault: Fault, bypass: bool) -> Result<(), String> {
    let mut input = observation(&mut d, "field", Observed::Value, "landed");
    match (&mut input, fault) {
        (Event::Observed { record, .. }, Fault::Session) => record.session += 1,
        (Event::Observed { record, .. }, Fault::Generation) => record.generation += 1,
        (Event::Observed { record, .. }, Fault::Revision) => record.revision += 1,
        (Event::Observed { record, .. }, Fault::ValueRange) => record.value_count += 1,
        (Event::Observed { record, .. }, Fault::Malformed) => record.kind = u32::MAX,
        (_, Fault::Owner) => {
            assert_eq!(press(&mut d.e, "hide"), Verdict::Accepted);
        }
        _ => unreachable!(),
    }
    let before = d.capture();
    if bypass {
        input = Event::Text {
            node: node(&mut d.e, "field"),
            text: "landed".into(),
        };
    }
    let verdict = event(&mut d.e, input);
    let after = d.capture();
    unchanged(&before, &after, verdict)?;
    assert_eq!(
        verdict,
        match fault {
            Fault::Session => Verdict::WrongSession,
            Fault::Generation => Verdict::StaleGeneration,
            _ => Verdict::Dropped,
        }
    );
    d.usable();
    Ok(())
}

fn shown<E: Inspect>(mut d: Drive<E>, retired: bool, bypass: bool) -> Result<(), String> {
    let node = node(&mut d.e, "field");
    let mut generation = d.shown.item(node).unwrap().node.generation;
    let revision = d.shown.header.revision;
    if retired {
        assert_eq!(press(&mut d.e, "hide"), Verdict::Accepted);
    } else {
        generation += 1;
    }
    let before = d.capture();
    let input = Event::Text {
        node,
        text: "landed".into(),
    };
    let input = if bypass {
        input
    } else {
        Event::Shown {
            revision,
            generation,
            input: Box::new(input),
        }
    };
    let verdict = event(&mut d.e, input);
    let after = d.capture();
    unchanged(&before, &after, verdict)?;
    assert_eq!(verdict, Verdict::Dropped);
    d.usable();
    Ok(())
}

fn queued<E: Inspect>(mut d: Drive<E>, inline: bool) -> Result<(), String> {
    let input = observation(&mut d, "field", Observed::Focus, "");
    let before = d.capture();
    let from = d.e.turns(0).len();
    assert_eq!(d.e.post(input.clone()), Verdict::Queued);
    if inline {
        d.e.run();
    }
    if d.e.turns(0).len() != from || d.e.take_revision().unwrap().is_some() {
        return Err("posting ran a completion before its queued turn".into());
    }
    assert_eq!(d.e.run(), Verdict::Accepted);
    let after = d.capture();
    assert_eq!(before.state, after.state);
    assert_eq!(d.e.turns(from as u64)[0].cause, Cause::Event(input));
    Ok(())
}

#[test]
pub(super) fn completion_observations_and_shown_inputs_check_identity_and_queue() {
    for fault in [
        Fault::Session,
        Fault::Generation,
        Fault::Owner,
        Fault::Revision,
        Fault::ValueRange,
        Fault::Malformed,
    ] {
        observed(Drive::new(core(SOURCE, 7)), fault, false).unwrap();
    }
    for retired in [false, true] {
        shown(Drive::new(core(SOURCE, 7)), retired, false).unwrap();
    }
    queued(Drive::new(core(SOURCE, 7)), false).unwrap();
}

#[test]
fn completion_seeded_unchecked_observation_and_shown_input_are_refused() {
    for fault in [
        Fault::Session,
        Fault::Generation,
        Fault::Revision,
        Fault::ValueRange,
        Fault::Malformed,
    ] {
        assert!(observed(Drive::new(core(SOURCE, 7)), fault, true).is_err());
    }
    assert!(shown(Drive::new(core(SOURCE, 7)), false, true).is_err());
    assert!(queued(Drive::new(core(SOURCE, 7)), true).is_err());
}

fn unscoped<E: Inspect>(make: impl Fn(u64) -> E, shown_wrap: bool) {
    let mut origin = Drive::new(make(8));
    let mut target = Drive::new(make(7));
    let node = node(&mut origin.e, "field");
    let input = Event::Text {
        node,
        text: "foreign".into(),
    };
    let input = if shown_wrap {
        Event::Shown {
            revision: origin.shown.header.revision,
            generation: origin.shown.item(node).unwrap().node.generation,
            input: Box::new(input),
        }
    } else {
        input
    };
    let before = target.capture();
    assert_eq!(event(&mut target.e, input), Verdict::Accepted);
    let after = target.capture();
    assert_ne!(before.state, after.state);
    assert!(after.scene.header.revision > before.scene.header.revision);
}

#[test]
pub(super) fn completion_known_current_inputs_and_shown_records_have_no_session_identity() {
    unscoped(|s| core(SOURCE, s), false);
    unscoped(|s| core(SOURCE, s), true);
}

#[test]
pub(super) fn captured_shown_refuses_an_equal_revision_from_another_session_or_construction() {
    struct ShownDoor {
        inner: exact_core_engine::CoreEngine,
        construction: Construction,
    }
    impl ShownDoor {
        fn new(source: &str, session: u64) -> Self {
            Self {
                inner: core(source, session),
                construction: exact_engine_api::reply_authority::ReplyEpoch::default()
                    .construction(session),
            }
        }
    }
    impl Engine for ShownDoor {
        type Capability = <exact_core_engine::CoreEngine as Engine>::Capability;
        fn info(c: &Self::Capability) -> CapabilityInfo {
            <exact_core_engine::CoreEngine as Engine>::info(c)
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
    impl Inspect for ShownDoor {
        fn state(&mut self) -> String {
            self.inner.state()
        }
    }
    impl ShownInputs for ShownDoor {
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

    let mut origin = Drive::new(ShownDoor::new(SOURCE, 8));
    let mut reopened = Drive::new(ShownDoor::new(SOURCE, 7));
    let mut target = Drive::new(ShownDoor::new(SOURCE, 7));
    let field = node(&mut target.e, "field");
    let revision = target.shown.header.revision;
    let generation = target.shown.item(field).unwrap().node.generation;
    let foreign = origin.e.shown_identity();
    let stale = reopened.e.shown_identity();
    let current = target.e.shown_identity();
    let edit = Event::Text {
        node: field,
        text: "captured".into(),
    };

    for (id, expected) in [
        (foreign, Verdict::WrongSession),
        (stale, Verdict::StaleGeneration),
    ] {
        let before = target.capture();
        let verdict = target.e.post_shown(id, revision, generation, edit.clone());
        assert_eq!(verdict, expected);
        assert_eq!(target.e.run(), Verdict::Idle);
        unchanged(&before, &target.capture(), verdict).unwrap();
    }

    assert_eq!(
        target.e.post_shown(current, revision, generation, edit),
        Verdict::Queued
    );
    assert_eq!(target.e.run(), Verdict::Accepted);
    target.usable();
}

#[test]
pub(super) fn completion_live_scroll_observation_moves_only_the_interim_container() {
    let source = format!(
        "{SOURCE}      scroll overflow=\"auto\" width=64 height=32 testId=\"scroll\"\n        text \"On screen\"\n"
    );
    let mut d = Drive::new(core(&source, 7));
    let scroll = node(&mut d.e, "scroll");
    let before = d.capture();
    let live = Event::Scroll {
        node: scroll,
        motion: ScrollMotion::Offset(24.),
        position: Some(ScrollPosition {
            offset: 24.,
            maximum: 100.,
        }),
    };
    assert_eq!(event(&mut d.e, live), Verdict::Accepted);
    let after = d.capture();
    assert_eq!(before.state, after.state);
    d.usable();
}

#[test]
pub(super) fn completion_composition_waits_for_completion_and_cancellation_writes_nothing() {
    let mut d = Drive::new(core(SOURCE, 7));
    let field = node(&mut d.e, "field");
    let generation = d.shown.item(field).unwrap().node.generation;
    let header = d.shown.header;
    let make = |phase: Phase, text: &str| Event::Observed {
        record: Observation {
            session: header.session,
            generation: header.generation,
            revision: header.revision,
            node: field,
            node_generation: generation,
            interaction: 1,
            kind: Observed::Composition as u32,
            phase: phase as u32,
            value_offset: 0,
            value_count: text.len() as u32,
        },
        value: text.as_bytes().to_vec(),
    };
    let before = d.capture();
    let _ = event(&mut d.e, make(Phase::Began, "in-progress"));
    assert_eq!(d.capture().state, before.state);
    let _ = event(&mut d.e, make(Phase::Cancelled, "dropped"));
    assert_eq!(d.capture().state, before.state);
    let _ = event(&mut d.e, make(Phase::Completed, "committed"));
    assert_eq!(
        event(
            &mut d.e,
            Event::Text {
                node: field,
                text: "committed".into(),
            },
        ),
        Verdict::Accepted
    );
    assert!(d.capture().state.contains("committed"));
    d.usable();
}
