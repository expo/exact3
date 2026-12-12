use crate::StyleRead;
use exact_core_engine::{Compiled, CoreEngine};
use exact_engine_api::{Answered, Engine, Question};
use exact_style_api::StyleOrigin;

#[test]
fn style_trace_keeps_the_published_plan_after_a_token_splits() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.contract");
    std::fs::write(
        &entry,
        r#"component App:
  view:
    column:
      text "First" color="ink" testId="first"
      text "Second" color="other"
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("app.forma"),
        "forma colours\n\ntheme\n  ink = #112233 scheme=fixed\n  other = #112233 scheme=fixed\n",
    )
    .unwrap();
    // The manifest word follows the shared colour in the compiler's string table.
    std::fs::write(dir.path().join("app.json"), r#"{"name":"Colours","app":{"name":"Colours","id":"org.example.colours"},"hatches":["tile"]}"#).unwrap();
    let compiled = Compiled::new(&entry).unwrap();
    let mut engine = CoreEngine::compiled(&compiled, 1).unwrap();
    engine.open("/").unwrap();
    let Answered::Node(Some(child)) = engine
        .sync(Question::Find {
            test_id: "first".into(),
        })
        .unwrap()
    else {
        panic!("first text missing")
    };
    engine
        .sync(Question::SetToken {
            name: "ink".into(),
            value: "#445566".into(),
        })
        .unwrap();
    let trace = engine.style_trace(child, "text_color").unwrap();
    assert_eq!(trace[0].value, "#445566ff");
    let edited = Compiled::new(&entry).unwrap();
    assert_eq!(engine.plan().encode(), edited.plan().encode());
}

#[test]
fn core_engine_style_trace_reports_authored_and_inherited_origins() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.contract");
    std::fs::write(
        &entry,
        r##"component App
  view
    column color="#112233" testId="parent"
      text "Hello" opacity=0.5 testId="child"
"##,
    )
    .unwrap();
    let compiled = Compiled::new(&entry).unwrap();
    let mut engine = CoreEngine::compiled(&compiled, 1).unwrap();
    engine.open("/").unwrap();
    let Answered::Node(Some(parent)) = engine
        .sync(Question::Find {
            test_id: "parent".into(),
        })
        .unwrap()
    else {
        panic!("parent missing");
    };
    let Answered::Node(Some(child)) = engine
        .sync(Question::Find {
            test_id: "child".into(),
        })
        .unwrap()
    else {
        panic!("child missing");
    };
    let opacity = engine.style_trace(child, "opacity").unwrap();
    assert_eq!(opacity.len(), 1);
    assert_eq!(opacity[0].node, child);
    assert_eq!(opacity[0].value, "0.5");
    assert!(matches!(opacity[0].origin, StyleOrigin::Authored { .. }));

    let color = engine.style_trace(child, "text_color").unwrap();
    assert_eq!(color.len(), 2);
    assert_eq!(color[0].node, child);
    assert!(matches!(
        color[0].origin,
        StyleOrigin::Inherited { node, .. } if node == parent
    ));
    assert_eq!(color[1].node, parent);
    assert_eq!(color[1].value, "#112233ff");
    assert!(matches!(color[1].origin, StyleOrigin::Authored { .. }));
}
