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
    let input = observation(&mut d, "field", Observed::Value, "later");
    let before = d.capture();
    let from = d.e.turns(0).len();
    assert_eq!(d.e.post(input.clone()), Verdict::Queued);
    if inline {
        d.e.run();
    }
    let posted = d.capture();
    if d.e.turns(0).len() != from
        || posted.state != before.state
        || posted.scene.header.revision != before.scene.header.revision
    {
        return Err("posting ran a completion before its queued turn".into());
    }
    assert_eq!(d.e.run(), Verdict::Accepted);
    let after = d.capture();
    assert_ne!(before.state, after.state);
    assert!(after.scene.header.revision > before.scene.header.revision);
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
        observed(Drive::new(interim(SOURCE, 7)), fault, false).unwrap();
    }
    for retired in [false, true] {
        shown(Drive::new(interim(SOURCE, 7)), retired, false).unwrap();
    }
    queued(Drive::new(interim(SOURCE, 7)), false).unwrap();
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
        assert!(observed(Drive::new(interim(SOURCE, 7)), fault, true).is_err());
    }
    assert!(shown(Drive::new(interim(SOURCE, 7)), false, true).is_err());
    assert!(queued(Drive::new(interim(SOURCE, 7)), true).is_err());
}

// These are findings, not capabilities with imaginary issuance fields. Each event is
// captured from another engine and demonstrates why it cannot authenticate its origin.
fn unscoped<E: Inspect>(make: impl Fn(u64) -> E, shown: bool) {
    let mut origin = Drive::new(make(8));
    let mut target = Drive::new(make(7));
    let node = node(&mut origin.e, "field");
    let input = Event::Text {
        node,
        text: "foreign".into(),
    };
    let input = if shown {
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
    target.usable();
}
#[test]
pub(super) fn completion_known_current_inputs_and_shown_records_have_no_session_identity() {
    for shown in [false, true] {
        unscoped(|s| interim(SOURCE, s), shown);
    }
}

#[test]
fn completion_scroll_identity_is_checked_before_resolution() {
    let source = format!("{SOURCE}\n");
    for fault in [Fault::Session, Fault::Generation, Fault::Owner] {
        // Identity is shared by every observation kind; scroll resolves only after admission.
        let mut a = Drive::new(interim(&source, 7));
        a.scroll_refusal(fault, 7);
    }
}
trait ScrollDrive {
    fn scroll_refusal(&mut self, fault: Fault, session: u64);
}
impl<E: Inspect> ScrollDrive for Drive<E> {
    fn scroll_refusal(&mut self, fault: Fault, _: u64) {
        let mut input = observation(self, "field", Observed::Scroll, "10");
        if let Event::Observed { record, .. } = &mut input {
            match fault {
                Fault::Session => record.session += 1,
                Fault::Generation => record.generation += 1,
                Fault::Owner => record.node_generation += 1,
                _ => unreachable!(),
            }
        }
        let before = self.capture();
        let v = event(&mut self.e, input);
        let after = self.capture();
        unchanged(&before, &after, v).unwrap();
        self.usable();
    }
}

#[test]
pub(super) fn completion_composition_waits_for_completion_and_cancellation_writes_nothing() {
    fn check<E: Inspect>(mut d: Drive<E>, cancelled: bool) {
        let before = d.capture();
        for phase in [
            Phase::Began,
            Phase::Changed,
            if cancelled {
                Phase::Cancelled
            } else {
                Phase::Completed
            },
        ] {
            let mut input = observation(&mut d, "field", Observed::Composition, "composed");
            if let Event::Observed { record, .. } = &mut input {
                record.phase = phase as u32;
            }
            assert_eq!(event(&mut d.e, input), Verdict::Accepted);
            let after = d.capture();
            if phase != Phase::Completed {
                assert_eq!(before.state, after.state);
                assert_eq!(before.scene.header.revision, after.scene.header.revision);
            } else {
                assert_ne!(before.state, after.state);
                assert!(after.scene.header.revision > before.scene.header.revision);
            }
        }
        d.usable();
    }
    for cancel in [false, true] {
        check(Drive::new(interim(SOURCE, 7)), cancel);
    }
}

#[test]
pub(super) fn completion_live_scroll_observation_moves_only_the_interim_container() {
    const SCROLL: &str = "component App\n  state identity = 1\n  state count = 0\n  state draft = \"start\"\n  state visible = true\n  action add\n    count = count + 1\n  view\n    column testId=\"root\"\n      button press=add testId=\"add\"\n        text \"Add\"\n      scroll overflow=\"auto\" width=64 height=32 testId=\"scroll\"\n        text \"content\" height=128\n      text `${count}`\n";
    let mut a = Drive::new(interim(SCROLL, 7));
    let input = observation(&mut a, "scroll", Observed::Scroll, "10");
    assert_eq!(event(&mut a.e, input), Verdict::Accepted);
    let node = node(&mut a.e, "scroll");
    assert_eq!(
        event(
            &mut a.e,
            Event::Scroll {
                node,
                motion: ScrollMotion::By(0.),
                position: None
            }
        ),
        Verdict::Accepted
    );
    match a.e.turns(0).last().unwrap().cause {
        Cause::Event(Event::Scroll {
            position: Some(p), ..
        }) => assert_eq!(p.offset, 10.),
        ref other => panic!("{other:?}"),
    }
    a.usable();
}

#[test]
fn completion_focus_and_navigation_observations_check_identity() {
    fn check<E: Inspect>(make: impl Fn() -> E) {
        for kind in [Observed::Focus, Observed::Navigation] {
            for field in ["session", "generation", "owner", "current"] {
                let mut d = Drive::new(make());
                let mut input = observation(&mut d, "field", kind, "");
                if let Event::Observed { record, .. } = &mut input {
                    match field {
                        "session" => record.session += 1,
                        "generation" => record.generation += 1,
                        "owner" => record.node_generation += 1,
                        "current" => {}
                        _ => unreachable!(),
                    }
                }
                let before = d.capture();
                let verdict = event(&mut d.e, input);
                assert_eq!(
                    verdict,
                    match field {
                        "session" => Verdict::WrongSession,
                        "generation" => Verdict::StaleGeneration,
                        "owner" => Verdict::Dropped,
                        _ => Verdict::Accepted,
                    }
                );
                if field != "current" {
                    unchanged(&before, &d.capture(), verdict).unwrap();
                }
                d.usable();
            }
        }
    }
    check(|| interim(SOURCE, 7));
}

#[test]
pub(super) fn captured_shown_refuses_an_equal_revision_from_another_session_or_construction() {
    let mut target = Drive::new(captured::<false, true>(SOURCE, 7));
    let node = node(&mut target.e, "field");
    let generation = target.shown.item(node).unwrap().node.generation;
    let revision = target.shown.header.revision;
    let current = target.e.shown_identity();
    let text = Event::Text {
        node,
        text: "here".into(),
    };
    for (session, expected) in [(8, Verdict::WrongSession), (7, Verdict::StaleGeneration)] {
        let mut origin = Drive::new(captured::<false, true>(SOURCE, session));
        assert_eq!(origin.shown.header.revision, revision);
        assert_eq!(origin.shown.item(node).unwrap().node.generation, generation);
        let old = origin.e.shown_identity();
        let before = target.capture();
        let turns = target.e.turns(0);
        let verdict = target.e.post_shown(old, revision, generation, text.clone());
        assert_eq!(verdict, expected);
        assert_eq!(target.e.run(), Verdict::Idle);
        unchanged(&before, &target.capture(), verdict).unwrap();
        assert_eq!(target.e.turns(0), turns);
    }
    let raw = Event::Shown {
        revision,
        generation,
        input: Box::new(text.clone()),
    };
    assert_eq!(target.e.post(raw), Verdict::WrongSession);
    let dispatch = |target: &mut Drive<exact_core_engine::CoreEngine>, revision, generation| {
        assert_eq!(
            target
                .e
                .post_shown(current, revision, generation, text.clone()),
            Verdict::Queued,
        );
        target.e.run()
    };
    assert_eq!(
        dispatch(&mut target, revision + 1, generation),
        Verdict::Dropped
    );
    assert_eq!(
        dispatch(&mut target, revision, generation + 1),
        Verdict::Dropped
    );
    assert_eq!(
        dispatch(&mut target, revision, generation),
        Verdict::Accepted
    );
    assert_eq!(target.e.state(&["draft".into()]).unwrap(), [r#""here""#]);
    assert_eq!(press(&mut target.e, "hide"), Verdict::Accepted);
    assert_eq!(
        dispatch(&mut target, revision, generation),
        Verdict::Dropped
    );
}
