use exact_macos::{
    build::{emit_links, select_for_plan},
    MacosAppConfig,
};

#[test]
fn only_plans_with_selectable_plain_tabs_link_a_tab_strip() {
    let cfg = MacosAppConfig::defaults_for("tabs");
    let tabs = r#"component App:
  view:
    row role="tablist":
      button role="tab" aria-selected=true:
        text "Day"
      button role="tab" aria-selected=false:
        text "Week"
"#;
    let selects_segments = |source: &str| {
        let plan = contract::compile(source).unwrap();
        let selected = select_for_plan(&plan, &cfg, true);
        emit_links(&selected).1.contains("MacTabStrip")
    };
    assert!(!selects_segments(
        "component App:\n  view:\n    text \"Hello\"\n"
    ));
    assert!(selects_segments(tabs));
    assert!(!selects_segments(&tabs.replace("tablist", "group")));
    assert!(!selects_segments(&tabs.replace(
        r#"role="tablist""#,
        r#"role="tablist" appearance="none""#
    )));
}
