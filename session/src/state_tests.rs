#![allow(unexpected_cfgs)]

use super::*;
use exact_engine_api::{Acknowledgement, Viewport};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GenerationSeed {
    KeepStamp,
    LookupArchiveTwice,
}

pub(super) enum AuthorizationStep {
    Held,
    Compare,
    Archive,
    ArchivedGeneration,
}

fn reissue(state: &mut State<exact_engine_interim::Interim>) -> (Vec<Seen>, Vec<Seen>) {
    let checkpoint = state.checkpoint();
    let open = |state: &mut State<exact_engine_interim::Interim>| {
        assert!(matches!(
            state.handle(Op::Open("/".into())),
            Ok(Answer::Opened(Ok(_)))
        ));
        let Answer::Work(work) = state.handle(Op::TakeWork).unwrap() else {
            panic!("the session did not return its work");
        };
        work
    };
    let old = open(state);
    assert!(matches!(
        state.handle(Op::Reopen(checkpoint)),
        Ok(Answer::Url(_))
    ));
    (old, open(state))
}

fn answer(
    state: &mut State<exact_engine_interim::Interim>,
    capability: &CapabilityInfo,
) -> Verdict {
    let answer = Op::Answer {
        capability: capability.clone(),
        reply: Reply::Response {
            status: 200,
            headers: vec![],
            body: b"[]".to_vec(),
        },
    };
    let Answer::Verdict(verdict) = state.handle(answer).unwrap() else {
        panic!("Answer did not give a verdict");
    };
    verdict
}

fn abandoned_answer(seed: Option<GenerationSeed>) -> Result<(), Verdict> {
    let mut state = State::new(make().unwrap(), Box::new(make), None, String::new());
    state.generation_seed = seed;
    let (old, current) = reissue(&mut state);
    assert_eq!(old[0].capability.ticket, current[0].capability.ticket);
    let verdict = answer(&mut state, &old[0].capability);
    match verdict {
        Verdict::StaleGeneration => Ok(()),
        other => Err(other),
    }
}

#[test]
fn an_abandoned_generation_is_refused() {
    assert_eq!(abandoned_answer(None), Ok(()));
}

#[test]
fn serialized_reply_with_a_legacy_owner_is_refused() {
    let mut state = State::new(make().unwrap(), Box::new(make), None, String::new());
    let (_, work) = reissue(&mut state);
    let current = &work[0].capability;
    let mut legacy = serde_json::to_value(current).unwrap();
    legacy["owner"] = 0.into();
    let legacy = serde_json::from_value(legacy).unwrap();
    let before = state.checkpoint();
    let turns = state.turns();
    assert_eq!(answer(&mut state, &legacy), Verdict::OwnerGone);
    assert_eq!(state.checkpoint(), before);
    assert_eq!(state.turns(), turns);
    assert!(state.books.outstanding.contains(&current.ticket));
    assert_eq!(answer(&mut state, current), Verdict::Accepted);
}

#[test]
fn seeded_restore_that_keeps_the_stamp_accepts_the_abandoned_reply() {
    let result = abandoned_answer(Some(GenerationSeed::KeepStamp));
    println!(
        "abandoned reply must be refused as StaleGeneration, but the seed returned {result:?}"
    );
    assert_eq!(result, Err(Verdict::Accepted));
}

