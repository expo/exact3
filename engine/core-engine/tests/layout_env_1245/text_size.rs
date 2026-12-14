use super::*;
use exact_core_plan::StyleColumn;
use exact_engine_api::Event;

#[test]
fn accessibility_text_size_follows_the_ios_host_at_boot_and_on_both_resize_paths() {
    let plan = compile(
        r#"type Media = { accessibilityTextSize: bool }
component App:
  resource media = exactViewport() as shape Media
  action pin:
    setRootFontSize(16)
  view:
    column:
      text (media.accessibilityTextSize ? "large" : "standard") testId="size"
      button "Pin" testId="pin" press=pin
"#,
    );
    for column in [StyleColumn::Ios, StyleColumn::Web] {
        let mut sample = sample_at(390., 844.);
        sample.font = 28.;
        let mut inputs = host(sample.viewport());
        inputs.column = column;
        let mut engine = CoreEngine::new(&plan, 1, inputs).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        let large = if column == StyleColumn::Ios {
            "large"
        } else {
            "standard"
        };
        let mut check = |engine: &mut CoreEngine, expected| {
            sync_snapshot(engine, &mut scene);
            assert_eq!(node_text(engine, &scene, "size"), expected);
        };
        check(&mut engine, large);
        let node = node_id(&mut engine, "pin");
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        check(&mut engine, large);
        for full in [false, true] {
            for (font, expected) in [
                (23., "standard"),
                (27.99, "standard"),
                (28., large),
                (53., large),
                (17., "standard"),
            ] {
                sample.font = font;
                let result = if full {
                    engine.resize_with_sample(sample)
                } else {
                    engine.resize(sample.viewport())
                };
                assert_eq!(result, Verdict::Accepted);
                check(&mut engine, expected);
            }
        }
    }
}

#[test]
fn a_refused_change_keeps_the_last_dynamic_type_category() {
    // Large text wraps to twelve lines, exceeding the layout coordinate range.
    let plan = compile(
        r#"type Media = { accessibilityTextSize: bool }
component App:
  resource media = exactViewport() as shape Media
  view:
    text (media.accessibilityTextSize ? "abcdefghijkl" : "x") font-size=3000000 testId="size"
"#,
    );
    let mut sample = sample_at(390., 844.);
    let mut inputs = host(sample.viewport());
    inputs.column = StyleColumn::Ios;
    let mut engine = CoreEngine::new(&plan, 1, inputs).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(node_text(&mut engine, &scene, "size"), "x");
    let initial = engine.viewport_sample();
    sample.font = 28.;
    // A stale sample would skip refreshing the resource on the next attempt.
    for full in [false, false, true, true] {
        let verdict = if full {
            engine.resize_with_sample(sample)
        } else {
            engine.resize(sample.viewport())
        };
        assert_eq!(verdict, Verdict::CommitRefused);
        assert_eq!(engine.viewport_sample(), initial);
        assert!(engine.take_revision().unwrap().is_none());
    }
}
