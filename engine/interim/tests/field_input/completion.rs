use super::*;
use exact_engine_images::Imaged;
use exact_scene::{Observed, Phase};

const SOURCE: &str = r#"component App
  state draft = "start"
  state saved = ""
  state edits = 0
  state changes = 0
  state visible = true
  state concealed = true
  state divisor = 1
  state result = 0
  action edit(value: string)
    draft = value
    edits = edits + 1
  action finish(value: string)
    saved = value
    changes = changes + 1
    result = 1 / divisor
  action setDraft
    draft = "B"
  action hide
    visible = false
  action show
    visible = true
  action reveal
    concealed = false
  action conceal
    concealed = true
  action deny
    divisor = 0
  action allow
    divisor = 1
  view
    column
      if visible
        input value=draft READERS TYPE testId="field" aria-label="Field"
      button "Set draft" press=setDraft testId="set"
      button "Hide" press=hide testId="hide"
      button "Show" press=show testId="show"
      button "Reveal" press=reveal testId="reveal"
      button "Conceal" press=conceal testId="conceal"
      button "Deny" press=deny testId="deny"
      button "Allow" press=allow testId="allow"
"#;

enum Door {
    Ordinary(EngineUnderTest, Snapshot),
    Image(Imaged<CapturedInputs<false, true>>),
}

#[derive(Clone, Copy)]
struct Display {
    header: Acknowledgement,
    field: Target,
}

impl Door {
    fn new(image: bool, readers: &str, field_type: &str) -> Self {
        Self::with_fields(image, readers, field_type, 0)
    }

    fn with_fields(image: bool, readers: &str, field_type: &str, additional: usize) -> Self {
        let source = SOURCE
            .replace("READERS", readers)
            .replace("TYPE", field_type);
        let fields = (0..additional)
            .map(|index| {
                format!(
                    "        input change=finish testId=\"extra-{index}\" aria-label=\"Extra\"\n"
                )
            })
            .collect::<String>();
        let source = source.replace(
            "      button \"Set draft\"",
            &format!("{fields}      button \"Set draft\""),
        );
        Self::from_engine(image, engine(&source, RECEIPTS))
    }

    fn from_engine(image: bool, engine: EngineUnderTest) -> Self {
        if image {
            Self::Image(Imaged::new(engine, 7).unwrap())
        } else {
            Self::Ordinary(engine, Snapshot::default())
        }
    }

    fn core(&mut self) -> &mut EngineUnderTest {
        match self {
            Self::Ordinary(engine, _) => engine,
            Self::Image(engine) => &mut engine.engine,
        }
    }

    fn run(&mut self) -> Verdict {
        match self {
            Self::Ordinary(engine, _) => engine.run(),
            Self::Image(engine) => engine.run(),
        }
    }

    fn node(&mut self, id: &str) -> Node {
        let question = Question::Find { test_id: id.into() };
        let found = match self {
            Self::Ordinary(engine, _) => engine.sync(question),
            Self::Image(engine) => engine.sync(question),
        };
        let Answered::Node(Some(node)) = found.unwrap() else {
            panic!("missing {id}");
        };
        node
    }

    fn take(&mut self) -> Acknowledgement {
        match self {
            Self::Ordinary(engine, snapshot) => {
                let revision = engine.take_revision().unwrap().unwrap();
                snapshot.apply(&revision).unwrap();
                let h = snapshot.header;
                Acknowledgement::new(h.session, h.revision, h.generation)
            }
            Self::Image(engine) => {
                let h = engine.take_revision().unwrap().unwrap().header;
                Acknowledgement::new(h.session, h.revision, h.generation)
            }
        }
    }

    fn acknowledge(&mut self, shown: Acknowledgement) {
        let verdict = match self {
            Self::Ordinary(engine, _) => engine.acknowledge(shown),
            Self::Image(engine) => engine.acknowledge(shown),
        };
        assert_eq!(verdict, Verdict::Accepted);
    }

    fn shown(&mut self, header: Acknowledgement, id: &str) -> Display {
        let node = self.node(id);
        let generation = match self {
            Self::Ordinary(_, snapshot) => snapshot.item(node).unwrap().node.generation,
            Self::Image(engine) => {
                engine
                    .scene
                    .producer
                    .snapshot()
                    .item(node)
                    .unwrap()
                    .node
                    .generation
            }
        };
        Display {
            header,
            field: Target::new(header.revision, node, generation),
        }
    }

