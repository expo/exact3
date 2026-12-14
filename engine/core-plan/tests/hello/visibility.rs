use super::{admit, compile};

#[test]
fn hidden_text_requires_a_noninteractive_leaf_and_a_literal() {
    let label = |node: &str| compile(&format!("component App:\n  view:\n    {node}\n"));
    let plan = label(r#"text "Hello" visibility="hidden""#);
    assert_eq!(admit(&plan).unwrap().missing, Default::default());
    exact_core_link::admit_ios(&plan, false).unwrap();
    assert!(
        exact_core_link::translate(&plan, exact_core::layout_seam::Constraints::new(640, 640))
            .unwrap_err()
            .contains("scene projection")
    );
    for node in [
        r#"view visibility="hidden""#,
        r#"text "Hello" role="status" visibility="hidden""#,
        r#"text "Parent":
      if true:
        text "Inline" visibility="hidden""#,
        r#"text "Parent" visibility="hidden":
      text "Child""#,
        r#"text "Hello" tabindex=0 visibility="hidden""#,
        r#"text "Hello" visibility="collapse""#,
        r#"text "Hello" visibility="visible""#,
    ] {
        let missing = admit(&label(node)).unwrap().missing;
        assert_eq!(missing.get("value.style.visibility"), Some(&1), "{node}");
    }
    for node in [
        r#"column:
      if true:
        text "Hello" visibility="hidden""#,
        r#"column:
      if true:
        text "First"
      view:
        text "Hello" visibility="hidden"
      if true:
        text "Last""#,
    ] {
        let plan = label(node);
        assert!(admit(&plan).unwrap().missing.is_empty(), "{node}");
        exact_core_link::admit_ios(&plan, false).unwrap();
    }
    let computed = compile(
        r#"component App:
  state hide = true
  view:
    text "Hello" visibility=(hide ? "hidden" : "visible")
"#,
    );
    let missing = admit(&computed).unwrap().missing;
    assert_eq!(missing.get("value.style.visibility"), Some(&1));
}