fn requests(count: usize, seed: Option<GenerationSeed>) -> exact_engine_interim::Compiled {
    use std::fmt::Write;
    let mut source = r#"
shape Item
  title: string

source load(id: string) as shape Item[]
  url "https://fixture.example/{id}"

component App
"#
    .to_owned();
    for i in 0..count {
        writeln!(
            source,
            "  resource items{i} = load(\"{i}\") as shape Item[] else empty()"
        )
        .unwrap();
    }
    source.push_str("  view\n    column\n");
    for i in 0..count {
        writeln!(
            source,
            "      for item in items{i} key=item.title\n        text item.title"
        )
        .unwrap();
    }
    let dir = std::env::temp_dir().join(format!(
        "exs-generation-{count}-{seed:?}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let app = dir.join("app.contract");
    std::fs::write(&app, source).unwrap();
    let compiled = exact_engine_interim::Compiled::new(&app);
    std::fs::remove_dir_all(dir).unwrap();
    compiled.unwrap()
}

fn compare_answers(
    count: usize,
    seed: Option<GenerationSeed>,
) -> Result<(), (&'static str, [usize; 4])> {
    let app = requests(count, seed);
    let make = move || exact_engine_interim::Interim::compiled(&app, 7);
    let mut state = State::new(make().unwrap(), Box::new(make), None, String::new());
    state.generation_seed = seed;
    let (old, current) = reissue(&mut state);
    assert_eq!(
        (old.len(), current.len()),
        (count, count),
        "admitted releases"
    );
    assert_eq!(state.books.outstanding.len(), count);
    let (old, current) = (&old[0].capability, &current[0].capability);
    let foreign = CapabilityInfo {
        session: 8,
        ..current.clone()
    };
    let unknown = CapabilityInfo {
        ticket: current.ticket + count as u64,
        ..current.clone()
    };
    for (kind, capability, verdict, bound) in [
        ("abandoned", old, Verdict::StaleGeneration, [1, 1, 1, 1]),
        (
            "unknown",
            &unknown,
            Verdict::UnknownCapability,
            [1, 0, 1, 0],
        ),
        ("foreign", &foreign, Verdict::WrongSession, [1, 0, 1, 1]),
        ("current", current, Verdict::Accepted, [1, 1, 0, 0]),
        ("spent", current, Verdict::Consumed, [1, 1, 0, 0]),
    ] {
        state.authorization_counts.set([0; 4]);
        let turns = state.turns();
        let start = std::time::Instant::now();
        let observed = answer(&mut state, capability);
        let elapsed = start.elapsed();
        let observed_work = state.authorization_counts.get();
        let ran = state.turns() - turns;
        println!("{count} releases: {kind} {observed:?}, held/comparison/archive/archived generation {observed_work:?}, {ran} turns, {elapsed:?}");
        assert_eq!(observed, verdict);
        if verdict == Verdict::StaleGeneration {
            assert_eq!(ran, 0);
            assert!(state.work.is_empty() && state.cancelled.is_empty());
            assert_eq!(state.books.outstanding.len(), count);
        }
        if observed_work != bound {
            return Err((kind, observed_work));
        }
    }
    Ok(())
}

#[test]
fn answer_authorization_counts_held_and_archived_lookups() {
    for count in [8, 64] {
        assert_eq!(compare_answers(count, None), Ok(()));
    }
}

#[test]
fn seeded_repeated_archive_lookup_exceeds_the_answer_bound() {
    for count in [8, 64] {
        assert_eq!(
            compare_answers(count, Some(GenerationSeed::LookupArchiveTwice)),
            Err(("abandoned", [1, 1, 2, 1]))
        );
    }
}

fn make() -> Result<exact_engine_interim::Interim, String> {
    exact_engine_interim::Interim::new(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.contract"),
        7,
    )
}
fn captured_presentation(seed: bool) {
    let mut state = State::new(make().unwrap(), Box::new(make), None, String::new());
    state.ignore_cursor = seed;
    state.handle(Op::Open("/".into())).unwrap();
    let checkpoint = state.checkpoint();
    state
        .handle(Op::Resize(Viewport {
            width: 320.,
            height: 568.,
            font: 21.,
        }))
        .unwrap();
    state.handle(Op::TakeRevision).unwrap();
    state.handle(Op::Reopen(checkpoint.clone())).unwrap();
    assert_eq!(state.checkpoint(), checkpoint);
    let Answer::Revision(Ok(Some(r))) = state.handle(Op::TakeRevision).unwrap() else {
        panic!("a later take made a revision in flight at capture");
    };
    assert!(
        r.nodes.iter().any(|n| n.width == 390.),
        "a later resize changed the captured viewport"
    );
    assert!(matches!(
        state.handle(Op::Acknowledge(Acknowledgement::new(
            r.header.session,
            r.header.revision,
            r.header.generation
        ))),
        Ok(Answer::Verdict(Verdict::Accepted))
    ));
}
#[test]
fn capture_restores_only_its_presentation_prefix() {
    captured_presentation(false);
}
#[test]
fn seeded_replay_ignores_the_presentation_cursor() {
    assert!(std::panic::catch_unwind(|| captured_presentation(true)).is_err());
}

#[test]
fn failure_kinds_survive_record_text_and_checkpoint_replay() {
    use exact_engine_api::FailureKind;
    let mut checkpoints = std::collections::BTreeSet::new();
    for kind in [
        FailureKind::Network,
        FailureKind::Timeout,
        FailureKind::Refused,
        FailureKind::Status,
        FailureKind::Decode,
    ] {
        let mut state = State::new(make().unwrap(), Box::new(make), None, String::new());
        state.handle(Op::Open("/".into())).unwrap();
        let Answer::Work(work) = state.handle(Op::TakeWork).unwrap() else {
            panic!("work");
        };
        let reply = Reply::Failed {
            kind,
            message: "fixture failure".into(),
        };
        let op = Op::Answer {
            capability: work[0].capability.clone(),
            reply,
        };
        let mut text = vec![];
        api::send(&mut text, &op).unwrap();
        assert!(String::from_utf8(text.clone())
            .unwrap()
            .contains(&format!("\"kind\":\"{kind:?}\"")));
        let op: Op = api::receive(&mut std::io::Cursor::new(text))
            .unwrap()
            .unwrap();
        assert!(matches!(
            state.handle(op),
            Ok(Answer::Verdict(Verdict::Accepted))
        ));
        assert!(format!("{:?}", state.journal.last().unwrap()).contains(&format!("kind: {kind:?}")));
        let checkpoint = state.checkpoint();
        assert!(checkpoints.insert(checkpoint.clone()));
        assert!(matches!(
            state.handle(Op::Reopen(checkpoint)),
            Ok(Answer::Url(_))
        ));
    }
}

/// A copy of the notes app's sources in `/tmp`, so an edit leaves the tree alone.
fn copied(name: &str) -> std::path::PathBuf {
    let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes");
    let app = std::path::PathBuf::from(format!("/tmp/exs-state-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    for file in ["app.contract", "app.forma"] {
        std::fs::copy(from.join(file), app.join(file)).unwrap();
    }
    app
}

/// Open the copy, edit its token, and reopen the checkpoint before the edit.
fn reopened_before_an_edit(
    name: &str,
    acts_for_app: bool,
    outside: bool,
) -> Result<Answer, Refused> {
    let app = copied(name);
    let made = app.join("app.contract");
    let make = move || exact_engine_interim::Interim::new(&made, 7);
    let mut state = State::new(
        make().unwrap(),
        Box::new(make),
        acts_for_app.then_some(&*app),
        String::new(),
    );
    state.handle(Op::Open("/".into())).unwrap();
    let before = state.checkpoint();
    let (name, value) = ("note.ink".to_string(), "#b91c1c".to_string());
    let edited = state
        .handle(Op::Sync(Question::SetToken { name, value }))
        .unwrap();
    assert!(matches!(edited, Answer::Answered(_)) && state.checkpoint() != before);
    if outside {
        std::fs::write(app.join("app.forma"), "forma notes\n").unwrap();
    }
    let reopened = state.handle(Op::Reopen(before));
    let _ = std::fs::remove_dir_all(&app);
    reopened
}

#[test]
fn a_reopen_across_an_edit_is_refused_when_the_session_keeps_no_copy_of_the_app() {
    let reopened = reopened_before_an_edit("none", false, false);
    assert!(
        matches!(reopened, Err(r) if r.code == Code::NotReproduced && r.message.contains("no copy"))
    );
}

#[test]
fn a_reopen_is_refused_when_the_design_file_changed_outside_the_session() {
    let reopened = reopened_before_an_edit("outside", true, true);
    assert!(
        matches!(reopened, Err(r) if r.code == Code::NotReproduced && r.message.contains("outside"))
    );
    assert!(matches!(
        reopened_before_an_edit("kept", true, false),
        Ok(Answer::Url(_))
    ));
}

/// A refused input moves nothing (LLP 1172.005 E12): the session stands at the checkpoint
/// before it, shows the same scene, and takes the next input. The routed fixture's `refused`
/// pushes a URL with a query parameter no route declares.
#[test]
fn a_refused_input_leaves_the_session_at_its_checkpoint() {
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/routes");
    let made = app.join("app.contract");
    let make = move || exact_engine_interim::Interim::new(&made, 7);
    let mut state = State::new(make().unwrap(), Box::new(make), None, String::new());
    state.handle(Op::Open("/items/1".into())).unwrap();
    let press = |state: &mut State<_>, id: &str| {
        let Ok(Answer::Answered(Answered::Node(Some(node)))) =
            state.handle(Op::Sync(Question::Find { test_id: id.into() }))
        else {
            panic!("no node `{id}`");
        };
        match state.handle(Op::Input(Event::Press { node })) {
            Ok(Answer::Verdict(v)) => v,
            other => panic!("{other:?}"),
        }
    };
    let (before, scene) = (state.checkpoint(), state.engine.walk().unwrap());
    assert_eq!(press(&mut state, "refused"), Verdict::CommitRefused);
    assert_eq!(state.checkpoint(), before);
    assert!(
        state.engine.walk().unwrap() == scene,
        "the refused turn changed the scene"
    );
    assert_eq!(press(&mut state, "increment"), Verdict::Accepted);
    assert_ne!(state.checkpoint(), before);
    assert!(matches!(
        state.handle(Op::Reopen(before.clone())),
        Ok(Answer::Url(_))
    ));
    assert_eq!(state.checkpoint(), before);
}

fn exact_session_engine_initial<E>(make: &dyn crate::EngineMaker<E>) -> E {
    make.make_with_overlays(&contract::CompileOverlays::default())
        .unwrap()
}

struct EditApp(std::path::PathBuf);
impl Drop for EditApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hostless_edit_app(name: &str) -> (EditApp, State<exact_engine_interim::Interim>) {
    let path = std::env::temp_dir().join(format!("hostless-{name}-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let temp = EditApp(path);
    let app = temp.0.canonicalize().unwrap();
    let entry = app.join("app.contract");
    std::fs::write(
        &entry,
        "component App\n  view\n    text \"A\" testId=\"x\" color=\"note.ink\"\n",
    )
    .unwrap();
    std::fs::write(
        app.join("app.forma"),
        "forma edit\n\ntheme\n  note.ink = #111111  scheme=fixed\n",
    )
    .unwrap();
    let make = crate::OverlayMaker(move |overlays: &contract::CompileOverlays| {
        exact_engine_interim::Interim::new_in(&mut overlays.to_ctx(), &entry, 7)
    });
    let engine = exact_session_engine_initial(&make);
    let mut state = State::new(engine, Box::new(make), Some(&app), String::new());
    assert!(matches!(
        state.handle(Op::Open("/".into())).unwrap(),
        Answer::Opened(Ok(_))
    ));
    (temp, state)
}

fn edit_opacity(value: &str) -> Op {
    Op::SetStyle {
        test_id: "x".into(),
        property: "opacity".into(),
        value: value.into(),
    }
}

#[test]
fn a_second_hostless_edit_uses_the_externally_saved_preimage() {
    let (app, mut state) = hostless_edit_app("preimage");
    let path = app.0.join("app.contract");
    assert!(matches!(
        state.handle(edit_opacity("0.8")).unwrap(),
        Answer::StyleSet(Ok(_))
    ));
    let saved = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\"A\"", "\"B\"");
    std::fs::write(&path, &saved).unwrap();
    let Answer::StyleSet(Ok(diff)) = state.handle(edit_opacity("0.7")).unwrap() else {
        panic!("the second edit must accept the current source");
    };
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        saved.replace("0.8", "0.7")
    );
    assert!(diff.iter().all(|line| line.contains("\"B\"")));
}

#[test]
fn a_refused_hostless_style_edit_leaves_the_saved_token_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let (app, mut state) = hostless_edit_app("two-files");
    let source = app.0.join("app.contract");
    let design = app.0.join("app.forma");
    let accepted = state
        .handle(Op::Sync(Question::SetToken {
            name: "note.ink".into(),
            value: "#222222".into(),
        }))
        .unwrap();
    assert!(matches!(accepted, Answer::Answered(_)), "{accepted:?}");
    let before = state.checkpoint();
    let source_bytes = std::fs::read(&source).unwrap();
    let design_bytes = std::fs::read(&design).unwrap();
    assert!(String::from_utf8_lossy(&design_bytes).contains("#222222"));
    let permissions = std::fs::metadata(&source).unwrap().permissions();
    std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o444)).unwrap();
    let refused = state.handle(edit_opacity("0.8")).unwrap();
    std::fs::set_permissions(&source, permissions).unwrap();
    assert!(
        matches!(refused, Answer::StyleSet(Err(ref error)) if error.message.contains("app.contract")),
        "{refused:?}"
    );
    assert_eq!(std::fs::read(&source).unwrap(), source_bytes);
    assert_eq!(std::fs::read(&design).unwrap(), design_bytes);
    assert_eq!(state.checkpoint(), before);
}

