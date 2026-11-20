use exact_android::{Kind, Session};

const COUNTER: &str = r#"routes nav
  home "/"
component App
  state count = 0
  action increment
    count = count + 1
  view
    column width="100%" height="100%"
      text `Count ${count}` testId="count"
      button press=increment testId="increment"
        text "Increment"
"#;

fn session() -> Session {
    let plan = contract::compile(COUNTER).unwrap().encode();
    let mut session = Session::boot(&plan, 41, 390.0, 844.0, 17.0).unwrap();
    session.acknowledge().unwrap();
    session
}

#[test]
fn shared_interim_scene_drives_native_text_and_button() {
    let mut session = session();
    let before = session.views();
    assert!(before
        .iter()
        .any(|view| view.kind == Kind::Text && view.text == "Count 0"));
    let button = before
        .iter()
        .find(|view| view.kind == Kind::Button && view.text == "Increment")
        .unwrap()
        .target;
    session.press(button).unwrap();
    session.acknowledge().unwrap();
    assert!(session
        .views()
        .iter()
        .any(|view| view.kind == Kind::Text && view.text == "Count 1"));
}

#[test]
fn seeded_wrong_target_identity_is_dropped() {
    let mut session = session();
    let mut target = session
        .views()
        .iter()
        .find(|view| view.kind == Kind::Button)
        .unwrap()
        .target;
    target.generation += 1;
    session.press(target).unwrap();
    assert!(session.views().iter().any(|view| view.text == "Count 0"));
}

#[test]
fn unsupported_authored_ink_is_refused_before_android_applies_it() {
    let plan = contract::compile(
        "routes nav\n  home \"/\"\ncomponent App\n  view\n    text \"Red\" color=\"red\"\n",
    )
    .unwrap()
    .encode();
    let error = match Session::boot(&plan, 7, 390.0, 844.0, 17.0) {
        Ok(_) => panic!("authored ink was admitted"),
        Err(error) => error,
    };
    assert!(
        error.contains("does not yet present authored ink or clipping"),
        "{error}"
    );
}
