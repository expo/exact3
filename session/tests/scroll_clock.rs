//! The built command's list arrival, debounce, ordered turns and checkpoint replay.
mod support;
use serde_json::Value;
use std::path::Path;
use support::{exact, Scratch};
fn command(app: &Path, words: &[&str]) -> Value {
    let e = exact(app, words).unwrap();
    assert_eq!(e["verdict"], "pass", "{words:?}: {e}");
    e["result"].clone()
}
fn walked(name: &str, seed: Option<support::Seed>) -> Result<(), Box<dyn std::any::Any + Send>> {
    let scratch = Scratch::new(name);
    let app = scratch.0.join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        include_str!("scroll/app.contract"),
    )
    .unwrap();
    std::fs::write(app.join("answer.json"), "1").unwrap();
    let real = app.join(".exact/real");
    if let Some(seed) = seed {
        let served = app.clone();
        let started = exact_session::start(&real, move || exact_session::core_engine(&served));
        assert!(matches!(started, Ok(exact_session::Started::New(_))));
        support::proxy(&exact_session::default_dir(&app).unwrap(), &real, seed);
    }
    let result = std::panic::catch_unwind(|| {
        command(&app, &["open", "/"]);
        let first = command(&app, &["scroll", "products", "--to", "end"]);
        assert_eq!(first["released"].as_array().unwrap().len(), 1);
        assert_eq!(
            first["released"][0]["ticket"], 1,
            "one edge callback issues one request"
        );
        assert!(first["cancelled"].as_array().unwrap().is_empty());
        let at = first["checkpoint"].as_str().unwrap().to_string();
        assert!(
            command(&app, &["scroll", "products", "--to", "end"])["released"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        command(&app, &["answer", "1", "--body", "answer.json"]);
        let next = command(&app, &["scroll", "products", "--to", "end"]);
        assert_eq!(next["released"][0]["url"], "https://journey.example/page/2");
        command(&app, &["reopen", &at]);
        let restored = command(&app, &["scroll", "products", "--by", "0"]);
        assert_eq!(
            restored["position"], first["position"],
            "the journal restores the scroll offset"
        );
        assert!(
            command(&app, &["scroll", "products", "--to", "end"])["released"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        for text in ["a", "final"] {
            command(&app, &["type", "search", "--text", text]);
        }
        assert!(command(&app, &["clock", "+299"])["released"]
            .as_array()
            .unwrap()
            .is_empty());
        let due = command(&app, &["clock", "+1"]);
        assert_eq!(due["released"].as_array().unwrap().len(), 1);
        assert_eq!(
            due["released"][0]["url"],
            "https://journey.example/search/final"
        );
        assert_eq!(
            command(&app, &["show", "order"])["texts"],
            serde_json::json!(["ab"])
        );
        let record = command(&app, &["record", "--since"]);
        let text = record["text"].as_str().unwrap();
        assert!(text.contains("input scroll products"), "{text}");
        assert!(text.contains("input clock"), "{text}");
        let clocked: Vec<_> = record["turns"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["input"].get("clock").is_some())
            .collect();
        assert_eq!(
            clocked.len(),
            4,
            "each deadline and the final cutoff has a turn"
        );
        assert_eq!(clocked[0]["writes"][0]["new"], "\"a\"");
        assert_eq!(clocked[1]["writes"][0]["new"], "\"ab\"");
        for ticket in ["1", "2"] {
            let why = command(&app, &["why", ticket]);
            assert!(why["text"].as_str().unwrap().contains("issued by turn"));
        }
        eprintln!("list: page/1 once; append -> page/2; reopen retains arrival\ndebounce: +299 empty; +1 search/final once\n{}", text);
    });
    let _ = exact_session::close(&exact_session::default_dir(&app).unwrap());
    let _ = exact_session::close(&real);
    result
}
#[test]
fn scroll_and_clock_through_the_built_cli() {
    assert!(walked("scroll-clock", None).is_ok());
}
#[test]
fn seeded_an_edge_fires_twice_for_one_arrival() {
    assert!(walked("edge-twice", Some(support::Seed::ScrollTwice)).is_err());
}
#[test]
fn seeded_clock_callbacks_fire_out_of_order() {
    assert!(walked("clock-order", Some(support::Seed::ClockOutOfOrder)).is_err());
}
#[test]
fn seeded_a_scroll_the_journal_does_not_replay() {
    assert!(walked("scroll-replay", Some(support::Seed::OmitsReplayedScroll)).is_err());
}

#[test]
fn callbacks_at_one_deadline_each_have_a_turn() {
    let scratch = Scratch::new("clock-ties");
    let app = scratch.0.join("app");
    std::fs::create_dir(&app).unwrap();
    let source = include_str!("scroll/app.contract").replace("after(20, late)", "after(10, late)");
    std::fs::write(app.join("app.contract"), source).unwrap();
    command(&app, &["open", "/"]);
    command(&app, &["clock", "+10"]);
    let record = command(&app, &["record", "--since"]);
    let _ = exact_session::close(&exact_session::default_dir(&app).unwrap());
    let timers: Vec<_> = record["turns"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["input"].get("clock").is_some())
        .collect();
    assert_eq!(
        timers.len(),
        2,
        "each callback must have its own record entry"
    );
    assert_eq!(timers[0]["writes"][0]["new"], "\"b\"");
    assert_eq!(timers[1]["writes"][0]["old"], "\"b\"");
    assert_eq!(timers[1]["writes"][0]["new"], "\"ba\"");
}

#[test]
fn settle_moves_to_the_next_deadline_and_stays_when_none_remains() {
    let scratch = Scratch::new("clock-settle");
    let app = scratch.0.join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        include_str!("scroll/app.contract"),
    )
    .unwrap();
    let result = std::panic::catch_unwind(|| {
        command(&app, &["open", "/"]);
        for now in [10.0, 20.0, 20.0] {
            assert_eq!(command(&app, &["clock", "settle"])["now_ms"], now);
        }
        let at = command(&app, &["clock", "+30"])["checkpoint"]
            .as_str()
            .unwrap()
            .to_string();
        command(&app, &["clock", "+10"]);
        command(&app, &["reopen", &at]);
        assert_eq!(command(&app, &["clock", "+0"])["now_ms"], 50.0);
    });
    let _ = exact_session::close(&exact_session::default_dir(&app).unwrap());
    assert!(result.is_ok());
}