#[test]
fn a_hostless_edit_aborts_if_the_checked_source_changes_during_replay() {
    let (app, mut state) = hostless_edit_app("late-preimage");
    let path = app.0.join("app.contract");
    let external = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\"A\"", "\"B\"");
    let saved = external.clone();
    let source = path.canonicalize().unwrap();
    state.make = Box::new(crate::OverlayMaker(
        move |overlays: &contract::CompileOverlays| {
            std::fs::write(&source, &external).unwrap();
            exact_engine_interim::Interim::new_in(&mut overlays.to_ctx(), &source, 7)
        },
    ));
    let prior = state.checkpoint();
    let refused = state.handle(edit_opacity("0.7")).unwrap();
    assert!(
        matches!(refused, Answer::StyleSet(Err(ref error)) if error.message.contains("source changed since this edit was checked")),
        "{refused:?}"
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), saved);
    assert_eq!(state.checkpoint(), prior);
}

#[test]
fn ordering_hostless_style_refuses_an_external_save_after_a_board_edit() {
    let app = copied("style-after-board");
    let design = app.join("app.forma");
    let mut original = std::fs::read_to_string(&design).unwrap();
    original.push_str("  note.other = #6b7280  scheme=fixed\n");
    std::fs::write(&design, original).unwrap();
    let made = app.join("app.contract");
    let make = crate::OverlayMaker(move |overlays: &contract::CompileOverlays| {
        exact_engine_interim::Interim::new_in(&mut overlays.to_ctx(), &made, 7)
    });
    let mut state = State::new(
        exact_session_engine_initial(&make),
        Box::new(make),
        Some(&app),
        String::new(),
    );
    state.board_config = Some((
        app.join(".exact/board"),
        exact_session_host::Hosts::default(),
    ));
    let edited = state
        .studio(
            exact_studio::api::Op::Edit {
                token: "note.ink".into(),
                value: "#b91c1c".into(),
            },
            None,
        )
        .unwrap();
    assert!(matches!(edited, Answer::Studio(Ok(_))), "{edited:?}");
    let checkpoint = state.checkpoint();
    let source = app.join("app.contract");
    let before = std::fs::read(&source).unwrap();
    let saved = std::fs::read_to_string(&design).unwrap();
    let external = saved.replace("#6b7280", "#6b7281");
    assert_ne!(external, saved, "fixture must change another paint value");
    std::fs::write(&design, &external).unwrap();
    let answer = state.handle(Op::SetStyle {
        test_id: "title".into(),
        property: "opacity".into(),
        value: "0.5".into(),
    });
    let after = state.checkpoint();
    let source_after = std::fs::read(&source).unwrap();
    let design_after = std::fs::read_to_string(&design).unwrap();
    std::fs::remove_dir_all(app).unwrap();
    assert!(
        matches!(answer, Ok(Answer::StyleSet(Err(ref refusal))) if refusal.message.contains("app.forma")),
        "{answer:?}"
    );
    assert_eq!(after, checkpoint);
    assert_eq!(source_after, before);
    assert_eq!(design_after, external);
}

