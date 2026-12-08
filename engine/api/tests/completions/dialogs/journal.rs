use super::*;
use exact_session::{
    api::{Answer, Op},
    client::Client,
    Started,
};

struct FixedPlatform;

impl exact_scene::text::StyledPlatform for FixedPlatform {
    fn measure(&self, request: &exact_scene::text::Measurement<'_>) -> exact_engine_api::Metrics {
        let text: String = request.runs.iter().map(|r| r.text).collect();
        let size = request.runs.first().map_or(16., |r| r.style.font_size);
        let width = match request.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        exact_engine_api::Platform::measure(&crate::harness::Fixed, &text, size, width)
    }
}

pub(super) fn replay(take_before_reopen: bool) -> Result<(), String> {
    let plan = contract::compile(SOURCE).unwrap().encode();
    let path = tempfile::tempdir().unwrap();
    let Started::New(worker) = exact_session::embed(path.path(), move || {
        let decoded = exact_plan::Plan::decode(&plan).map_err(|e| format!("{e:?}"))?;
        let mut engine = exact_core_engine::CoreEngine::new_origin(
            decoded,
            23,
            exact_core_engine::HostInputs {
                viewport: exact_engine_api::DEFAULT_VIEWPORT,
                platform: Box::new(FixedPlatform),
                column: exact_core_plan::StyleColumn::Web,
            },
            false,
        )?;
        assert!(engine.select_dialog_commands()?);
        Ok(engine)
    })
    .unwrap() else {
        panic!("expected a new session");
    };
    let client = Client::connect(path.path()).unwrap();
    let result = check(&client, take_before_reopen);
    exact_session::close(path.path()).unwrap();
    worker.join();
    result
}

fn check(client: &Client, take_before_reopen: bool) -> Result<(), String> {
    let call = |operation| client.call(operation).map_err(|error| error.message);
    if !matches!(call(Op::Open("/".into()))?, Answer::Opened(Ok(_))) {
        return Err("I2: failed to open the journal's app".into());
    }
    let take = || match call(Op::TakeRevision)? {
        Answer::Revision(Ok(Some(revision))) => Ok(revision),
        other => Err(format!("I2: expected a publication, received {other:?}")),
    };
    let acknowledge = |revision: &Revision| -> Result<Acknowledgement, String> {
        let h = revision.header;
        let stamp = Acknowledgement::new(h.session, h.revision, h.generation);
        if !matches!(
            call(Op::Acknowledge(stamp))?,
            Answer::Verdict(Verdict::Accepted)
        ) {
            return Err("I2: the replay's publisher refused its own revision".into());
        }
        Ok(stamp)
    };
    let press = |id: &str| {
        let find = Op::Sync(exact_engine_api::Question::Find { test_id: id.into() });
        let Answer::Answered(exact_engine_api::Answered::Node(Some(node))) = call(find)? else {
            return Err(format!("I2: expected journal control {id}"));
        };
        if !matches!(
            call(Op::Input(Event::Press { node }))?,
            Answer::Verdict(Verdict::Accepted)
        ) {
            return Err(format!("I2: journal action {id} refused"));
        }
        Ok(())
    };
    let mut shown = Snapshot::default();
    let initial = take()?;
    shown.apply(&initial)?;
    acknowledge(&initial)?;
    press("mount")?;
    let mounted = take()?;
    shown.apply(&mounted)?;
    let old = acknowledge(&mounted)?;
    press("show")?;
    if take_before_reopen {
        take()?;
    }
    if !matches!(call(Op::Reopen(client.checkpoint()))?, Answer::Url(_)) {
        return Err("I2: the journal did not reopen".into());
    }
    let restored = take()?;
    if restored.header.whole != 1 || restored.header.generation == old.generation {
        return Err(
            "I2: replay needs a new whole revision instead of the historical effect".into(),
        );
    }
    let checkpoint = client.checkpoint();
    if !matches!(
        call(Op::Acknowledge(old))?,
        Answer::Verdict(Verdict::StaleGeneration)
    ) {
        return Err("I1: a pre-reopen acknowledgement reached the restored publisher".into());
    }
    if client.checkpoint() != checkpoint {
        return Err("I2: a refused acknowledgement entered the journal".into());
    }
    let mut new = Snapshot::default();
    new.apply(&restored)?;
    acknowledge(&restored)?;
    if new.tables() != shown.tables() {
        return Err("I2: the reconstructed scene differs from the accepted document".into());
    }
    if !matches!(call(Op::TakeRevision)?, Answer::Revision(Ok(None))) {
        return Err("I2: replay left a command to publish again".into());
    }
    press("show")?;
    let effect = take()?;
    if !effect.nodes.is_empty() {
        return Err("I2: a new command after replay needs only its presentation revision".into());
    }
    new.apply(&effect)?;
    acknowledge(&effect)?;
    Ok(())
}

