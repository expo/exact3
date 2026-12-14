use exact_macos::{
    build::{emit_links, select_for_plan},
    MacosAppConfig,
};

#[test]
fn only_plans_with_selectable_plain_tabs_or_radios_link_a_strip() {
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
        let links = emit_links(&selected).1;
        assert_eq!(
            links.contains("class MacChoiceBox:"),
            selected.choice_states
        );
        assert_eq!(
            links.contains("typealias MacChoiceBox = SceneBoxView"),
            !selected.choice_states
        );
        links.contains("MacTabStrip")
    };
    assert!(!selects_segments(
        "component App:\n  view:\n    text \"Hello\"\n"
    ));
    assert!(selects_segments(tabs));
    let radios = tabs
        .replace("tablist", "radiogroup")
        .replace("role=\"tab\"", "role=\"radio\"")
        .replace("aria-selected", "aria-checked");
    assert!(selects_segments(&radios));
    assert!(!selects_segments(
        &radios.replace("aria-checked", "aria-selected")
    ));
    assert!(!selects_segments(&radios.replace("radiogroup", "group")));
    let custom = radios.replace(r#"role="radio""#, r#"role="radio" appearance="none""#);
    assert!(!selects_segments(&custom));
    let mixed = r#"component App:
  view:
    column:
      row role="tablist":
        button role="tab" aria-selected=true:
          text "Day"
        button role="tab" aria-selected=false:
          text "Week"
      row role="radiogroup" appearance="none":
        button role="radio" aria-checked=true:
          text "All"
        button role="radio" aria-checked=false:
          text "Open"
"#;
    let selected = select_for_plan(&contract::compile(mixed).unwrap(), &cfg, true);
    assert!(selected.tab_strips && !selected.radio_strips);
    assert!(!selects_segments(&tabs.replace("tablist", "group")));
    assert!(!selects_segments(&tabs.replace(
        r#"role="tablist""#,
        r#"role="tablist" appearance="none""#
    )));
}