#[test]
fn awaited_hostless_reopen_reports_the_two_file_write_gap() {
    use std::os::unix::fs::PermissionsExt;

    let app = copied("two-file-reopen");
    let source = app.join("app.contract");
    let design = app.join("app.forma");
    let opened_design = std::fs::read(&design).unwrap();
    let entry = source.clone();
    let make = crate::OverlayMaker(move |overlays: &contract::CompileOverlays| {
        exact_engine_interim::Interim::new_in(&mut overlays.to_ctx(), &entry, 7)
    });
    let engine = exact_session_engine_initial(&make);
    let mut state = State::new(engine, Box::new(make), Some(&app), String::new());
    state.handle(Op::Open("/".into())).unwrap();
    let checkpoint = state.checkpoint();
    let token = state
        .handle(Op::Sync(Question::SetToken {
            name: "note.ink".into(),
            value: "#b91c1c".into(),
        }))
        .unwrap();
    assert!(matches!(token, Answer::Answered(_)), "{token:?}");
    let typed = state
        .handle(Op::SetStyle {
            test_id: "title".into(),
            property: "opacity".into(),
            value: "0.5".into(),
        })
        .unwrap();
    assert!(matches!(typed, Answer::StyleSet(Ok(_))), "{typed:?}");
    let edited = state.checkpoint();
    let saved_source = std::fs::read(&source).unwrap();
    let saved_design = std::fs::read(&design).unwrap();
    assert_ne!(saved_design, opened_design);

    std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o444)).unwrap();
    if std::fs::OpenOptions::new()
        .write(true)
        .open(&source)
        .is_ok()
    {
        std::fs::remove_dir_all(app).unwrap();
        eprintln!(
            "This account can write read-only files. The two-file reopen needs a denied write."
        );
        return;
    }
    let refused = state.handle(Op::Reopen(checkpoint));
    let after_source = std::fs::read(&source).unwrap();
    let after_design = std::fs::read(&design).unwrap();
    std::fs::remove_dir_all(app).unwrap();
    assert!(
        matches!(refused, Err(ref refusal) if refusal.code == Code::NotReproduced),
        "{refused:?}"
    );
    assert_eq!(state.checkpoint(), edited);
    assert_eq!(after_source, saved_source);
    assert_eq!(after_design, opened_design);
    eprintln!("Awaited two-file reopen: the design was restored before the source write refused.");
}

#[test]
fn a_serialized_reply_belongs_to_one_construction() {
    let mut first = State::new(make().unwrap(), Box::new(make), None, String::new());
    let mut second = State::new(make().unwrap(), Box::new(make), None, String::new());
    for state in [&mut first, &mut second] {
        state.handle(Op::Open("/".into())).unwrap();
    }
    let [old] = take_work(&mut first).try_into().unwrap();
    let [new] = take_work(&mut second).try_into().unwrap();
    let bytes = serde_json::to_vec(&old.capability).unwrap();
    let saved = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(old.capability.session, new.capability.session);
    assert_eq!(old.capability.ticket, new.capability.ticket);
    let before = second.checkpoint();
    assert_eq!(answer(&mut second, &saved), Verdict::StaleGeneration);
    assert_eq!(second.checkpoint(), before);
    assert_eq!(answer(&mut second, &new.capability), Verdict::Accepted);
}

fn take_work(state: &mut State<exact_engine_interim::Interim>) -> Vec<Seen> {
    let Answer::Work(work) = state.handle(Op::TakeWork).unwrap() else {
        panic!("the session did not return work");
    };
    work
}

#[test]
fn a_duplicate_delivery_leaves_the_checkpoint_and_journal_unchanged() {
    let mut state = State::new(make().unwrap(), Box::new(make), None, String::new());
    state.handle(Op::Open("/".into())).unwrap();
    let [work] = take_work(&mut state).try_into().unwrap();
    assert_eq!(answer(&mut state, &work.capability), Verdict::Accepted);
    let checkpoint = state.checkpoint();
    let turns = state.turns();
    let duplicate = Reply::Response {
        status: 200,
        headers: vec![],
        body: vec![0; 1024 * 1024],
    };
    let result = state
        .handle(Op::Answer {
            capability: work.capability,
            reply: duplicate,
        })
        .unwrap();
    assert!(matches!(result, Answer::Verdict(Verdict::Consumed)));
    assert_eq!(
        state.checkpoint(),
        checkpoint,
        "a duplicate moved the checkpoint"
    );
    assert_eq!(state.turns(), turns, "a duplicate entered the journal");
    state.handle(Op::Reopen(checkpoint)).unwrap();
}

#[test]
fn a_legacy_owner_reoffers_the_current_release_once() {
    let mut state = State::new(make().unwrap(), Box::new(make), None, String::new());
    state.handle(Op::Open("/".into())).unwrap();
    let [current] = take_work(&mut state).try_into().unwrap();
    let mut legacy = serde_json::to_value(&current.capability).unwrap();
    legacy["owner"] = 0.into();
    legacy["generation"] = 1.into();
    let legacy = serde_json::from_value(legacy).unwrap();
    let before = state.checkpoint();
    assert_eq!(answer(&mut state, &legacy), Verdict::OwnerGone);
    assert_eq!(take_work(&mut state), [current.clone()]);
    assert_eq!(answer(&mut state, &legacy), Verdict::OwnerGone);
    assert!(take_work(&mut state).is_empty());
    assert_eq!(state.checkpoint(), before);
    assert_eq!(answer(&mut state, &current.capability), Verdict::Accepted);
}

type CapturedEngine =
    exact_engine_interim::Interim<exact_engine_interim::CapturedInputs<true, true>>;

fn clock_app(name: &str) -> (EditApp, State<CapturedEngine>) {
    clock_fixture(
        name,
        r#"component App
  state count = 0
  action add
    count = count + 1
  task ticking mount
    every(10, add)
  view
    button testId="x" press=add
      text "Timer"
"#,
    )
}

