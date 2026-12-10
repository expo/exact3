use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub fn app(temp: &Path) -> PathBuf {
    let app = temp.join("repeated-app");
    std::fs::create_dir(&app).unwrap();
    let feed = super::feed::app();
    std::fs::copy(feed.join("app.json"), app.join("app.json")).unwrap();
    let source = std::fs::read_to_string(feed.join("app.contract")).unwrap()
        .replace("  state enabled", "  state selected = \"\"\n  action choose(id: string)\n    selected = id\n  state enabled")
        .replace("      text `${feed.length}`", "      text selected testId=\"selected\"\n      text `${feed.length}`")
        .replace("          text entry.title testId=`row-${entry.id}`", "          button press=choose(entry.id) testId=`button-${entry.id}`\n            text entry.title testId=`row-${entry.id}`");
    std::fs::write(app.join("app.contract"), source).unwrap();
    app
}
fn find(e: &mut CoreEngine, id: &str) -> Option<Node> {
    let Answered::Node(node) = e.sync(Question::Find { test_id: id.into() }).unwrap() else {
        panic!()
    };
    node
}
fn text(e: &mut CoreEngine, id: &str) -> String {
    let node = find(e, id).unwrap();
    let Answered::Texts(text) = e.sync(Question::Text { node }).unwrap() else {
        panic!()
    };
    text.join("")
}
fn frame(e: &mut CoreEngine, verdict: Verdict) -> Value {
    json!({"verdict":verdict,"selected":text(e,"selected"),"rows":text(e,"list")})
}
fn press(e: &mut CoreEngine, id: &str) -> Verdict {
    let node = find(e, id).unwrap();
    e.post(Event::Press { node });
    e.run()
}
pub fn reply(rows: Value) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body: serde_json::to_vec(&rows).unwrap(),
    }
}
pub fn trace(app: &Path) -> Vec<Value> {
    struct Mono;
    impl StyledPlatform for Mono {
        fn measure(&self, r: &Measurement<'_>) -> Metrics {
            let len: usize = r.runs.iter().map(|run| run.text.len()).sum();
            let size = r.runs[0].style.font_size;
            Metrics {
                width: len as f32 * size / 2.,
                height: size,
                baseline: size * 0.8,
            }
        }
    }
    let plan = contract::compile_path(&app.join("app.contract")).unwrap();
    let mut e = CoreEngine::new(
        plan,
        1,
        HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Mono),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .unwrap();
    e.open("/").unwrap();
    let first = e.take_work().remove(0);
    assert_eq!(
        e.deliver(
            &first.capability,
            reply(json!([{"id":"a","title":"First"},{"id":"b","title":"Second"}]))
        ),
        Verdict::Accepted
    );
    let row = find(&mut e, "button-a").unwrap();
    let shown = e.take_revision().unwrap().unwrap();
    let generation = shown
        .nodes
        .iter()
        .find(|n| n.node == row)
        .unwrap()
        .generation;
    let mut frames = vec![frame(&mut e, Verdict::Accepted)];
    let verdict = press(&mut e, "button-a");
    frames.push(frame(&mut e, verdict));
    press(&mut e, "refresh");
    let second = e.take_work().remove(0);
    e.deliver(
        &second.capability,
        reply(json!([{"id":"b","title":"Second"},{"id":"a","title":"Changed"}])),
    );
    assert_eq!(find(&mut e, "button-a"), Some(row));
    frames.push(frame(&mut e, Verdict::Accepted));
    let verdict = press(&mut e, "button-b");
    frames.push(frame(&mut e, verdict));
    press(&mut e, "refresh");
    let third = e.take_work().remove(0);
    e.deliver(&third.capability, reply(json!([])));
    e.post(Event::Shown {
        revision: shown.header.revision,
        generation,
        input: Box::new(Event::Press { node: row }),
    });
    let verdict = e.run();
    assert_eq!(verdict, Verdict::Dropped);
    assert!(e.turns(0).last().unwrap().writes.is_empty());
    frames.push(frame(&mut e, verdict));
    frames
}