#[test]
fn reopening_the_session_journal_does_not_reissue_an_unpresented_command() {
    for take_before_reopen in [false, true] {
        replay(take_before_reopen).unwrap();
    }
}

#[test]
fn reopening_a_guard_only_checkpoint_replays_an_admitted_field_edit() {
    use exact_engine_api::{Answered, Observation, Question};
    use exact_scene::{Observed, Phase};

    let plan = contract::compile(
        r#"routes nav
  home "/"
  detail "/detail"

component App
  state draft = "start"
  action edit(value: string)
    draft = value
  action guard
    draft = "back"
  view
    column navigationBack="guard"
      button id="guard" press=guard
        text "Back"
      input value=draft input=edit testId="field" aria-label="Draft"
      text draft testId="value"
"#,
    )
    .unwrap()
    .encode();
    let path = tempfile::tempdir().unwrap();
    let Started::New(worker) = exact_session::embed(path.path(), move || {
        let decoded = exact_plan::Plan::decode(&plan).map_err(|e| format!("{e:?}"))?;
        let mut engine = exact_core_engine::CoreEngine::new_origin(
            decoded,
            23,
            exact_core_engine::HostInputs {
                viewport: exact_engine_api::DEFAULT_VIEWPORT,
                platform: Box::new(FixedPlatform),
                column: exact_core_plan::StyleColumn::Web,
            },
            false,
        )?;
        assert!(!engine.select_dialog_commands()?);
        Ok(engine)
    })
    .unwrap() else {
        panic!("expected a new session");
    };
    let client = Client::connect(path.path()).unwrap();
    let result = (|| -> Result<(), String> {
        let call = |op| client.call(op).map_err(|error| error.message);
        let take = || match call(Op::TakeRevision)? {
            Answer::Revision(Ok(Some(revision))) => Ok(revision),
            other => Err(format!("expected a publication, received {other:?}")),
        };
        let publish = || -> Result<Snapshot, String> {
            let revision = take()?;
            let h = revision.header;
            let mut shown = Snapshot::default();
            shown.apply(&revision)?;
            assert!(matches!(
                call(Op::Acknowledge(Acknowledgement::new(
                    h.session,
                    h.revision,
                    h.generation
                )))?,
                Answer::Verdict(Verdict::Accepted)
            ));
            Ok(shown)
        };
        let find = |test_id: &str| match call(Op::Sync(Question::Find {
            test_id: test_id.into(),
        }))? {
            Answer::Answered(Answered::Node(Some(node))) => Ok(node),
            other => Err(format!("expected {test_id}, received {other:?}")),
        };
        assert!(matches!(call(Op::Open("/".into()))?, Answer::Opened(Ok(_))));
        let shown = publish()?;
        let node = find("field")?;
        let value = b"edited".to_vec();
        let record = Observation {
            value_count: value.len() as u32,
            ..Observation::new(
                shown.header.session,
                shown.header.revision,
                shown.header.generation,
                node,
                shown.item(node).unwrap().node.generation,
                1,
                Observed::Value as u32,
                Phase::Completed as u32,
            )
        };
        let edit = Event::Observed { record, value };
        assert!(matches!(
            call(Op::Input(edit.clone()))?,
            Answer::Verdict(Verdict::Accepted)
        ));
        assert!(matches!(
            call(Op::Reopen(client.checkpoint()))?,
            Answer::Url(_)
        ));
        let restored = publish()?;
        let old = shown.header;
        let checkpoint = client.checkpoint();
        assert!(matches!(
            call(Op::Acknowledge(Acknowledgement::new(
                old.session,
                old.revision,
                old.generation
            )))?,
            Answer::Verdict(Verdict::StaleGeneration)
        ));
        assert_eq!(client.checkpoint(), checkpoint);
        let value = find("value")?;
        assert!(matches!(
            call(Op::Sync(Question::Text { node: value }))?,
            Answer::Answered(Answered::Texts(text)) if text == ["edited"]
        ));
        assert_ne!(restored.header.generation, shown.header.generation);
        assert!(matches!(
            call(Op::Input(edit))?,
            Answer::Verdict(Verdict::StaleGeneration)
        ));
        assert!(matches!(
            call(Op::Reopen(client.checkpoint()))?,
            Answer::Url(_)
        ));
        Ok(())
    })();
    exact_session::close(path.path()).unwrap();
    worker.join();
    result.unwrap();
}