    fn display(&mut self) -> Display {
        let header = self.take();
        self.acknowledge(header);
        self.shown(header, "field")
    }

    fn publication_pending(&mut self) -> bool {
        match self {
            Self::Ordinary(engine, _) => engine.take_revision().unwrap().is_some(),
            Self::Image(engine) => engine.take_revision().unwrap().is_some(),
        }
    }

    fn press(&mut self, id: &str) {
        let node = self.node(id);
        assert_eq!(self.core().post(Event::Press { node }), Verdict::Queued);
        assert_eq!(self.run(), Verdict::Accepted);
    }

    fn text(&mut self, shown: Display, value: &str) -> Verdict {
        let core = self.core();
        let identity = core.shown_identity();
        assert_eq!(
            core.post_shown(
                identity,
                shown.header.revision,
                shown.field.generation,
                Event::Text {
                    node: shown.field.node,
                    text: value.into(),
                },
            ),
            Verdict::Queued
        );
        self.run()
    }

    fn post(&mut self, record: Observation, value: &str, secure: bool) {
        self.post_observed(record, value.as_bytes().to_vec(), true, secure);
    }

    fn post_completion(
        &mut self,
        shown: Display,
        baseline: &str,
        value: &str,
        wrapped: bool,
        secure: bool,
    ) -> Observation {
        let record = shown.completion(baseline, value);
        self.post_observed(
            record,
            format!("{baseline}{value}").into_bytes(),
            wrapped,
            secure,
        );
        record
    }

    fn post_observed(&mut self, record: Observation, bytes: Vec<u8>, wrapped: bool, secure: bool) {
        let core = self.core();
        let posted = if wrapped {
            core.post_observation(ShownInput::observation(record, bytes, secure))
        } else {
            assert!(!secure, "raw observations have no capture bit");
            core.post(Event::Observed {
                record,
                value: bytes,
            })
        };
        assert_eq!(posted, Verdict::Queued);
    }

    fn complete(&mut self, shown: Display, baseline: &str, value: &str) -> Verdict {
        self.post_completion(shown, baseline, value, true, false);
        self.run()
    }

    fn observe(&mut self, record: Observation, value: &str, secure: bool) -> Verdict {
        self.post(record, value, secure);
        self.run()
    }

    fn state(&mut self) -> Vec<String> {
        self.core()
            .state(&[
                "draft".into(),
                "saved".into(),
                "edits".into(),
                "changes".into(),
            ])
            .unwrap()
    }
}

impl Display {
    fn value(self, value: &str) -> Observation {
        Observation {
            session: self.header.session,
            generation: self.header.generation,
            revision: self.header.revision,
            node: self.field.node,
            node_generation: self.field.generation,
            interaction: 11,
            kind: Observed::Value as u32,
            phase: Phase::Completed as u32,
            value_count: value.len() as u32,
            ..Observation::default()
        }
    }

    fn completion(self, baseline: &str, value: &str) -> Observation {
        Observation {
            value_offset: baseline.len() as u32,
            ..self.value(value)
        }
    }
}

#[test]
fn a_change_only_text_edit_and_a_changed_completion_each_run_change() {
    for image in [false, true] {
        let mut door = Door::new(image, "change=finish", "");
        let shown = door.display();
        assert_eq!(door.text(shown, "B"), Verdict::Accepted);
        assert_eq!(door.state()[1..], ["\"B\"", "0", "1"], "image={image}");
        assert_eq!(door.complete(shown, "start", "B"), Verdict::Accepted);
        assert_eq!(door.state()[1..], ["\"B\"", "0", "2"], "image={image}");
    }
}

