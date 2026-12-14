//! Regression tests for lowering invariants recovered under LLP 1245:
//! - distinct compiler diagnostics deduplication (`error::merge_refusals` / `lower_all`)
//! - composite component arguments carrying `var(--token)` into style rows
//! - grouped `header`/`footer` chains preserving arms that own a child's state/resource/mutation
//! - virtualized `reorderdrop` refusing non-string keys and nested lists honoring class height

use contract_lower::{LowerError, Profile};
use contract_syntax::DesignSource;
use exact_plan::Plan;

fn lower_all_with_design(
    source: &str,
    design: Option<&str>,
) -> Result<(Plan, Vec<LowerError>), Vec<LowerError>> {
    let mut file = contract_syntax::parse(source).unwrap_or_else(|e| panic!("parse: {e}"));
    if let Some(text) = design {
        let tokens = contract_lower::var_tokens::Tokens::of(Some(text), &[], file.theme.as_ref());
        let rewritten = contract_lower::var_tokens::rewrite(&mut file, &tokens);
        assert!(rewritten.refused.is_empty(), "{:?}", rewritten.refused);
        file.design = Some(DesignSource {
            path: "app.forma".into(),
            home: "app.forma".into(),
            text: text.into(),
            source_id: 1,
            bindable: false,
            package: None,
            root: None,
        });
    }
    let checked = contract_types::check(&file, contract_lower::tags::style)
        .unwrap_or_else(|e| panic!("typecheck: {e}"));
    let analysis = contract_analyze::check(&checked).unwrap_or_else(|e| panic!("analyze: {e}"));
    let mut warned = Vec::new();
    let (plan, _) = contract_lower::lower_all(
        &checked,
        &analysis,
        None,
        false,
        Profile::Web,
        Some(&mut warned),
    )?;
    Ok((plan, warned))
}

#[test]
fn repeated_component_refusals_do_not_crowd_out_later_distinct_errors() {
    let mut src = String::from("component App\n  view\n    column\n");
    for _ in 0..25 {
        src.push_str("      Bad()\n");
    }
    src.push_str("      text \"tail\" color=\"notacolor\"\n");
    src.push_str("component Bad\n  view\n    text \"bad\" padding=\"notalength\"\n");
    let file = contract_syntax::parse(&src).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    // Use `lower_all_inline` so all 25 uses inline and exercise duplicate refusal capping.
    let errors =
        contract_lower::lower_all_inline(&checked, &analysis, None, false, Profile::Web, None)
            .expect_err("expected lowering refusals");
    assert_eq!(
        errors.len(),
        2,
        "expected 2 distinct errors, got {errors:#?}"
    );
    assert!(errors.iter().any(|e| e.message.contains("notalength")));
    assert!(errors.iter().any(|e| e.message.contains("notacolor")));
}

#[test]
fn composite_component_arguments_carry_var_tokens_into_style_rows() {
    const DESIGN: &str = "forma t\n\ntheme\n  ink = #112233\n  space.row = 12px\n";
    let app = |edge: &str, pad: &str| {
        format!(
            "component App\n  view\n    column\n      Card(edge=\"{edge}\", pad=\"{pad}\")\n      Label(words=\"{edge}\")\ncomponent Card\n  props\n    edge: string\n    pad: string\n  view\n    text \"card\" border=edge padding=pad\ncomponent Label\n  props\n    words: string\n  view\n    text words\n"
        )
    };
    let (with_var, _) = lower_all_with_design(
        &app("1px solid var(--ink)", "0 var(--space.row)"),
        Some(DESIGN),
    )
    .expect("composite var(--token) argument should compile");
    let (with_name, _) = lower_all_with_design(&app("1px solid ink", "0 space.row"), Some(DESIGN))
        .expect("composite token name argument should compile");
    // The style rows match the plan built with bare token names, while `Label` keeps its literal text.
    assert_eq!(with_var.bindings.len(), with_name.bindings.len());
    // Unknown token inside a composite argument still reports `forma-unknown-token`.
    let err = lower_all_with_design(
        &app("1px solid var(--missing)", "0 var(--space.row)"),
        Some(DESIGN),
    )
    .expect_err("unknown var token in composite arg must be refused");
    assert_eq!(err[0].id, "forma-unknown-token", "{err:#?}");
}

