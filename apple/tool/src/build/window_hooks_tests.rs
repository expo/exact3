use super::*;

#[test]
fn declared_route_detents_emit_links_swift_table_and_omit_when_unused() {
    let src = r#"
routes nav
  home "/" Home
    sheet "/sheet" modal Sheet detents="medium,large"
    custom "/custom" modal Custom detents="240 60% fit-content large"
    huge "/huge" modal Huge detents="1e70"
component App
  view
    column
      outlet
component Home
  view
    text "Home"
component Sheet
  view
    text "Sheet"
component Custom
  view
    text "Custom"
component Huge
  view
    text "Huge"
"#;
    let plan = contract::compile(src).unwrap();
    let specs = route_detent_specs(&plan);
    assert_eq!(specs.len(), 3);
    assert_eq!(specs[0], (2, vec!["medium".into(), "large".into()]));
    assert_eq!(
        specs[1],
        (
            3,
            vec![
                "240".into(),
                "60%".into(),
                "fit-content".into(),
                "large".into(),
            ]
        )
    );
    assert_eq!(specs[2], (4, vec!["1e70".into()]));
    let mut out = String::new();
    emit_session_hooks(&mut out, true, false, false, false, false, &[], &specs);
    assert!(
        out.contains("case 2: return [.medium(), .large()]"),
        "{out}"
    );
    assert!(
        out.contains("exact.route.3.pt.0")
            && out.contains("CGFloat(2.4e2)")
            && out.contains("exact.route.3.pct.1")
            && out.contains("exact.route.3.fit.2")
            && out.contains("$0.visit == visit")
            && out.contains(".large()")
            && out.contains("CGFloat(1e70)"),
        "{out}"
    );
    // Zero-cost inline stub when no route declares valid detents (P9).
    for empty_specs in [&[][..], &[(9, vec!["bogus".into()])][..]] {
        let mut plain = String::new();
        emit_session_hooks(
            &mut plain,
            true,
            false,
            false,
            false,
            false,
            &[],
            empty_specs,
        );
        assert!(
            plain.contains("@inline(__always) func declaredRouteDetents"),
            "{plain}"
        );
    }
}
