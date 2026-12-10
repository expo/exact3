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
