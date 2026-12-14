use super::{admit, compile, Plan};

#[test]
fn descriptions_between_conditions_need_the_region_link() {
    let source = include_str!("../fixtures/descriptions-between.contract");
    let p = compile(source);
    assert!(admit(&p).unwrap().missing.is_empty());
    assert!(exact_core_plan::needs_conditional_descriptions(&p));
    exact_core_link::dynamic_images(exact_core_plan::StyleColumn::Ios)
        .admit(&p)
        .unwrap()
        .require_supported()
        .unwrap();
    let product = exact_core_link::emit_native(&p, true, false, true, false).unwrap();
    assert!(product.contains(".with_descriptions()"));
    let outside = compile(&source.replacen("      if shown:\n        view height=12\n", "", 1));
    assert!(!exact_core_plan::needs_conditional_descriptions(&outside));
}

#[test]
fn conditional_description_margins_need_a_fixed_tag_and_known_direction() {
    let source = r#"component App:
  state shown = true
  action toggle:
    shown = !shown
  view:
    view direction="rtl":
      if shown:
        dl:
          dt:
            text "Day"
          dd:
            text "24 h"
"#;
    let missing = |source: &str| admit(&compile(source)).unwrap().missing;
    assert_eq!(missing(source), Default::default());
    let unknown = source.replace(r#""rtl""#, r#"(shown ? "rtl" : "ltr")"#);
    let key = "value.prop.semanticTag.dd";
    assert_eq!(missing(&unknown).get(key), Some(&1));
    let boot = |source: &str| {
        exact_core_link::boot_at_with_facts(
            &compile(source),
            1,
            Default::default(),
            "/",
            0.,
            exact_core_plan::StyleColumn::Web,
            None,
        )
    };
    let error = boot(&unknown)
        .err()
        .expect("host accepted a changing direction");
    assert!(error.contains(key), "{error}");
    let local = unknown.replace("dd:", r#"dd direction="ltr":"#);
    assert_eq!(missing(&local), Default::default());
    boot(&local).unwrap();
    let mut changing =
        compile(&source.replace(r#"text "Day""#, r#"view testId=(shown ? "dl" : "dd")"#));
    use exact_kernel_style::PropId;
    let tag = changing
        .bindings
        .to_mut()
        .iter_mut()
        .find(|b| b.kind == exact_plan::BindingKind::Prop && b.id == PropId::TestId as u16)
        .unwrap();
    tag.id = PropId::SemanticTag as u16;
    for refused in [
        missing(&source.replace("if shown:", "for item in range(2) key=item:")),
        missing(&source.replace(
            r#"view direction="rtl""#,
            r#"list listStyle="none" height=100"#,
        )),
        admit(&Plan::decode(&changing.encode()).unwrap())
            .unwrap()
            .missing,
    ] {
        for tag in ["dl", "dd"] {
            assert_eq!(
                refused.get(&format!("value.prop.semanticTag.{tag}")),
                Some(&1),
                "{refused:?}"
            );
        }
    }
}

#[test]
fn conditional_description_refuses_component_frames_and_option_matches() {
    // The compiler inlines description lists. Seed their tags in a shared body.
    let mut component = compile(
        r#"component App:
  state shown = true
  view:
    view:
      Details(active=shown)
      Details(active=shown)
component Details(active: bool):
  view:
    view:
      if active:
        view testId="dl":
          view:
            text "Day"
          view testId="dd":
            text "24 h"
"#,
    );
    assert_eq!(component.component_defs.len(), 1);
    assert!(component
        .regions
        .iter()
        .any(|r| r.kind == exact_plan::RegionKind::When
            && r.arm
                .is_some_and(|a| component.is_component_region(component.arm(a).region))));
    use exact_kernel_style::PropId;
    for b in component.bindings.to_mut() {
        if b.kind == exact_plan::BindingKind::Prop && b.id == PropId::TestId as u16 {
            b.id = PropId::SemanticTag as u16;
        }
    }
    let component = Plan::decode(&component.encode()).unwrap();
    let matched = compile(
        r#"component App:
  state picked = some(1)
  view:
    view:
      match picked:
        some(day):
          dl:
            dt:
              text "Day"
            dd:
              text "24 h"
        none:
          text "Empty"
"#,
    );
    assert!(matched
        .regions
        .iter()
        .any(|r| r.kind == exact_plan::RegionKind::Match));
    let mut links = exact_core_link::dynamic(exact_core_plan::StyleColumn::Web);
    links.property_mask |= exact_core_plan::CONTROLS;
    for p in [component, matched] {
        for missing in [admit(&p).unwrap().missing, links.admit(&p).unwrap().missing] {
            for tag in ["dl", "dd"] {
                assert_eq!(
                    missing.get(&format!("value.prop.semanticTag.{tag}")),
                    Some(&1),
                    "{missing:?}"
                );
            }
        }
    }
}

#[test]
fn conditional_description_requires_one_stable_direction_at_the_nearest_site() {
    use exact_kernel_style::{PropId, StyleId};
    use exact_plan::BindingKind;
    let source = r#"component App:
  state shown = true
  view:
    view direction="ltr" testId="rtl" width=200:
      if shown:
        dl:
          dt:
            text "Term" height=16
          dd:
            text "Day" height=16
"#;
    let mut links = exact_core_link::dynamic(exact_core_plan::StyleColumn::Web);
    links.theme = Some(exact_core_plan::FULL_THEME);
    let mut plan = compile(source);
    assert!(links.admit(&plan).unwrap().missing.is_empty());
    let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan.clone());
    builder.theme_token("ltr", "", "rtl", 1, &[]);
    let themed = builder.finish().unwrap();
    let other = plan
        .bindings
        .to_mut()
        .iter_mut()
        .find(|b| b.kind == BindingKind::Prop && b.id == PropId::TestId as u16)
        .unwrap();
    other.kind = BindingKind::Style;
    other.id = StyleId::Direction as u16;
    other.written = false;
    let repeated = Plan::decode(&plan.encode()).unwrap();
    for (name, p) in [("repeated", repeated), ("themed", themed)] {
        let gaps = links.admit(&p).unwrap().missing;
        assert_eq!(
            gaps.get("value.prop.semanticTag.dd"),
            Some(&1),
            "{name}: {gaps:?}"
        );
        assert_eq!(gaps.len(), 1);
    }
}

fn check_tag_refusal(source: &str, key: &str) {
    use exact_kernel_style::PropId;
    use exact_plan::BindingKind;

    check_wire_refusal(compile(source), key, |p| {
        // Seed tag expressions the compiler never emits for a description.
        for b in p.bindings.to_mut() {
            if b.kind == BindingKind::Prop
                && matches!(
                    PropId::from_wire(b.id),
                    Some(PropId::TestId | PropId::AccessibilityLabel)
                )
            {
                b.id = PropId::SemanticTag as u16;
            }
        }
    });
}

fn check_wire_refusal(mut p: Plan, key: &str, seed: impl FnOnce(&mut Plan)) {
    let mut controls = exact_core_link::dynamic(exact_core_plan::StyleColumn::Web);
    controls.property_mask |= exact_core_plan::CONTROLS;
    let host = |p: &Plan| {
        exact_core_link::boot_at_with_facts(
            p,
            1,
            exact_core::layout_seam::Constraints::new(200 * 64, 100 * 64),
            "/",
            0.,
            exact_core_plan::StyleColumn::Web,
            None,
        )
    };
    host(&p).unwrap();
    seed(&mut p);
    let wire = Plan::decode(&p.encode()).unwrap();
    for gaps in [
        admit(&wire).unwrap().missing,
        controls.admit(&wire).unwrap().missing,
    ] {
        assert_eq!(gaps.get(key), Some(&1), "{gaps:?}");
        assert_eq!(gaps.len(), 1);
    }
    let error = host(&wire).err().expect("host accepted an unproved tag");
    assert!(error.contains(key), "{error}");
}

#[test]
fn conditional_description_needs_a_single_tag_writer() {
    let source = r#"component App:
  state shown = true
  state alternate = true
  action toggle:
    alternate = !alternate
  view:
    view width=200:
      if shown:
        view testId=(alternate ? "section" : "article") aria-label="dd" height=16
"#;
    check_tag_refusal(source, "value.prop.semanticTag.dd");
    check_tag_refusal(
        &source.replace("\"dd\"", "\"dl\""),
        "value.prop.semanticTag.dl",
    );
}

#[test]
fn conditional_description_rejects_open_tags_on_hosts_with_controls() {
    check_tag_refusal(
        r#"component App:
  state shown = true
  view:
    view:
      for item in ["dd"] key=item:
        if shown:
          view testId=item height=16
"#,
        "value.prop.semanticTag",
    );
}

#[test]
fn conditional_description_refuses_competing_margin_writers() {
    use exact_kernel_style::StyleId;
    use exact_plan::BindingKind;

    let source = r#"component App:
  state shown = true
  state alternate = false
  action toggle:
    alternate = !alternate
  view:
    view width=200:
      if shown:
        dl:
          dt:
            text "Term" height=16
          dd:
            text "Day" height=16
"#;
    for (tag, replacement, first, second) in [
        (
            "dl:",
            r#"dl margin-top=(alternate ? 8 : 4) margin-bottom="unset":"#,
            StyleId::MarginTop,
            StyleId::MarginBottom,
        ),
        (
            "dd:",
            r#"dd margin-left=(alternate ? 8 : 4) margin-right="unset":"#,
            StyleId::MarginLeft,
            StyleId::MarginRight,
        ),
    ] {
        let source = source.replace(tag, replacement);
        check_wire_refusal(compile(&source), "style-binding.duplicate-computed", |p| {
            let clear = p
                .bindings
                .to_mut()
                .iter_mut()
                .find(|b| b.kind == BindingKind::Style && b.id == second as u16)
                .unwrap();
            clear.id = first as u16;
        });
    }
}

#[test]
fn conditional_descriptions_need_proven_margin_values() {
    let source = r#"component App:
  state indent = "12px"
  state shown = true
  action toggle:
    indent = "1em"
  view:
    view:
      if shown:
        dl:
          dt:
            text "Day"
          dd margin-left=indent:
            text "24 h"
      button "Toggle" press=toggle
"#;
    let mut controls = exact_core_link::dynamic(exact_core_plan::StyleColumn::Web);
    controls.property_mask |= exact_core_plan::CONTROLS;
    let refuse = |p: &Plan, tag: &str| {
        let key = format!("value.prop.semanticTag.{tag}");
        for gaps in [
            admit(p).unwrap().missing,
            controls.admit(p).unwrap().missing,
        ] {
            assert_eq!(gaps.get(&key), Some(&1), "{gaps:?}");
        }
        assert!(exact_core_link::emit(p).unwrap_err().contains(&key));
    };
    let plan = compile(source);
    assert!(admit(&plan).unwrap().missing.is_empty());
    exact_core_link::emit(&plan).unwrap();
    for value in ["UNSET", "1em"] {
        let choice = format!(r#"(indent == "12px" ? "{value}" : "12px")"#);
        let open = source.replace(r#"indent = "1em""#, &format!("indent = {choice}"));
        refuse(&compile(&open), "dd");
        let block = open
            .replace("dl:", "dl margin-bottom=indent:")
            .replace("dd margin-left=indent:", "dd:");
        refuse(&compile(&block), "dl");
    }
    let mut themed = exact_plan::builder::PlanBuilder::from_plan(plan.clone());
    themed.theme_token("12px", "", "2em", 1, &[]);
    refuse(&themed.finish().unwrap(), "dd");
    let mut restored = plan;
    restored.slots[0].persist = true;
    refuse(&restored, "dd");
    let alias = source
        .replace(
            "  action toggle:",
            "  derive offset = indent\n  action toggle:",
        )
        .replace("margin-left=indent", "margin-left=offset");
    let mut derived = compile(&alias);
    derived.slots[0].persist = true;
    refuse(&derived, "dd");
}

#[test]
fn paint_cannot_supply_a_missing_regional_style_table() {
    use exact_core_link::DYNAMIC;
    use exact_core_plan::{Links, StyleColumn, StyleUnit, CONTROLS, MOUNTED_STYLE};
    const NO_TABLE: Links = Links {
        styles: Some(&StyleUnit {
            baked: None,
            ..*DYNAMIC.styles.unwrap()
        }),
        ..DYNAMIC
    };
    const HOST: Links = Links {
        property_mask: NO_TABLE.property_mask | CONTROLS,
        ..NO_TABLE
    };
    assert_ne!(NO_TABLE.selection() & MOUNTED_STYLE, 0);
    for (value, key) in [
        (r#""UNSET""#, "style-literal.unlinked"),
        (
            r#"(shown ? "1em" : "unset")"#,
            "regions.style-binding.computed",
        ),
    ] {
        let p = compile(&format!(
            r#"component App:
  state shown = true
  view:
    view:
      if shown:
        dl:
          dt:
            text "Day"
          dd margin-left={value}:
            text "24 h"
"#
        ));
        assert!(admit(&p).unwrap().missing.is_empty());
        let plain = NO_TABLE
            .in_column(StyleColumn::Web)
            .admit_linked::<true, { NO_TABLE.selection() }>(&p)
            .unwrap();
        let host = HOST
            .in_column(StyleColumn::Web)
            .admit_linked::<true, { HOST.selection() }>(&p)
            .unwrap();
        for result in [plain, host] {
            assert_eq!(
                result.missing.get(key),
                Some(&1),
                "{value}: {:?}",
                result.missing
            );
        }
    }
}

#[test]
fn a_static_sibling_only_needs_the_table_between_conditions() {
    let plan = |before: &str, clear: &str| {
        compile(&format!(
            r#"component App:
  state shown = true
  state clear = false
  action toggle:
    clear = !clear
  view:
    view:
{before}      view margin-left=(clear ? "{clear}" : "12px")
      if shown:
        view
      button "Toggle" press=toggle
"#
        ))
    };
    let first = "      if shown:\n        view\n";
    for (before, clear, mounted) in [
        (first, "UNSET", true),
        ("", "UNSET", false),
        (first, "unset", false),
    ] {
        let links = exact_core_link::emit(&plan(before, clear)).unwrap();
        assert_eq!(
            links.contains("baked: Some("),
            mounted,
            "{before:?} {clear}"
        );
    }
}

#[test]
fn literal_clears_need_only_their_scalar_or_mounted_decoder() {
    for (clear, mounted) in [("", false), ("unset", false), ("UNSET", true)] {
        for paint in ["", " background-color=\"red\""] {
            let p = compile(&format!(
                r#"component App:
  view:
    view margin-left="{clear}"{paint}
"#
            ));
            let product = exact_core_link::emit(&p).unwrap();
            assert_eq!(
                product.contains("baked: Some("),
                mounted,
                "{clear:?} {paint}"
            );
        }
    }
}
