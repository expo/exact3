//! Regression tests for actionable Contract authoring diagnostics (`P13`, `LLP 1116.014`).

fn compile_err(src: &str) -> (String, String) {
    let file = contract_syntax::parse(src).expect("parse");
    let checked = match contract_types::check(&file, contract_lower::tags::style) {
        Ok(c) => c,
        Err(e) => return (e.id.to_string(), e.message),
    };
    let analysis = contract_analyze::check(&checked).expect("analyze");
    let e = contract_lower::lower(&checked, &analysis, None).unwrap_err();
    (e.id.to_string(), e.message)
}

#[test]
fn click_tap_and_css_attr_hints_name_the_repair() {
    for bad in ["click", "on-click", "tap", "onTap", "on-tap"] {
        let src = format!(
            "component App:\n  state n = 0\n  action go:\n    n = n + 1\n  view:\n    button \"Go\" {bad}=go\n"
        );
        let (id, msg) = compile_err(&src);
        assert_eq!(id, "lower-unknown-attr", "{bad}: {msg}");
        assert!(
            msg.contains("is `press` here"),
            "expected press hint for `{bad}`, got: {msg}"
        );
    }

    let (id, msg) =
        compile_err("component App:\n  view:\n    column padding-x=12:\n      text \"Hi\"\n");
    assert_eq!(id, "lower-unknown-attr");
    assert!(
        msg.contains("`padding-inline`")
            && msg.contains("`padding-left`")
            && msg.contains("`padding-right`"),
        "expected padding-inline + left/right hint for padding-x, got: {msg}"
    );

    let (id, msg) =
        compile_err("component App:\n  view:\n    text \"Hi\" word-break=\"break-all\"\n");
    assert_eq!(id, "lower-unknown-attr");
    assert!(
        msg.contains("overflow-wrap=\"break-word\"") && msg.contains("word-break: break-all"),
        "expected honest overflow-wrap hint for word-break, got: {msg}"
    );

    let (id, msg) = compile_err(
        "component App:\n  view:\n    image \"https://example.com/a.png\" alt=\"a\" decoding=\"immediate\"\n",
    );
    assert_eq!(id, "lower-attr-value");
    assert!(
        msg.contains("sync, async, auto"),
        "expected the supported decoding hints, got: {msg}"
    );
    let (id, msg) =
        compile_err("component App:\n  view:\n    column -exact-safe-area-extend=\"top\"\n");
    assert_eq!(id, "lower-attr-tag");
    assert!(msg.contains("belongs to `image`"), "{msg}");
}

#[test]
fn computed_border_shorthand_names_matching_longhands_and_literal_choice() {
    let (id, msg) = compile_err(
        "component App:\n  state c = \"#ccc\"\n  view:\n    column border=`1px solid ${c}`:\n      text \"Hi\"\n",
    );
    assert_eq!(id, "lower-css-shorthand");
    assert!(
        msg.contains("border-width=1 border-style=\"solid\" border-color="),
        "got: {msg}"
    );

    let (id, msg) = compile_err(
        "component App:\n  state c = \"#ccc\"\n  view:\n    column border-bottom=`1px solid ${c}`:\n      text \"Hi\"\n",
    );
    assert_eq!(id, "lower-css-shorthand");
    assert!(
        msg.contains("border-bottom-width=1 border-bottom-style=\"solid\" border-bottom-color="),
        "got: {msg}"
    );
}

#[test]
fn select_event_on_select_element_refuses_and_hints_change() {
    let src = r#"component App:
  state region = "us"
  action setRegion(v: string):
    region = v
  view:
    select value=region select=setRegion aria-label="Region":
      option "US" value="us"
"#;
    let (id, msg) = compile_err(src);
    assert_eq!(id, "type-handler-event", "got: {id} {msg}");
    assert!(
        msg.contains("`change=handler`") && msg.contains("MarkdownSelection"),
        "got: {msg}"
    );

    let ok_src = src.replace("select=setRegion", "change=setRegion");
    let ok_file = contract_syntax::parse(&ok_src).unwrap();
    let ok_checked = contract_types::check(&ok_file, contract_lower::tags::style).unwrap();
    let ok_analysis = contract_analyze::check(&ok_checked).unwrap();
    contract_lower::lower(&ok_checked, &ok_analysis, None).unwrap();
}

#[test]
fn option_equality_comparison_hints_meaning_preserving_rewrites() {
    let src = r#"component App:
  state badge: string? = none
  derive isNew = badge == "New"
  view:
    text (isNew ? "yes" : "no")
"#;
    let (id, msg) = compile_err(src);
    assert_eq!(id, "type-operand", "got: {id} {msg}");
    assert!(
        msg.contains("opt == some(val)") && msg.contains("match opt:"),
        "got: {msg}"
    );
    assert!(
        !msg.contains("??"),
        "hint must not suggest semantic-changing ?? default: {msg}"
    );
}

#[test]
fn bounded_list_overflow_assignment_hints_slice_and_prepend() {
    let src = r#"type Line = {
  id: string,
}

component App:
  state lines: Line[256] = []
  action add(id: string):
    let next = lines.concat([Line(id=id)])
    lines = next
  view:
    button "Add" press=add("a")
"#;
    let (id, msg) = compile_err(src);
    assert_eq!(id, "type-assign", "got: {id} {msg}");
    assert!(
        msg.contains(".slice(0, 256)") && msg.contains(".prepend(item, 256)"),
        "expected .slice/.prepend cap hint, got: {msg}"
    );

    // Control: capping with `.slice(0, 256)` compiles cleanly.
    let ok_src = src.replace("lines = next", "lines = next.slice(0, 256)");
    let ok_file = contract_syntax::parse(&ok_src).unwrap();
    let ok_checked = contract_types::check(&ok_file, contract_lower::tags::style).unwrap();
    let ok_analysis = contract_analyze::check(&ok_checked).unwrap();
    contract_lower::lower(&ok_checked, &ok_analysis, None).unwrap();
}

#[test]
fn gap_helpers_check_constant_strings_before_a_branch_mounts() {
    let app = |gap: &str| {
        format!(
            r#"fn space() -> number = 8
fn adaptive(n: number) -> string = `clamp(${{n}}px, 8vh, 20px)`
fn points(n: number) -> string = `${{n}}px`
component App:
  state open = false
  state amount = 8
  view:
    column:
      if open:
        column {gap}:
          text "Visible"
"#
        )
    };
    for gap in [
        "gap=adaptive(space())",
        "row-gap=`clamp(${8}px, 8vh, 20px)`",
        "column-gap=(open ? points(amount) : adaptive(8))",
    ] {
        let (id, why) = compile_err(&app(gap));
        assert_eq!(id, "lower-attr-value", "{gap}: {why}");
        assert!(why.contains("clamp(8px, 8vh, 20px)"), "{gap}: {why}");
    }
    for gap in [
        "gap=space()",
        "row-gap=points(space())",
        "column-gap=points(amount)",
        "gap=(open ? points(8) : \"2rem\")",
        "margin-top=adaptive(8)",
    ] {
        let file = contract_syntax::parse(&app(gap)).unwrap();
        let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
        let analysis = contract_analyze::check(&checked).unwrap();
        contract_lower::lower(&checked, &analysis, None).unwrap();
    }
}
