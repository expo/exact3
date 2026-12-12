#![cfg(exact_native)]
use exact_apple_session::Session;
use exact_engine_api::{Answered, Engine, Event, Metrics, Platform, Question, Verdict};
use exact_scene::{NativeEvent, Target};
struct Measure;
impl Platform for Measure {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        Metrics {
            width: (text.len() as f32 * size / 2.).min(width),
            height: size,
            baseline: size * 0.8,
        }
    }
}
fn boot(source: &str) -> Session {
    let plan = contract::compile(source).unwrap();
    let mut s =
        Session::boot::<true>(&plan.encode(), 1, 390., 844., 17., Box::new(Measure)).unwrap();
    assert!(s.open("/"));
    s
}
fn target(s: &mut Session, id: &str) -> Target {
    let e = s.engine().unwrap();
    let Answered::Node(Some(node)) = e.sync(Question::Find { test_id: id.into() }).unwrap() else {
        panic!("target {id}")
    };
    let tables = e.engine.project_tables().unwrap().unwrap();
    let n = tables
        .items
        .iter()
        .find(|i| i.node.node == node)
        .unwrap()
        .node;
    Target::new(1, node, n.generation)
}
fn post(s: &mut Session, target: Target, kind: NativeEvent, request: u64) -> Verdict {
    let e = s.engine().unwrap();
    assert_eq!(
        e.post(Event::Native {
            target,
            kind,
            request,
            value: String::new()
        }),
        Verdict::Queued
    );
    e.run()
}
#[test]
fn activation_close_and_cancel_use_authored_handlers_and_refuse_stale_input() {
    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/apple-alerts/app.contract"),
    )
    .unwrap();
    let mut s = boot(&source);
    let action = target(&mut s, "remove");
    let dialog = target(&mut s, "alert");
    assert_eq!(
        post(&mut s, action, NativeEvent::Activate, 1),
        Verdict::Accepted
    );
    assert!(s
        .engine()
        .unwrap()
        .turns(0)
        .last()
        .unwrap()
        .writes
        .iter()
        .any(|w| w.slot == "chosen" && w.value == "\"remove\""));
    assert_eq!(
        post(&mut s, dialog, NativeEvent::Close, 2),
        Verdict::Accepted
    );
    assert!(s
        .engine()
        .unwrap()
        .turns(0)
        .last()
        .unwrap()
        .writes
        .iter()
        .any(|w| w.slot == "closes" && w.value == "1"));
    let stale = Target {
        generation: action.generation + 1,
        ..action
    };
    assert_eq!(
        post(&mut s, stale, NativeEvent::Activate, 3),
        Verdict::Dropped
    );
    let mut s=boot("component App\n  state cancels = 0\n  action cancel\n    cancels = cancels + 1\n    preventDefault()\n  view\n    column\n      dialog id=\"sheet\" cancel=cancel testId=\"sheet\"\n        text \"Sheet\"\n");
    let dialog = target(&mut s, "sheet");
    assert_eq!(
        post(&mut s, dialog, NativeEvent::RequestClose, 4),
        Verdict::Accepted
    );
    let d = s.engine().unwrap().engine.native_decision();
    assert_eq!((d.request, d.allowed), (4, 0));
    assert!(s
        .engine()
        .unwrap()
        .turns(0)
        .last()
        .unwrap()
        .writes
        .iter()
        .any(|w| w.slot == "cancels" && w.value == "1"));
}

#[test]
fn ordinary_field_focus_and_blur_use_authored_handlers_and_refuse_stale_or_disabled() {
    let mut s = boot(
        r#"component App
  state log = ""
  state other = ""
  state locked = false
  action onFocus
    log = log + "F"
  action onBlur
    log = log + "B"
  action onOther(v: string)
    other = v
  action lock
    locked = true
  view
    column
      input value=log focus=onFocus blur=onBlur disabled=locked testId="watched" aria-label="Watched"
      input value=other input=onOther testId="plain" aria-label="Plain"
      button "Lock" press=lock testId="lock"
"#,
    );
    s.engine().unwrap().engine.install_field_policy();
    let watched = target(&mut s, "watched");
    let plain = target(&mut s, "plain");
    let tables = s
        .engine()
        .unwrap()
        .engine
        .project_tables()
        .unwrap()
        .unwrap();
    let flags = |node| {
        tables
            .items
            .iter()
            .find(|i| i.node.node == node)
            .unwrap()
            .node
            .flags
    };
    assert_ne!(flags(watched.node) & exact_scene::flag::FIELDFOCUS, 0);
    assert_ne!(flags(watched.node) & exact_scene::flag::FIELDBLUR, 0);
    assert_eq!(flags(plain.node) & exact_scene::flag::FIELDFOCUS, 0);
    assert_eq!(flags(plain.node) & exact_scene::flag::FIELDBLUR, 0);

    let stale = Target {
        generation: watched.generation + 1,
        ..watched
    };
    assert_eq!(post(&mut s, stale, NativeEvent::Focus, 1), Verdict::Dropped);
    assert_eq!(
        post(&mut s, watched, NativeEvent::Focus, 2),
        Verdict::Accepted
    );
    assert!(s
        .engine()
        .unwrap()
        .turns(0)
        .last()
        .unwrap()
        .writes
        .iter()
        .any(|w| w.slot == "log" && w.value == "\"F\""));
    assert_eq!(
        post(&mut s, watched, NativeEvent::Blur, 3),
        Verdict::Accepted
    );
    assert!(s
        .engine()
        .unwrap()
        .turns(0)
        .last()
        .unwrap()
        .writes
        .iter()
        .any(|w| w.slot == "log" && w.value == "\"FB\""));

    let lock = target(&mut s, "lock");
    let e = s.engine().unwrap();
    assert_eq!(e.post(Event::Press { node: lock.node }), Verdict::Queued);
    assert_eq!(e.run(), Verdict::Accepted);
    assert_eq!(
        post(&mut s, watched, NativeEvent::Focus, 4),
        Verdict::Dropped
    );
    assert!(s
        .engine()
        .unwrap()
        .turns(0)
        .last()
        .unwrap()
        .writes
        .is_empty());
}