fn computed_field(image: bool) -> Door {
    let source = SOURCE
        .replace("value=draft", r#"value=(draft + "")"#)
        .replace(r#"state draft = "start""#, r#"state draft = "A""#)
        .replace("READERS", "input=edit change=finish")
        .replace("TYPE", "");
    Door::from_engine(image, engine(&source, RECEIPTS))
}

#[test]
fn a_computed_field_can_change_back_to_its_displayed_value() {
    for image in [false, true] {
        let mut door = computed_field(image);
        let shown = door.display();
        assert_eq!(door.complete(shown, "A", "B"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"A\"", "\"B\"", "0", "1"]);
        assert!(!door.publication_pending());
        assert_eq!(door.text(shown, "A"), Verdict::Accepted);
        assert_eq!(door.complete(shown, "B", "A"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"A\"", "\"A\"", "1", "2"], "image={image}");
    }
}

#[test]
fn a_computed_field_can_return_to_the_editors_baseline() {
    for image in [false, true] {
        let mut door = computed_field(image);
        let shown = door.display();
        assert_eq!(door.complete(shown, "A", "hello"), Verdict::Accepted);
        assert!(!door.publication_pending());
        assert_eq!(door.text(shown, "x"), Verdict::Accepted);
        let shown = door.display();
        assert_eq!(door.complete(shown, "hello", "hello"), Verdict::Accepted);
        assert_eq!(
            door.state(),
            ["\"x\"", "\"hello\"", "1", "1"],
            "image={image}"
        );
    }
}

fn completion_after_an_observed_edit(kind: Observed, phase: Phase) {
    let mut door = Door::new(false, "input=edit change=finish", "");
    let shown = door.display();
    let record = Observation {
        kind: kind as u32,
        phase: phase as u32,
        ..shown.value("B")
    };
    assert_eq!(door.observe(record, "B", false), Verdict::Accepted);
    assert_eq!(door.state(), ["\"B\"", "\"\"", "1", "0"]);
    let shown = door.display();
    assert_eq!(door.complete(shown, "start", "B"), Verdict::Accepted);
    assert_eq!(door.state(), ["\"B\"", "\"B\"", "1", "1"]);
}

#[test]
fn completion_after_composition_uses_the_editors_starting_text() {
    completion_after_an_observed_edit(Observed::Composition, Phase::Completed);
}

#[test]
fn image_settlement_can_change_back_to_the_published_text_after_composition() {
    let mut door = Door::new(true, "input=edit change=finish", "");
    let shown = door.display();
    let record = Observation {
        kind: Observed::Composition as u32,
        ..shown.value("start")
    };
    assert_eq!(door.observe(record, "start", false), Verdict::Dropped);
    assert_eq!(door.complete(shown, "marked", "start"), Verdict::Accepted);
    assert_eq!(door.state(), ["\"start\"", "\"start\"", "0", "1"]);
}

#[test]
fn completion_after_an_intermediate_value_uses_the_editors_starting_text() {
    completion_after_an_observed_edit(Observed::Value, Phase::Changed);
}

#[test]
fn a_change_only_field_can_return_to_its_first_value_in_a_later_edit() {
    for image in [false, true] {
        let mut door = Door::new(image, "change=finish", "");
        let shown = door.display();
        assert_eq!(door.complete(shown, "start", "hello"), Verdict::Accepted);
        assert_eq!(door.text(shown, "x"), Verdict::Accepted);
        assert_eq!(door.state()[1..], ["\"x\"", "0", "2"]);
        assert_eq!(door.complete(shown, "x", "start"), Verdict::Accepted);
        assert_eq!(door.state()[1..], ["\"start\"", "0", "3"], "image={image}");
    }
}

#[test]
fn an_unchanged_completion_uses_the_editors_app_supplied_value() {
    for image in [false, true] {
        let mut door = computed_field(image);
        let shown = door.display();
        assert_eq!(door.complete(shown, "A", "hello"), Verdict::Accepted);
        door.press("set");
        let shown = door.display();
        assert_eq!(door.text(shown, "x"), Verdict::Accepted);
        let shown = door.display();
        assert_eq!(door.complete(shown, "B", "B"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"x\"", "\"hello\"", "1", "1"]);
    }
}

#[test]
fn a_rebuilt_field_reports_its_own_unchanged_value() {
    for image in [false, true] {
        let mut door = Door::new(image, "input=edit change=finish", "");
        let old = door.display();
        assert_eq!(door.text(old, "B"), Verdict::Accepted);
        door.press("hide");
        let removal = door.take();
        door.acknowledge(removal);
        door.press("show");
        let shown = door.display();
        assert_ne!(
            (shown.field.node, shown.field.generation),
            (old.field.node, old.field.generation)
        );
        assert_eq!(door.complete(shown, "B", "B"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"B\"", "\"\"", "1", "0"]);
    }
}

#[test]
fn completed_value_runs_only_the_selected_reader() {
    for image in [false, true] {
        let mut door = Door::new(image, "input=edit change=finish", "");
        let shown = door.display();
        assert_eq!(door.text(shown, "B"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"B\"", "\"\"", "1", "0"]);
        let shown = door.display();
        let record = door.post_completion(shown, "start", "B", true, false);
        assert_eq!(door.run(), Verdict::Accepted);
        assert_eq!(door.state(), ["\"B\"", "\"B\"", "1", "1"]);
        let turn = door.core().turns(0).pop().unwrap();
        assert_eq!(
            turn.cause,
            Cause::Event(Event::Observed {
                record,
                value: b"startB".to_vec(),
            })
        );
    }
    for (readers, verdict, state) in [
        ("input=edit", Verdict::Accepted, ["\"B\"", "\"\"", "1", "0"]),
        (
            "change=finish",
            Verdict::Accepted,
            ["\"start\"", "\"B\"", "0", "1"],
        ),
        ("", Verdict::CommitRefused, ["\"start\"", "\"\"", "0", "0"]),
    ] {
        let mut door = Door::new(false, readers, "");
        let shown = door.display();
        assert_eq!(door.complete(shown, "start", "B"), verdict, "{readers}");
        assert_eq!(door.state(), state, "{readers}");
    }
    for readers in ["input=edit", ""] {
        // A neighbouring field selects Change for this publication.
        let mut door = Door::with_fields(true, readers, "", 1);
        let shown = door.display();
        assert_eq!(door.complete(shown, "start", "B"), Verdict::Dropped);
        assert_eq!(door.state(), ["\"start\"", "\"\"", "0", "0"]);
    }
}

#[test]
fn unchanged_edits_and_return_after_blur_add_no_change() {
    for image in [false, true] {
        let mut door = Door::new(image, "input=edit change=finish", "");
        let shown = door.display();
        assert_eq!(door.complete(shown, "start", "start"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"start\"", "\"\"", "0", "0"]);
        assert_eq!(door.text(shown, "B"), Verdict::Accepted);
        assert_eq!(door.text(shown, "start"), Verdict::Accepted);
        assert_eq!(door.complete(shown, "start", "start"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"start\"", "\"\"", "2", "0"]);
        assert_eq!(door.text(shown, "B"), Verdict::Accepted);
        let shown = door.display();
        assert_eq!(door.complete(shown, "start", "B"), Verdict::Accepted);
        assert_eq!(door.complete(shown, "B", "B"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"B\"", "\"B\"", "3", "1"]);
    }
}

#[test]
fn field_completion_refuses_foreign_stale_and_retired_targets() {
    for image in [false, true] {
        let mut other = Door::new(image, "change=finish", "");
        let foreign = other.display();
        let mut door = Door::new(image, "change=finish", "");
        let shown = door.display();
        let record = shown.completion("start", "B");
        let stale = Observation {
            generation: record.generation - 1,
            ..record
        };
        let rebound = Observation {
            node_generation: record.node_generation + 1,
            ..record
        };
        for invalid in [foreign.completion("start", "B"), stale, rebound] {
            assert_eq!(door.observe(invalid, "startB", false), Verdict::Dropped);
        }
        door.press("hide");
        assert_eq!(door.observe(record, "startB", false), Verdict::Dropped);
        let removal = door.take();
        door.acknowledge(removal);
        assert_eq!(door.observe(record, "startB", false), Verdict::Dropped);
        assert_eq!(door.state(), ["\"start\"", "\"\"", "0", "0"]);
    }
}

#[test]
fn field_completion_can_use_a_baseline_older_than_the_acknowledged_display() {
    for image in [false, true] {
        let mut door = Door::new(image, "input=edit change=finish", "");
        let shown = door.display();
        door.press("set");
        assert_eq!(door.text(shown, "B"), Verdict::Accepted);
        let shown = door.display();
        assert_eq!(door.complete(shown, "start", "B"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"B\"", "\"B\"", "1", "1"]);
    }
}

#[test]
fn unacknowledged_invalid_and_aborted_completions_leave_the_edit_available() {
    for image in [false, true] {
        let mut door = Door::new(image, "input=edit change=finish", "");
        let shown = door.display();
        assert_eq!(door.text(shown, "B"), Verdict::Accepted);
        let pending = door.take();
        let shown = door.shown(pending, "field");
        let record = shown.completion("start", "B");
        assert_eq!(door.observe(record, "startB", false), Verdict::Dropped);
        door.acknowledge(pending);
        let invalid = Observation {
            value_offset: 6,
            ..record
        };
        assert_eq!(door.observe(invalid, "startB", false), Verdict::Dropped);
        let before = door.core().turns(0).len();
        door.post(record, "startB", false);
        drop(door.core().take_posted().unwrap());
        assert_eq!(door.run(), Verdict::Idle);
        assert_eq!(door.core().turns(0).len(), before);
        assert_eq!(door.state(), ["\"B\"", "\"\"", "1", "0"]);
        assert_eq!(door.observe(record, "startB", false), Verdict::Accepted);
        assert_eq!(door.state(), ["\"B\"", "\"B\"", "1", "1"]);
    }
}

#[test]
fn other_value_phases_and_composition_keep_their_dispatch() {
    for image in [false, true] {
        let mut door = Door::new(image, "input=edit change=finish", "");
        let shown = door.display();
        let mut record = shown.value("B");
        let verdict = if image {
            Verdict::Dropped
        } else {
            Verdict::Accepted
        };
        for phase in [Phase::Began, Phase::Changed, Phase::Cancelled] {
            record.phase = phase as u32;
            assert_eq!(door.observe(record, "B", false), verdict);
        }
        assert_eq!(
            door.state()[2..],
            if image { ["0", "0"] } else { ["2", "0"] }
        );
        record.kind = Observed::Composition as u32;
        for phase in [
            Phase::Began,
            Phase::Changed,
            Phase::Cancelled,
            Phase::Began,
            Phase::Changed,
            Phase::Completed,
        ] {
            record.phase = phase as u32;
            assert_eq!(door.observe(record, "B", false), verdict);
        }
        assert_eq!(
            door.state()[2..],
            if image { ["0", "0"] } else { ["3", "0"] }
        );
    }
}

fn completion_work(seed: bool) {
    for image in [false, true] {
        for retained in [8, 64] {
            let mut door = Door::with_fields(image, "change=finish", "", retained);
            let target = door.display();
            for index in 0..retained {
                let other = door.shown(target.header, &format!("extra-{index}"));
                assert_eq!(door.text(other, "A"), Verdict::Accepted);
            }
            let before = door.core().turns(0).len();
            let start = std::time::Instant::now();
            assert_eq!(door.complete(target, "start", "B"), Verdict::Accepted);
            let baseline = if seed { "start" } else { "B" };
            assert_eq!(door.complete(target, baseline, "B"), Verdict::Accepted);
            let turns = door.core().turns(before as u64);
            let changes = door.state()[3].parse::<usize>().unwrap() - retained;
            let publications = usize::from(door.publication_pending());
            eprintln!("image={image} retained={retained} turns={} changes={changes} publications={publications} elapsed={:?}", turns.len(), start.elapsed());
            assert_eq!(
                (turns.len(), changes, publications),
                (2, 1, 0),
                "one Change and no publication for an unchanged scene"
            );
            assert!(turns[1].writes.is_empty());
        }
    }
}

#[test]
fn a_duplicate_completion_adds_no_change_or_publication() {
    completion_work(false);
}

#[test]
#[should_panic(expected = "one Change and no publication for an unchanged scene")]
fn a_second_change_exceeds_the_completion_work_bound() {
    completion_work(true);
}

fn capture_privacy(lose_capture: bool) {
    for image in [false, true] {
        let mut door = Door::new(
            image,
            "change=finish",
            r#"type=(concealed ? "password" : "text")"#,
        );
        door.display();
        door.press("reveal");
        let shown = door.display();
        for (value, secure) in [("sample-λ", true), ("public-λ", false)] {
            let baseline = "captured-baseline-π";
            door.post_completion(shown, baseline, value, true, secure && !lose_capture);
            assert_eq!(door.run(), Verdict::Accepted);
            let turn = door.core().turns(0).pop().unwrap();
            let Cause::Event(Event::Observed {
                record,
                value: bytes,
            }) = turn.cause
            else {
                panic!("expected a recorded observation");
            };
            let payload = format!("{baseline}{value}");
            let expected = if secure {
                (0, 0, &[][..])
            } else {
                (
                    baseline.len() as u32,
                    value.len() as u32,
                    payload.as_bytes(),
                )
            };
            assert_eq!(
                (record.value_offset, record.value_count, bytes.as_slice()),
                expected,
                "completion capture privacy"
            );
            let write = turn.writes.iter().find(|w| w.slot == "saved").unwrap();
            assert_eq!(write.value.contains(value), !secure);
            assert_eq!(door.state()[1], format!("\"{value}\""));
        }
    }
}

#[test]
fn completed_value_passes_only_its_value_range_to_change() {
    let baseline = "start";
    let value = "entry-λ";
    for image in [false, true] {
        for wrapped in [false, true] {
            let mut door = Door::new(image, "change=finish", "");
            let shown = door.display();
            let record = door.post_completion(shown, baseline, value, wrapped, false);
            assert_eq!(
                door.run(),
                Verdict::Accepted,
                "image={image} wrapped={wrapped}"
            );
            assert_eq!(door.state()[1..], ["\"entry-λ\"", "0", "1"]);
            let turn = door.core().turns(0).pop().unwrap();
            assert_eq!(
                turn.cause,
                Cause::Event(Event::Observed {
                    record,
                    value: format!("{baseline}{value}").into_bytes(),
                })
            );
        }
    }
}

#[test]
fn field_completion_withholds_capture_time_secure_value() {
    capture_privacy(false);
}

#[test]
#[should_panic(expected = "completion capture privacy")]
fn a_lost_capture_bit_exposes_the_completion_value() {
    capture_privacy(true);
}

fn delivery_privacy(image: bool, wrapped: bool, outcome: Verdict) {
    let field_type = if outcome == Verdict::Dropped {
        ""
    } else {
        r#"type=(concealed ? "password" : "text")"#
    };
    let source = SOURCE
        .replace("READERS", "change=finish")
        .replace("TYPE", field_type);
    let mut door = if outcome == Verdict::CommitRefused {
        let app = tempfile::tempdir().unwrap();
        let path = app.path().join("app.contract");
        std::fs::write(&path, source).unwrap();
        let (plan, map) = contract::compile_path_mapped(&path).unwrap();
        let plan = plan.encode();
        let mut engine = prepared_plan(&plan, RECEIPTS, 7);
        engine
            .development_sites(&map.development_table(&plan, app.path()).unwrap())
            .unwrap();
        engine.open("/").unwrap();
        Door::from_engine(image, engine)
    } else {
        Door::from_engine(image, engine(&source, RECEIPTS))
    };
    if outcome != Verdict::Dropped {
        door.press("reveal");
    }
    let shown = door.display();
    if outcome == Verdict::Dropped {
        door.press("hide");
    } else {
        door.press("conceal");
        if outcome == Verdict::CommitRefused {
            door.press("deny");
        }
    }
    let sample = "late-value-λ";
    door.post_completion(shown, "late-baseline-π", sample, wrapped, false);
    assert_eq!(door.run(), outcome);
    let turn = door.core().turns(0).pop().unwrap();
    assert_eq!(turn.verdict, outcome);
    let Cause::Event(Event::Observed { record, value }) = turn.cause else {
        panic!("expected a recorded completion");
    };
    let writes: Vec<_> = turn
        .writes
        .iter()
        .map(|write| write.value.as_str())
        .collect();
    let refusal = door
        .core()
        .detail(turn.index)
        .and_then(|detail| detail.refusal.as_deref());
    assert_eq!(
        (
            record.value_offset,
            record.value_count,
            value.as_slice(),
            refusal
        ),
        (
            0,
            0,
            &[][..],
            (outcome == Verdict::CommitRefused).then_some("secure input was refused"),
        ),
        "delivery privacy in cause and refusal, writes={writes:?}"
    );
    if outcome == Verdict::Accepted {
        assert!(!writes.is_empty());
        assert!(writes.iter().all(|value| *value == "\"•••\""));
        assert!(turn.writes.iter().any(|write| write.slot == "saved"));
        assert_eq!(door.state()[1], format!("\"{sample}\""));
    } else {
        assert!(writes.is_empty());
        assert_eq!(door.state()[1], "\"\"");
        assert_eq!(door.state()[3], "0");
    }
}

macro_rules! delivery_privacy_cases {
    ($($name:ident, $image:expr, $wrapped:expr, $outcome:ident;)*) => {
        $(
            #[test]
            fn $name() {
                delivery_privacy($image, $wrapped, Verdict::$outcome);
            }
        )*
    };
}

delivery_privacy_cases! {
    delivery_privacy_ordinary_wrapped_accepted, false, true, Accepted;
    delivery_privacy_ordinary_raw_accepted, false, false, Accepted;
    delivery_privacy_ordinary_wrapped_refused, false, true, CommitRefused;
    delivery_privacy_ordinary_raw_refused, false, false, CommitRefused;
    delivery_privacy_ordinary_wrapped_retired, false, true, Dropped;
    delivery_privacy_ordinary_raw_retired, false, false, Dropped;
    delivery_privacy_image_wrapped_accepted, true, true, Accepted;
    delivery_privacy_image_raw_accepted, true, false, Accepted;
    delivery_privacy_image_wrapped_refused, true, true, CommitRefused;
    delivery_privacy_image_raw_refused, true, false, CommitRefused;
    delivery_privacy_image_wrapped_retired, true, true, Dropped;
    delivery_privacy_image_raw_retired, true, false, Dropped;
}

#[test]
fn refused_change_does_not_spend_the_completion() {
    for image in [false, true] {
        let mut door = Door::new(image, "change=finish", "");
        let shown = door.display();
        door.press("deny");
        assert_eq!(door.complete(shown, "start", "B"), Verdict::CommitRefused);
        assert_eq!(door.state(), ["\"start\"", "\"\"", "0", "0"]);
        door.press("allow");
        assert_eq!(door.complete(shown, "start", "B"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"start\"", "\"B\"", "0", "1"]);
    }
}

#[test]
fn a_refused_completion_can_retry_after_an_input_updates_the_display() {
    for image in [false, true] {
        let mut door = Door::new(image, "input=edit change=finish", "");
        let shown = door.display();
        assert_eq!(door.text(shown, "B"), Verdict::Accepted);
        let shown = door.display();
        door.press("deny");
        assert_eq!(door.complete(shown, "start", "B"), Verdict::CommitRefused);
        assert_eq!(door.state(), ["\"B\"", "\"\"", "1", "0"]);
        assert!(door.core().turns(0).last().unwrap().writes.is_empty());
        door.press("allow");
        assert_eq!(door.complete(shown, "start", "B"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"B\"", "\"B\"", "1", "1"]);
    }
}

#[test]
fn a_superseded_completion_holds_no_value_after_its_field_became_public() {
    for image in [false, true] {
        for wrapped in [false, true] {
            let mut door = Door::new(
                image,
                "change=finish",
                r#"type=(concealed ? "password" : "text")"#,
            );
            let concealed = door.display();
            let reveal = door.node("reveal");
            assert_eq!(
                door.core().post(Event::Press { node: reveal }),
                Verdict::Queued
            );
            door.post_completion(concealed, "late-baseline-π", "late-value-λ", wrapped, false);
            assert_eq!(door.run(), Verdict::Accepted);
            let revealed = door.take();
            door.acknowledge(revealed);
            assert_eq!(
                door.run(),
                Verdict::Dropped,
                "image={image} wrapped={wrapped}"
            );
            let turn = door.core().turns(0).pop().unwrap();
            let Cause::Event(Event::Observed { record, value }) = turn.cause else {
                panic!("expected a recorded completion");
            };
            assert_eq!(
                (record.value_offset, record.value_count, value.as_slice()),
                (0, 0, &[][..]),
                "image={image} wrapped={wrapped}"
            );
            assert!(turn.writes.is_empty());
            assert_eq!(door.state()[1], "\"\"");
        }
    }
}

#[test]
fn completion_after_text_during_an_unacknowledged_revision() {
    let source = SOURCE
        .replace("READERS", "input=edit change=finish")
        .replace("TYPE", "")
        .replace(
            "      button \"Set draft\"",
            "      input type=(concealed ? \"password\" : \"text\") testId=\"other\" aria-label=\"Other\"\n      button \"Set draft\"",
        );
    let mut door = Door::from_engine(false, engine(&source, RECEIPTS));
    let shown = door.display();
    door.press("reveal");
    let unrelated = door.take();
    assert_eq!(door.text(shown, "B"), Verdict::Accepted);
    door.acknowledge(unrelated);
    let edited = door.display();
    assert_eq!(door.complete(edited, "start", "B"), Verdict::Accepted);
    assert_eq!(door.state(), ["\"B\"", "\"B\"", "1", "1"]);
}

#[test]
fn a_refused_first_completion_retries_with_the_editors_baseline() {
    for image in [false, true] {
        let mut door = Door::new(image, "change=finish", "");
        let shown = door.display();
        door.press("deny");
        assert_eq!(door.complete(shown, "start", "B"), Verdict::CommitRefused);
        door.press("allow");
        door.press("set");
        let set = door.display();
        assert_eq!(door.complete(set, "start", "B"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"B\"", "\"B\"", "0", "1"], "image={image}");
    }
}

#[test]
fn app_write_can_replace_the_editors_baseline_without_an_extra_change() {
    for image in [false, true] {
        let mut door = Door::new(image, "input=edit change=finish", "");
        let shown = door.display();
        assert_eq!(door.text(shown, "scratch"), Verdict::Accepted);
        door.press("set");
        let shown = door.display();
        assert_eq!(door.complete(shown, "B", "B"), Verdict::Accepted);
        assert_eq!(door.state(), ["\"B\"", "\"\"", "1", "0"], "image={image}");
    }
}

#[test]
fn app_write_can_replace_the_editors_baseline_without_missing_a_change() {
    for image in [false, true] {
        let mut door = Door::new(image, "input=edit change=finish", "");
        let shown = door.display();
        assert_eq!(door.text(shown, "scratch"), Verdict::Accepted);
        door.press("set");
        let shown = door.display();
        assert_eq!(door.complete(shown, "B", "start"), Verdict::Accepted);
        assert_eq!(
            door.state(),
            ["\"B\"", "\"start\"", "1", "1"],
            "image={image}"
        );
    }
}

#[test]
fn an_empty_editor_baseline_differs_from_the_same_value_the_app_published() {
    for image in [false, true] {
        let mut door = Door::new(image, "change=finish", "");
        let shown = door.display();
        assert_eq!(door.complete(shown, "", "start"), Verdict::Accepted);
        assert_eq!(door.state()[1..], ["\"start\"", "0", "1"], "image={image}");
    }
}

#[test]
fn canonically_equivalent_editor_values_with_different_bytes_run_change() {
    for image in [false, true] {
        let mut door = Door::new(image, "change=finish", "");
        let shown = door.display();
        let value = "e\u{301}";
        assert_eq!(door.complete(shown, "é", value), Verdict::Accepted);
        assert_eq!(
            door.state()[1..],
            [format!("\"{value}\""), "0".into(), "1".into()]
        );
    }
}

fn malformed_completion(offset: u32, count: u32, bytes: &[u8]) {
    for image in [false, true] {
        for wrapped in [false, true] {
            let mut door = Door::new(image, "change=finish", "");
            let shown = door.display();
            let record = Observation {
                value_offset: offset,
                value_count: count,
                ..shown.value("")
            };
            door.post_observed(record, bytes.to_vec(), wrapped, false);
            assert_eq!(
                door.run(),
                Verdict::Dropped,
                "image={image} wrapped={wrapped}"
            );
            assert!(door.core().turns(0).last().unwrap().writes.is_empty());
            assert_eq!(door.state()[1..], ["\"\"", "0", "0"]);
        }
    }
}

#[test]
fn a_completion_with_trailing_bytes_is_dropped() {
    malformed_completion(1, 1, b"aBc");
}

#[test]
fn a_completion_with_a_non_utf8_baseline_is_dropped() {
    malformed_completion(1, 1, b"\xffB");
}

#[test]
fn a_completion_with_a_non_utf8_value_is_dropped() {
    malformed_completion(1, 1, b"a\xff");
    malformed_completion(1, 1, "λ".as_bytes());
}

#[test]
fn a_completion_with_a_range_outside_its_bytes_is_dropped() {
    malformed_completion(3, 0, b"aB");
    malformed_completion(1, 2, b"aB");
}