fn clock_fixture(name: &str, source: &str) -> (EditApp, State<CapturedEngine>) {
    let path = std::env::temp_dir().join(format!("hostless-clock-{name}-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let temp = EditApp(path);
    let app = temp.0.canonicalize().unwrap();
    let entry = app.join("app.contract");
    std::fs::write(&entry, source).unwrap();
    let make = move || CapturedEngine::from_captured_app(&entry, 7);
    let mut state = State::new(make().unwrap(), Box::new(make), Some(&app), String::new());
    assert!(matches!(
        state.handle(Op::Open("/".into())).unwrap(),
        Answer::Opened(Ok(_))
    ));
    (temp, state)
}

fn clock_input(
    state: &mut State<CapturedEngine>,
    arm: exact_engine_api::ArmedDeadline,
    now_ms: f64,
) -> Verdict {
    use exact_engine_api::Deadlines;
    let posted = state.engine.post_deadline(arm, now_ms);
    if posted != Verdict::Queued {
        return posted;
    }
    let wire = serde_json::to_vec(&Op::Run).unwrap();
    let Answer::Verdict(verdict) = state
        .handle(serde_json::from_slice(&wire).unwrap())
        .unwrap()
    else {
        panic!("input should return a verdict");
    };
    verdict
}

#[test]
fn clock_command_reports_time_after_three_captured_firings() {
    use exact_engine_api::Deadlines;
    let (app, mut state) = clock_app("command-time");
    assert!(matches!(
        state.handle(Op::Input(Event::Clock { by_ms: Some(5.) })),
        Ok(Answer::Verdict(Verdict::Accepted))
    ));
    for at in [10., 20., 30.] {
        let arm = state.engine.armed_deadline().unwrap();
        assert_eq!(clock_input(&mut state, arm, at), Verdict::Accepted);
    }
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["3"]);
    let dir = crate::default_dir(&app.0).unwrap();
    let socket = crate::socket(&dir);
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let request = exact_op::Request {
        verb: "clock",
        host: None,
        target: Some("+2".into()),
        flags: Default::default(),
        args: Default::default(),
        argv: vec![],
        cwd: app.0.clone(),
    };
    let outcome = std::thread::scope(|scope| {
        let owner = scope.spawn(|| crate::cli::clock(&request));
        let (mut stream, _) = listener.accept().unwrap();
        let mut input = std::io::BufReader::new(stream.try_clone().unwrap());
        while let Some(api::Request { seq, op }) = api::receive(&mut input).unwrap() {
            let result = state.handle(op);
            let checkpoint = state.checkpoint();
            api::send(
                &mut stream,
                &api::Reply {
                    seq,
                    result,
                    checkpoint,
                },
            )
            .unwrap();
        }
        owner.join().unwrap()
    });
    std::fs::remove_file(socket).unwrap();
    let engine_now = state.engine.deadline().unwrap().now_ms;
    assert_eq!(engine_now, 32.);
    assert_eq!(outcome.result["now_ms"], engine_now, "clock command result");
}

#[test]
fn captured_clock_replays_each_step_and_restores_the_pending_deadline_once() {
    use exact_engine_api::Deadlines;
    let (_app, mut state) = clock_app("restore");
    let first = state.engine.armed_deadline().unwrap();
    assert_eq!(first.time.at_ms, 10.);
    assert_eq!(clock_input(&mut state, first, 25.), Verdict::Accepted);
    // The one wake burns two ticks and stops at the reported reading.
    let turns = state.engine.turns(0);
    let steps: Vec<_> = turns[1..]
        .iter()
        .map(|turn| {
            let Cause::ClockFired(firing) = &turn.cause else {
                panic!("the admitted wake must keep its identity in each recorded step");
            };
            assert_eq!(firing.arm, first);
            (firing.now_ms, firing.step.unwrap().scheduled_ms)
        })
        .collect();
    assert_eq!(steps, [(10., Some(10.)), (20., Some(20.)), (25., None)]);
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["2"]);
    let pending = state.engine.armed_deadline().unwrap();
    assert_eq!(pending.time.at_ms, 30.);
    let checkpoint = state.checkpoint();
    assert!(matches!(
        state.handle(Op::Reopen(checkpoint.clone())).unwrap(),
        Answer::Url(_)
    ));
    assert_eq!(state.engine.turns(0), turns);
    let fresh = state.engine.armed_deadline().unwrap();
    assert_eq!(fresh.time, pending.time);
    assert_eq!(
        clock_input(&mut state, pending, 30.),
        Verdict::StaleGeneration
    );
    assert_eq!(state.checkpoint(), checkpoint);
    assert_eq!(state.engine.armed_deadline(), Some(fresh));
    assert_eq!(clock_input(&mut state, fresh, 30.), Verdict::Accepted);
    assert_eq!(clock_input(&mut state, fresh, 30.), Verdict::OwnerGone);
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["3"]);
    assert_eq!(state.engine.deadline().unwrap().at_ms, 40.);
}

#[test]
fn typed_edit_refuses_old_clock_and_shown_identities_and_accepts_current_ones() {
    use exact_engine_api::{Deadlines, ShownInputs};
    let (_app, mut state) = clock_app("typed-edit");
    let Answer::Revision(Ok(Some(revision))) = state.handle(Op::TakeRevision).unwrap() else {
        panic!("the first revision should be available");
    };
    let h = revision.header;
    assert!(matches!(
        state
            .handle(Op::Acknowledge(Acknowledgement::new(
                h.session,
                h.revision,
                h.generation
            )))
            .unwrap(),
        Answer::Verdict(Verdict::Accepted)
    ));
    let Answered::Node(Some(node)) = state
        .engine
        .sync(Question::Find {
            test_id: "x".into(),
        })
        .unwrap()
    else {
        panic!("the button should be mounted");
    };
    let mut snapshot = exact_scene::Snapshot::default();
    snapshot.apply(&revision).unwrap();
    let node_generation = snapshot.item(node).unwrap().node.generation;
    let shown = state.engine.shown_identity();
    let press = Event::Press { node };
    assert_eq!(
        state
            .engine
            .post_shown(shown, h.revision, node_generation, press.clone()),
        Verdict::Queued
    );
    assert!(matches!(
        state.handle(Op::Run).unwrap(),
        Answer::Verdict(Verdict::Accepted)
    ));
    let old = state.engine.armed_deadline().unwrap();
    assert_eq!(clock_input(&mut state, old, 10.), Verdict::Accepted);
    let old = state.engine.armed_deadline().unwrap();
    let before = state.checkpoint();
    let refused = state.handle(edit_opacity("not-opacity")).unwrap();
    assert!(matches!(refused, Answer::StyleSet(Err(_))), "{refused:?}");
    assert_eq!(state.checkpoint(), before);
    assert_eq!(state.engine.armed_deadline(), Some(old));

    let edited = state.handle(edit_opacity("0.8")).unwrap();
    assert!(matches!(edited, Answer::StyleSet(Ok(_))), "{edited:?}");
    let fresh = state.engine.armed_deadline().unwrap();
    let after = state.checkpoint();
    assert_eq!(fresh.time, old.time);
    assert_eq!(clock_input(&mut state, old, 20.), Verdict::StaleGeneration);
    assert_eq!(
        state
            .engine
            .post_shown(shown, h.revision, node_generation, press),
        Verdict::StaleGeneration
    );
    assert_eq!(state.checkpoint(), after);
    assert_eq!(state.engine.armed_deadline(), Some(fresh));
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["2"]);
    assert_eq!(clock_input(&mut state, fresh, 20.), Verdict::Accepted);
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["3"]);

    assert_eq!(state.seen.presented, h.revision);
    let current = state.engine.shown_identity();
    assert_ne!(current, shown);
    let turns = state.engine.turns(0).len() as u64;
    assert_eq!(
        state
            .engine
            .post_shown(current, h.revision, node_generation, Event::Press { node }),
        Verdict::Queued
    );
    assert!(matches!(
        state.handle(Op::Run),
        Ok(Answer::Verdict(Verdict::Accepted))
    ));
    assert_eq!(state.engine.turns(turns).len(), 1);
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["4"]);
}