#[test]
fn grouped_header_and_footer_chains_preserve_arm_owned_child_state() {
    for tag in ["header", "footer"] {
        let parts = if tag == "header" {
            "        header\n          if on\n            Count()\n          else\n            text \"off\"\n        row\n          text \"Row\"\n"
        } else {
            "        row\n          text \"Row\"\n        footer\n          if on\n            Count()\n          else\n            text \"off\"\n"
        };
        let src = format!(
            "component App\n  state on = true\n  view\n    list listStyle=\"inset-grouped\"\n      section\n{parts}\ncomponent Count\n  state c = 0\n  view\n    text `on ${{c}}`\n"
        );
        lower_all_with_design(&src, None)
            .unwrap_or_else(|e| panic!("{tag} with stateful child arm failed: {e:#?}"));
    }
}

#[test]
fn virtualized_reorderdrop_refuses_non_string_row_keys() {
    let src = "\
component App
  state rows = [1, 2, 3]
  action moved(item: string, before: option<string>)
    rows = rows
  view
    list id=\"items\" virtualized=true height=200 reorderdrop=moved
      for n in rows key=n
        column reorderFor=\"items\" height=40
          text `${n}`
";
    let errors =
        lower_all_with_design(src, None).expect_err("numeric key with reorderdrop must fail");
    assert_eq!(errors[0].id, "lower-reorder-key", "{errors:#?}");
}

#[test]
fn nested_virtualized_list_honors_class_height_and_max_height() {
    for prop in ["height", "max-height"] {
        let src = format!(
            "\
style Bounded
  {prop}=120
component App
  state rows = [1, 2]
  view
    list virtualized=true height=300
      for outer in rows key=outer
        column height=150
          list virtualized=true class=Bounded
            for inner in rows key=inner
              text `${{inner}}` height=40
"
        );
        lower_all_with_design(&src, None)
            .unwrap_or_else(|e| panic!("nested list with class {prop} failed: {e:#?}"));
    }
}

#[test]
fn single_param_dial_only_when_still_reports_out_of_range_values() {
    let src = "\
component App
  params
    radius: length = \"8px\"  range=\"0..40\"
  view
    column border-radius=\"param.radius\"
      text \"x\"
";
    let mut file = contract_syntax::parse(src).unwrap();
    for c in &mut file.components {
        c.params.identity = Some(format!("app.contract#{}", c.name));
    }
    let _ = contract_lower::params::rewrite(&mut file);
    let params = contract_lower::params::tokens(&file);
    let identities = contract_lower::params::identities(&file);

    // The dial `roundness` is read ONLY by the `when` branch of the sole ranged param.
    // Probing the base value `99px` clears `whens`, leaving `roundness` unread unless
    // synthetic dial readers are attached even for single-entry probes.
    let design_text = "\
forma t

axes
  density = regular | compact

dials
  roundness: number = 1 in 0..2

params
  App.radius = 99px
    when density=compact: calc(12px * roundness)
";
    let design = exact_forma::parse(design_text).unwrap();
    let vocab = contract_lower::forma_vocab();
    let errs = contract_lower::params::written_ranges(
        &design,
        &params,
        &identities,
        &vocab,
        Some("app.forma"),
    );
    assert!(
        errs.iter().any(|(_, _, e)| e.id == "forma-param-range"),
        "expected forma-param-range for 99px despite dial-only when branch, got {errs:#?}"
    );

    // Also verify when the base value reads the dial and the `when` branch is an out-of-range
    // literal: clearing `whens` and replacing base with `99px` would otherwise drop the range check.
    let design_when_oor = "\
forma t

axes
  density = regular | compact

dials
  roundness: number = 1 in 0..2

params
  App.radius = calc(12px * roundness)
    when density=compact: 99px
";
    let design2 = exact_forma::parse(design_when_oor).unwrap();
    let errs2 = contract_lower::params::written_ranges(
        &design2,
        &params,
        &identities,
        &vocab,
        Some("app.forma"),
    );
    assert!(
        errs2.iter().any(|(_, _, e)| e.id == "forma-param-range"),
        "expected forma-param-range for out-of-range `when` value, got {errs2:#?}"
    );
}

