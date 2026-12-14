use crate::admit::*;

#[test]
fn macos_refuses_pull_to_refresh_even_when_unrelated_styling_enables_native_hints() {
    let source = r#"component App
  state count = 0
  action tick
    count = count + 1
  view
    scroll refresh=tick opacity=0.9 height=200
      text `${count}`
"#;
    let plan = contract::compile(source).expect("compile pull-to-refresh contract");
    let dir = tempfile::tempdir().expect("tempdir");
    let refusals = admit_plan(&plan, dir.path(), false)
        .expect_err("macOS must refuse <scroll refresh=tick opacity=0.9>");
    assert!(
        refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.macos.pull-to-refresh")),
        "expected host.macos.pull-to-refresh refusal, got {refusals:?}"
    );
}