#[test]
fn late_live_wake_restores_the_live_repeat_deadline() {
    use exact_engine_api::Deadlines;
    let (_app, mut state) = clock_app("late-live");
    let sample = std::rc::Rc::new(std::cell::Cell::new(0.));
    let host = sample.clone();
    assert_eq!(
        state.engine.live_clock(Box::new(move || host.get())),
        Verdict::Accepted
    );
    let arm = state.engine.armed_deadline().unwrap();
    assert_eq!(arm.time.at_ms, 10.);
    sample.set(25.);
    assert_eq!(clock_input(&mut state, arm, 25.), Verdict::Accepted);
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["1"]);
    let live = state.engine.deadline().unwrap();
    assert_eq!((live.now_ms, live.at_ms), (25., 30.));
    let checkpoint = state.checkpoint();
    let turns = state.engine.turns(0);
    assert!(matches!(
        state.handle(Op::Reopen(checkpoint)).unwrap(),
        Answer::Url(_)
    ));
    assert_eq!(state.engine.turns(0), turns);
    assert_eq!(state.engine.deadline(), Some(live));
    let next = state.engine.armed_deadline().unwrap();
    assert_eq!(clock_input(&mut state, next, 30.), Verdict::Accepted);
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["2"]);
}

#[test]
fn live_wake_replays_two_timers_and_names_a_step_with_a_missing_sample() {
    use exact_engine_api::Deadlines;
    for real in [false, true] {
        let (_app, mut state) = clock_fixture(
            "two-live-timers",
            r#"component App
  state beats = 0
  state once = 0
  action beat
    beats = beats + 1
  action finish
    once = once + 1
  task repeat mount
    every(10, beat)
  task oneShot mount
    after(20, finish)
  view
    text `${beats}:${once}`
"#,
        );
        let start = std::time::Instant::now();
        let sample = move || {
            25. + if real {
                start.elapsed().as_secs_f64() * 1000.
            } else {
                0.
            }
        };
        assert_eq!(state.engine.live_clock(Box::new(sample)), Verdict::Accepted);
        let arm = state.engine.armed_deadline().unwrap();
        assert_eq!(arm.time.at_ms, 10.);
        assert_eq!(clock_input(&mut state, arm, 25.), Verdict::Accepted);
        let paths = ["beats".into(), "once".into()];
        assert_eq!(state.engine.state(&paths).unwrap(), ["1", "1"]);
        let turns = state.engine.turns(0);
        let [_, first, second] = turns.as_slice() else {
            panic!("one wake must record two timer callbacks: {turns:?}");
        };
        for (turn, at) in [(first, 10.), (second, 20.)] {
            let Cause::ClockFired(firing) = &turn.cause else {
                panic!("each callback must record its capture: {turn:?}");
            };
            assert_eq!(firing.step.unwrap().scheduled_ms, Some(at));
        }
        let deadline = state.engine.deadline().unwrap();
        if !real {
            assert_eq!((deadline.now_ms, deadline.at_ms), (25., 30.));
        }
        let checkpoint = state.checkpoint();
        if !real {
            let Entry::Clock(firing) = &mut state.journal[2] else {
                panic!("the second callback must be journaled");
            };
            let live = firing.live.as_mut().unwrap();
            let sample = live
                .samples
                .pop()
                .expect("a callback recorded a clock sample");
            let error = state.handle(Op::Reopen(checkpoint.clone())).unwrap_err();
            assert_eq!(error.code, Code::NotReproduced);
            assert_eq!(
                error.message,
                "clock step in turn 2 replays as StaleGeneration"
            );
            println!("missing sample: {}", error.message);
            assert_eq!(state.checkpoint(), checkpoint);
            assert_eq!(state.engine.turns(0), turns);
            assert_eq!(state.engine.deadline(), Some(deadline));
            let Entry::Clock(firing) = &mut state.journal[2] else {
                panic!("the refused reopen must leave the journal alone");
            };
            firing.live.as_mut().unwrap().samples.push(sample);
        }
        let reopened = state.handle(Op::Reopen(checkpoint));
        assert!(
            matches!(reopened, Ok(Answer::Url(_))),
            "real={real}: {reopened:?}"
        );
        assert_eq!(state.engine.turns(0), turns);
        assert_eq!(state.engine.deadline(), Some(deadline));
        let next = state.engine.armed_deadline().unwrap();
        assert_ne!(next.construction, arm.construction);
        assert_eq!(
            clock_input(&mut state, next, deadline.at_ms),
            Verdict::Accepted
        );
        assert_eq!(state.engine.state(&paths).unwrap(), ["2", "1"]);
    }
}

fn refused_one_shot_checkpoint(reuse_digest: bool) -> Result<(), exact_engine_api::Deadline> {
    use exact_engine_api::Deadlines;
    let (_app, mut state) = clock_fixture(
        "refused-one-shot",
        r#"component App
  state divisor = 1
  action fail
    divisor = 0
  task once mount
    after(10, fail)
  view
    column
      for i in range(1 / divisor) key=i
        text `${i}`
"#,
    );
    let before = state.checkpoint();
    let arm = state.engine.armed_deadline().unwrap();
    assert_eq!(clock_input(&mut state, arm, 10.), Verdict::CommitRefused);
    assert_eq!(state.engine.state(&["divisor".into()]).unwrap(), ["1"]);
    assert_eq!(state.engine.deadline(), None);
    if reuse_digest {
        let fired = state.journal.len();
        state.digests[fired] = state.digests[fired - 1];
    }
    let after = state.checkpoint();
    let turns = state.engine.turns(0);
    assert!(matches!(
        state.handle(Op::Reopen(after.clone())).unwrap(),
        Answer::Url(_)
    ));
    if let Some(rearmed) = state.engine.deadline() {
        return Err(rearmed);
    }
    assert_ne!(before, after);
    assert_eq!(state.engine.turns(0), turns);
    assert_eq!(state.checkpoint(), after);
    assert!(matches!(
        state.handle(Op::Reopen(before)).unwrap(),
        Answer::Url(_)
    ));
    assert_eq!(state.engine.deadline().unwrap().at_ms, 10.);
    Ok(())
}