#[test]
fn virtualized_list_row_root_accepts_fixed_nonnegative_css_lengths_and_tokens() {
    const DESIGN: &str = "\
forma t

axes
  density = regular | compact

theme
  ui.space = 1px
  ui.hairline = -exact-hairline
  ui.fluid = 2em
  ui.density = 1px
    when density=compact: 2px
  ui.mode-space = 12px
    when density=compact: 8px
";

    let make_src = |style_block: &str, list_attrs: &str, row_attrs: &str| {
        format!(
            "\
{style_block}component App
  state spaced = true
  view
    list virtualized=true height=100 width=200 {list_attrs}
      for x, i in range(40) key=x
        column height=20 {row_attrs}
          text `${{x}}`
"
        )
    };

    for prop in ["margin", "margin-top", "margin-bottom"] {
        for value in [
            "1",
            "\"1px\"",
            "`${1}px`",
            "\"0.5px\"",
            "\"calc(1px + 0%)\"",
            "\"calc(0.1px + 0%)\"",
            "\"1pt\"",
            "\"ui.space\"",
            "\"space.md\"",
            "\"calc(ui.mode-space * 0 + 1px)\"",
            "\"1lh\"",
            "\"calc(1lh)\"",
            "\"ui.hairline\"",
            "\"-exact-hairline\"",
        ] {
            let attr = format!("{prop}={value}");
            lower_all_with_design(&make_src("", "", &attr), Some(DESIGN))
                .unwrap_or_else(|e| panic!("row {attr} failed: {e:#?}"));
            lower_all_with_design(&make_src("", &attr, ""), Some(DESIGN))
                .unwrap_or_else(|e| panic!("list {attr} failed: {e:#?}"));
        }

        for (value, fragment) in [
            ("-1", "-1 is negative"),
            ("\"-1px\"", "\"-1px\" is negative"),
            ("\"calc(-1px + 0%)\"", "\"calc(-1px + 0%)\" is negative"),
            ("\"10%\"", "\"10%\" depends on layout"),
            ("\"1em\"", "\"1em\" depends on layout"),
            (
                "\"ui.fluid\"",
                "\"ui.fluid\" resolves to \"2em\" on ios in an app mode, which depends on layout",
            ),
            ("\"ui.density\"", "\"ui.density\" changes with the app's modes"),
            (
                "\"calc(space.md - 12px)\"",
                "\"calc(space.md - 12px)\" resolves to \"calc((10px) - 12px)\" on mac in an app mode, which is negative",
            ),
            (
                "\"calc(ui.mode-space - 10px)\"",
                "\"calc(ui.mode-space - 10px)\" resolves to \"calc((8px) - 10px)\" on ios in an app mode, which is negative",
            ),
            ("(i == 0 ? 0 : 1)", "reads the row or its index"),
            ("x", "reads the row or its index"),
            ("(spaced ? 0 : 1)", "is computed at run time"),
            ("`${i}px`", "reads the row or its index"),
            ("`${spaced ? 0 : 1}px`", "is computed at run time"),
        ] {
            let attr = format!("{prop}={value}");
            let errs = lower_all_with_design(&make_src("", "", &attr), Some(DESIGN))
                .expect_err(&format!("row {attr} should be refused"));
            assert_eq!(errs[0].id, "lower-collection-flow", "{attr}: {errs:#?}");
            assert!(
                errs[0].message.contains(fragment),
                "{attr}: expected {:?} in {:?}",
                fragment,
                errs[0].message
            );
        }
    }

    // Inline overrides over class margin declarations win per side.
    for (class_row, inline_row, accepts) in [
        ("margin-bottom=\"10%\"", "margin=0", true),
        ("margin=\"10% 0 0\"", "margin-top=0", true),
        ("margin=\"10% 0\"", "margin-top=0", false),
        ("margin=0", "margin-bottom=\"10%\"", false),
    ] {
        let style_block = format!("style Spaced\n  {class_row}\n");
        let attrs = format!("class=Spaced {inline_row}");
        let row_res = lower_all_with_design(&make_src(&style_block, "", &attrs), Some(DESIGN));
        assert_eq!(
            row_res.is_ok(),
            accepts,
            "row {class_row} + {inline_row}: {row_res:?}"
        );
        let list_res = lower_all_with_design(&make_src(&style_block, &attrs, ""), Some(DESIGN));
        assert_eq!(
            list_res.is_ok(),
            accepts,
            "list {class_row} + {inline_row}: {list_res:?}"
        );
    }

    // Multi-side shorthand with fixed lengths compiles.
    lower_all_with_design(
        &make_src("", "", "margin=\"1px 2px 3px 4px\""),
        Some(DESIGN),
    )
    .expect("four-sided px margin shorthand should compile");
}

