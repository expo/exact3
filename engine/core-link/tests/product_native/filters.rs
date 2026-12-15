#[test]
fn uikit_blurs_standalone_text_and_refuses_other_filter_surfaces() {
    let source = "component App:\n  state active = true\n  view:\n    text \"a\" filter=(active ? \"blur(2px)\" : \"none\")\n";
    let emit = |src: &str| {
        exact_core_link::emit_uikit(&contract::compile(src).unwrap(), false, false, true, false)
    };
    let plan = contract::compile(source).unwrap();
    assert!(exact_core_link::plan_uses_foreground_blur(&plan));
    for quiet in [
        r#""none""#,
        r#""blur(0px)""#,
        r#"(active ? "none" : "blur(0px)")"#,
    ] {
        let quiet = contract::compile(&source.replace(r#"(active ? "blur(2px)" : "none")"#, quiet))
            .unwrap();
        assert!(!exact_core_link::plan_uses_foreground_blur(&quiet));
        exact_core_link::emit_uikit(&quiet, false, false, false, false).unwrap();
    }
    assert!(emit(source).unwrap().contains("PaintOp::foreground_blur("));
    for transform in [
        r#"rotate="90deg""#,
        r#"scale=1.4"#,
        r#"translate="12px 4px""#,
        r#"scale=1.4 transform-origin="left top""#,
        r#"translate="12px 4px" transition="translate 200ms linear""#,
        r#"-exact-layout-transition="250ms ease-in-out""#,
    ] {
        let transformed = source.replace(" filter=", &format!(" {transform} filter="));
        assert!(
            emit(&transformed)
                .unwrap_or_else(|e| panic!("{transform}: {e}"))
                .contains("PaintOp::foreground_blur("),
            "{transform}"
        );
    }
    for refused in [
        source.replace("blur(2px)", "brightness(2)"),
        source.replace("blur(2px)", "blur(65px)"),
        source.replace("text \"a\"", "column"),
        source.replace("text \"a\"", "text \"a\" background-color=\"#ff0000\""),
    ] {
        assert!(emit(&refused).is_err(), "{refused}");
    }
    assert!(exact_core_link::emit_appkit(
        &contract::compile(source).unwrap(),
        false,
        false,
        true,
        false
    )
    .is_err());
}

#[test]
fn foreground_blur_preserves_passive_label_styles() {
    let emit = |styles: &str| {
        let source = format!(
            r#"component App:
  view:
    text "Meal" {styles} filter="blur(2px)"
"#
        );
        let plan = contract::compile(&source).unwrap();
        exact_core_link::emit_uikit(&plan, false, false, true, false)
    };
    assert!(emit(r#"user-select="none" outline-style="none""#)
        .unwrap()
        .contains("PaintOp::foreground_blur("));
    assert!(emit(r#"user-select="text""#)
        .unwrap_err()
        .contains("value.style.filter"));
}