#[test]
fn refused_captured_step_spends_one_timer_and_keeps_the_next() {
    use exact_engine_api::Deadlines;
    let (_app, mut state) = clock_fixture(
        "refused-with-pending",
        r#"component App
  state divisor = 1
  state count = 0
  action fail
    divisor = 0
  action add
    count = count + 1
  task first mount
    after(10, fail)
  task second mount
    after(20, add)
  view
    column
      text `${count}`
      for i in range(1 / divisor) key=i
        text `${i}`
"#,
    );
    let old = state.engine.armed_deadline().unwrap();
    assert_eq!(old.time.at_ms, 10.);
    assert_eq!(clock_input(&mut state, old, 20.), Verdict::CommitRefused);
    let paths = ["divisor".into(), "count".into()];
    assert_eq!(state.engine.state(&paths).unwrap(), ["1", "0"]);
    let turns = state.engine.turns(0);
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1].verdict, Verdict::CommitRefused);
    let pending = state.engine.deadline().unwrap();
    assert_eq!((pending.now_ms, pending.at_ms), (10., 20.));
    assert_eq!(clock_input(&mut state, old, 20.), Verdict::OwnerGone);
    assert_eq!(state.engine.turns(0), turns);
    assert_eq!(state.engine.post_at(Event::Back, 15.), Verdict::AppRefused);
    let checkpoint = state.checkpoint();
    assert!(matches!(
        state.handle(Op::Reopen(checkpoint)),
        Ok(Answer::Url(_))
    ));
    assert_eq!(state.engine.turns(0), turns);
    assert_eq!(state.engine.deadline(), Some(pending));
    assert_eq!(state.engine.post_at(Event::Back, 15.), Verdict::AppRefused);
    let second = state.engine.armed_deadline().unwrap();
    assert_eq!(clock_input(&mut state, second, 20.), Verdict::Accepted);
    assert_eq!(clock_input(&mut state, second, 20.), Verdict::OwnerGone);
    assert_eq!(state.engine.state(&paths).unwrap(), ["1", "1"]);
    assert_eq!(state.engine.turns(turns.len() as u64).len(), 1);
    assert_eq!(state.engine.deadline(), None);
}

#[test]
fn checkpoint_after_a_refused_one_shot_keeps_the_timer_spent() {
    assert_eq!(refused_one_shot_checkpoint(false), Ok(()));
    let restored = refused_one_shot_checkpoint(true).unwrap_err();
    assert_eq!((restored.now_ms, restored.at_ms), (0., 10.));
}

fn wired_verdict<E: Carries + crate::Resolved + crate::Provenance>(
    state: &mut State<E>,
    op: Op,
) -> Verdict {
    let bytes = serde_json::to_vec(&op).unwrap();
    let Answer::Verdict(verdict) = state
        .handle(serde_json::from_slice(&bytes).unwrap())
        .unwrap()
    else {
        panic!("a verdict is required");
    };
    verdict
}

fn serialized_raw_clock(bypass_post: bool) -> Result<(), Verdict> {
    use exact_engine_api::Deadlines;
    let (_app, mut state) = clock_app("raw-live");
    assert_eq!(state.engine.live_clock(Box::new(|| 0.)), Verdict::Accepted);
    let arm = state.engine.armed_deadline().unwrap();
    let Answer::Answered(Answered::Node(Some(node))) = state
        .handle(Op::Sync(Question::Find {
            test_id: "x".into(),
        }))
        .unwrap()
    else {
        panic!("the press target is mounted");
    };
    assert_eq!(
        wired_verdict(&mut state, Op::Post(Event::Press { node })),
        Verdict::Queued
    );
    let before = state.checkpoint();
    let turns = state.engine.turns(0);
    let clock = Event::Clock { by_ms: Some(10.) };
    state.run_refused_input = bypass_post;
    let verdict = wired_verdict(&mut state, Op::Input(clock));
    if verdict != Verdict::AppRefused {
        assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["1"]);
        assert_eq!(state.engine.posted_len(), 0);
        return Err(verdict);
    }
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["0"]);
    assert_eq!(state.checkpoint(), before);
    assert_eq!(state.engine.turns(0), turns);
    assert_eq!(state.engine.armed_deadline(), Some(arm));
    assert_eq!(wired_verdict(&mut state, Op::Run), Verdict::Accepted);
    assert_eq!(wired_verdict(&mut state, Op::Run), Verdict::Idle);
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["1"]);
    Ok(())
}

#[test]
fn forbidden_serialized_clock_does_not_dispatch_the_older_press() {
    assert_eq!(serialized_raw_clock(false), Ok(()));
    assert_eq!(serialized_raw_clock(true), Err(Verdict::Accepted));
}