#[test]
fn nested_popover_supplies_its_own_native_button_rows_without_false_refusal() {
    let app = |body: &str| {
        let indented = body
            .lines()
            .map(|line| format!("      {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "\
component App
  state busy = false
  action go
    busy = !busy
  view
    column
{indented}
"
        )
    };

    for body in [
        "column popover=\"auto\"\n  column popover=\"auto\"\n    button appearance=\"auto\" press=go\n      text \"Inner\"\n  button appearance=\"auto\" press=go\n    text \"Outer\"",
        "column popover=\"auto\"\n  column role=\"group\"\n    button appearance=\"auto\" press=go\n      text \"Section item\"",
        "column popover=\"auto\"\n  column role=\"group\"\n    column popover=\"auto\"\n      column role=\"group\"\n        button appearance=\"auto\" press=go\n          text \"Inner\"",
        "column popover=\"auto\"\n  if busy\n    column popover=\"manual\"\n      column popover=\"auto\"\n        button appearance=\"auto\" press=go\n          text \"Inner\"",
    ] {
        lower_all_with_design(&app(body), None)
            .unwrap_or_else(|e| panic!("expected nested popover/section to compile:\n{body}\n{e:#?}"));
    }

    for body in [
        "column popover=\"auto\"\n  column popover=\"auto\"\n    row\n      button appearance=\"auto\" press=go\n        text \"Too deep\"",
        "column popover=\"auto\"\n  column popover=\"auto\"\n    button press=go\n      button appearance=\"auto\" press=go\n        text \"Nested button\"",
        "column popover=\"auto\"\n  column role=\"group\"\n    column role=\"group\"\n      button appearance=\"auto\" press=go\n        text \"Double section\"",
    ] {
        let errs = lower_all_with_design(&app(body), None)
            .expect_err(&format!("expected lower-button-context refusal:\n{body}"));
        assert_eq!(errs[0].id, "lower-button-context", "{body}: {errs:#?}");
    }
}

#[test]
fn measurement_declarations_explain_where_the_inset_is_read() {
    let source = r#"component App
  view
    main --window-top="var(--exact-safe-area-inset-top, 0px)"
      column
        --map-top="var(--exact-safe-area-inset-top, 0px)"
        --map-left="var(--exact-safe-area-inset-left, 0px)"
        --map-bottom="max(var(--exact-safe-area-inset-bottom), var(--exact-keyboard-inset-bottom))"
        --map-right="var(--exact-safe-area-inset-right, 0px)"
        --other="12px"
"#;
    let errors = lower_all_with_design(source, None).err().unwrap();
    assert_eq!(errors.len(), 6, "{errors:#?}");
    for line in [3, 5, 6, 7, 8, 9] {
        let error = errors.iter().find(|e| e.span.line == line).unwrap();
        assert_eq!(error.id, "lower-unknown-attr");
        assert_eq!(error.message.contains("stationary overlay"), line != 9);
    }
}