#[test]
fn shown_press_accepts_an_earlier_live_generation_and_refuses_future_without_a_turn() {
    let path = std::env::temp_dir().join(format!("hostless-shown-history-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let dir = EditApp(path);
    let source = dir.0.join("app.contract");
    std::fs::write(
        &source,
        r#"component App
  state count = 0
  action add
    count = count + 1
  view
    button testId="x" press=add
      text `${count}`
"#,
    )
    .unwrap();
    let make = move || exact_engine_interim::Interim::new(&source, 7);
    let mut state = State::new(make().unwrap(), Box::new(make), None, String::new());
    state.handle(Op::Open("/".into())).unwrap();
    let Answer::Answered(Answered::Node(Some(node))) = state
        .handle(Op::Sync(Question::Find {
            test_id: "x".into(),
        }))
        .unwrap()
    else {
        panic!("the press target is mounted");
    };
    let mut snapshot = exact_scene::Snapshot::default();
    let mut present = |state: &mut State<_>| {
        let Answer::Revision(Ok(Some(revision))) = state.handle(Op::TakeRevision).unwrap() else {
            panic!("the new revision is available");
        };
        let h = revision.header;
        snapshot.apply(&revision).unwrap();
        assert_eq!(
            wired_verdict(
                state,
                Op::Acknowledge(Acknowledgement::new(h.session, h.revision, h.generation))
            ),
            Verdict::Accepted
        );
        (h.revision, snapshot.item(node).unwrap().node.generation)
    };
    let (old, generation) = present(&mut state);
    assert_eq!(
        wired_verdict(&mut state, Op::Input(Event::Press { node })),
        Verdict::Accepted
    );
    let (shown, still) = present(&mut state);
    assert_eq!(shown, old + 1);
    assert_eq!(generation, still);
    let press = |revision, generation| {
        Op::Input(Event::Shown {
            revision,
            generation,
            input: Box::new(Event::Press { node }),
        })
    };
    assert_eq!(
        wired_verdict(&mut state, press(old, generation)),
        Verdict::Accepted
    );
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["2"]);
    let before = state.checkpoint();
    let turns = state.engine.turns(0);
    for (revision, generation) in [(shown + 1, generation), (old, generation + 1)] {
        assert_eq!(
            wired_verdict(&mut state, press(revision, generation)),
            Verdict::Dropped
        );
        assert_eq!(state.engine.turns(0), turns, "refused target wrote a turn");
        assert_eq!(state.checkpoint(), before);
    }
    assert_eq!(state.engine.state(&["count".into()]).unwrap(), ["2"]);
}

#[cfg(exact_native)]
#[path = "state_tests/dialog_replay_tests.rs"]
mod dialog_replay;

#[path = "state_tests/audit_regressions.rs"]
mod audit_regressions;

#[test]
fn a_dropped_shown_input_does_not_advance_the_checkpoint_floor() {
    use exact_engine_api::ShownInputs;

    let (_app, mut state) = clock_app("dropped-arrival");
    let Answer::Revision(Ok(Some(revision))) = state.handle(Op::TakeRevision).unwrap() else {
        panic!("a scene has been published");
    };
    let h = revision.header;
    let node = revision.nodes.first().unwrap();
    let press = Event::Press { node: node.node };
    assert_eq!(
        wired_verdict(
            &mut state,
            Op::Acknowledge(Acknowledgement::new(h.session, h.revision, h.generation))
        ),
        Verdict::Accepted
    );
    let identity = state.engine.shown_identity();
    assert_eq!(
        state.engine.post_shown_at(
            identity,
            h.revision,
            node.generation + 1,
            press.clone(),
            10.
        ),
        Verdict::Queued
    );
    assert_eq!(wired_verdict(&mut state, Op::Run), Verdict::Dropped);
    let checkpoint = state.checkpoint();
    let live = state.engine.post_at(press.clone(), 5.);
    if live == Verdict::Queued {
        assert_eq!(wired_verdict(&mut state, Op::Run), Verdict::Accepted);
    }
    let live_turns = state.engine.turns(1);
    assert!(state.handle(Op::Reopen(checkpoint)).is_ok());
    let reopened = state.engine.post_at(press, 5.);
    assert_eq!(live, reopened);
    assert_eq!(reopened, Verdict::Queued);
    assert_eq!(wired_verdict(&mut state, Op::Run), Verdict::Accepted);
    assert_eq!(state.engine.turns(1), live_turns);
}

#[test]
fn posted_arrival_is_written_to_the_session_record() {
    let (_app, mut state) = clock_app("posted-arrival");
    let Answer::Answered(Answered::Node(Some(node))) = state
        .handle(Op::Sync(Question::Find {
            test_id: "x".into(),
        }))
        .unwrap()
    else {
        panic!("the press target is mounted");
    };
    assert_eq!(
        state.engine.post_at(Event::Press { node }, 3.),
        Verdict::Queued
    );
    assert_eq!(wired_verdict(&mut state, Op::Run), Verdict::Accepted);
    let Answer::Record(records) = state.handle(Op::Record(crate::api::Range::Last)).unwrap() else {
        panic!("a session record was requested");
    };
    assert!(records[0].to_string().contains("arrival 3 ms"));
    let checkpoint = state.checkpoint();
    let press = Event::Press { node };
    assert_eq!(state.engine.post_at(press.clone(), 2.), Verdict::AppRefused);
    assert_eq!(
        wired_verdict(&mut state, Op::Input(press.clone())),
        Verdict::Accepted
    );
    let live = state.engine.turns(1);
    assert!(state.handle(Op::Reopen(checkpoint)).is_ok());
    assert_eq!(state.engine.post_at(press.clone(), 2.), Verdict::AppRefused);
    assert_eq!(
        wired_verdict(&mut state, Op::Input(press)),
        Verdict::Accepted
    );
    assert_eq!(state.engine.turns(1), live);
    let Answer::Turns(turns) = state.handle(Op::Turns(1)).unwrap() else {
        panic!("the session returns its recorded turns");
    };
    assert_eq!(turns[0].arrival.map(Arrival::ms), Some(3.));
    assert_eq!(turns, live);
    assert_eq!(turns[1].arrival.map(Arrival::ms), Some(3.));
    let mut json = serde_json::to_value(&records[0]).unwrap();
    assert_eq!(json["arrival"], 3.);
    json.as_object_mut().unwrap().remove("arrival");
    let old: crate::api::Recorded = serde_json::from_value(json).unwrap();
    assert!(serde_json::to_value(old).unwrap().get("arrival").is_none());
    let mut json = serde_json::to_value(&turns[0]).unwrap();
    assert_eq!(json.as_object_mut().unwrap().remove("arrival").unwrap(), 3.);
    let old: exact_engine_api::Turn = serde_json::from_value(json).unwrap();
    assert!(old.arrival.is_none());
    state.journal[1] = Entry::Event(Event::Press { node }, old.arrival);
    let (mut restored, ..) = state
        .replay(
            2,
            state.between.len(),
            true,
            &state.engine.turns(0),
            &contract::CompileOverlays::default(),
        )
        .unwrap();
    assert_eq!(restored.turns(1), [old]);
    assert_eq!(restored.post_at(Event::Back, 2.), Verdict::Queued);
}

#[test]
fn first_turns_request_reads_and_absorbs_the_factory_open() {
    let dir =
        EditApp(std::env::temp_dir().join(format!("session-first-turns-{}", std::process::id())));
    std::fs::create_dir(&dir.0).unwrap();
    let crate::Started::New(handle) = crate::start(&dir.0, || {
        let mut engine = make()?;
        engine.open("/").unwrap();
        Ok(engine)
    })
    .unwrap() else {
        panic!("the session is new");
    };
    let client = crate::client::Client::connect(&dir.0).unwrap();
    let answer = client.call(Op::Turns(0));
    let checkpoint = client.checkpoint();
    if answer.is_ok() {
        crate::close(&dir.0).unwrap();
    }
    handle.join();
    let Answer::Turns(turns) = answer.unwrap() else {
        panic!("the first request returns the opening turn");
    };
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].cause, Cause::Open("/".into()));
    assert_eq!(crate::api::parse_checkpoint(&checkpoint).unwrap().0, 1);
}

#[path = "state_tests/reader_tests.rs"]
mod reader;

#[path = "state/abort_tests.rs"]
mod abort_tests;
#[path = "state_tests/compiled_argument_tests.rs"]
mod compiled_argument_tests;
