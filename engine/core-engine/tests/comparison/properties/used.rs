use super::*;

/// A used property either reaches the same two hosts or has its own admission key.
/// An awaited row cannot excuse a difference in a case that actually ran.
#[test]
fn used_fields_agree_or_have_a_named_refusal() {
    let fields = [
        PropId::AccessibilityRole,
        PropId::NavigationBar,
        PropId::SemanticTag,
        PropId::Type,
        PropId::Virtualized,
        PropId::ReachMargin,
        PropId::Popover,
        PropId::ImageSource,
    ];
    let rows = drawn_rows(&fields, &authored(), None);
    let mut failures = Vec::new();
    for (prop, row) in rows {
        let [equal, unit, differs, _, refused] = row.counts;
        let name = prop.name();
        let key = format!("prop.{name}");
        let named = row
            .keys
            .iter()
            .any(|k| k == &key || k == &format!("value.{key}"));
        if (differs > 0 && row.detail.as_deref() != Some(words::INTRINSIC))
            || row.given[0] != row.given[1]
            || (equal + unit == 0 && (refused == 0 || !named))
        {
            failures.push(format!(
                "{name}: {:?}, hosts {:?}, keys {:?}, {:?}",
                row.counts, row.given, row.keys, row.detail
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn the_font_shorthand_property_alone_selects_the_scalar_style_writer() {
    let source = shown_source("text \"Hello\" testId=\"label\"");
    let base = without_styles(contract::compile(&source).unwrap());
    let plan = drawn(
        &base,
        subject(&base, "label"),
        PropId::FontShorthand,
        &Form::Literal(None),
    );
    let emitted = exact_core_link::emit(&plan).unwrap();
    assert!(
        emitted.contains("SCALAR_STYLES"),
        "the font shorthand needs scalar styles"
    );
}

#[test]
fn an_unknown_role_edit_refuses_only_publication_and_the_next_role_recovers() {
    let source = r#"component App
  state name = "button"
  action change(value: string)
    name = value
  view
    text "choose" role=name input=change testId="choose"
"#;
    let plan = without_styles(contract::compile(source).unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    let revision = core.scene.header.revision;
    let input = |s: &str| Input::Type("choose".into(), s.into());
    for name in ["unknown-role", "heading"] {
        for verdict in [
            case_input(&mut core, &input(name)),
            case_input(&mut interim, &input(name)),
        ] {
            assert_eq!(verdict, Ok((Verdict::Queued, Verdict::Accepted)));
        }
        if name == "unknown-role" {
            let error = interim.receive().unwrap_err();
            assert!(error.contains("role `unknown-role`"), "{error}");
            assert_eq!(core.receive(), Err(error));
            assert_eq!(
                [core.scene.header.revision, interim.scene.header.revision],
                [revision; 2]
            );
        } else {
            run.checkpoint(name, &mut core, &mut interim);
            assert!(run.other.is_none(), "{:?}", run.other);
            assert!(core.scene.header.revision > revision);
        }
    }
}

#[cfg(exact_native)]
#[test]
fn a_native_alert_keeps_its_own_text_and_buttons_as_the_role_changes() {
    let source = r#"component App
  state role = "alertdialog"
  action change(value: string)
    role = value
  view
    column role=role aria-label="Outer"
      text "Body"
      column role="alertdialog"
        text "Inner"
      button "Act" press=noop
      text "choose" input=change testId="choose"
  action noop
    role = role
"#;
    let plan = without_styles(contract::compile(source).unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for (name, count) in [("status", 1), ("alertdialog", 2)] {
        let input = Input::Type("choose".into(), name.into());
        for verdict in [
            case_input(&mut core, &input),
            case_input(&mut interim, &input),
        ] {
            assert_eq!(verdict, Ok((Verdict::Queued, Verdict::Accepted)));
        }
        run.checkpoint(name, &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        assert_eq!(core.scene.tables().sides.dialogs.len(), count);
    }
}

#[cfg(all(exact_native, debug_assertions))]
#[test]
fn a_closed_tab_role_projects_only_the_edited_node() {
    let source = format!(
        "component App\n  state picked = false\n  action toggle\n    picked = !picked\n  view\n    view role=\"tablist\"\n      button \"First\" testId=\"first\" role=(picked ? \"tab\" : \"status\") press=toggle\n{}",
        "      view role=\"tab\" aria-label=\"Another\"\n".repeat(15)
            + "      view role=(picked ? \"tab\" : \"tab\")\n"
    );
    let plan = without_styles(contract::compile(&source).unwrap());
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let initial = core.engine.table_work().unwrap().sites_projected;
    let edit = Input::Tap("first".into());
    assert_eq!(
        case_input(&mut core, &edit),
        Ok((Verdict::Queued, Verdict::Accepted))
    );
    assert_eq!(
        case_input(&mut interim, &edit),
        Ok((Verdict::Queued, Verdict::Accepted))
    );
    run.checkpoint("tab role", &mut core, &mut interim);
    let projected = core.engine.table_work().unwrap().sites_projected - initial;
    println!("{initial} sites projected at open, {projected} for one changed tab role");
    assert!(run.class() <= 1, "{:?}", run.every);
    assert_eq!(projected, 1);
}

#[cfg(exact_native)]
#[test]
fn a_closed_role_with_an_alert_arm_publishes_the_dialog_after_an_edit() {
    let source = r#"component App
  state active = false
  action toggle
    active = !active
  view
    view role=(active ? "alertdialog" : "status") aria-label="Notice" testId="notice"
      text "Ready" testId="ready"
      button "Toggle" press=toggle testId="toggle"
"#;
    let mut plan = without_styles(contract::compile(source).unwrap());
    for (name, prop, value) in [
        ("notice", PropId::Closedby, Value::str("any")),
        ("ready", PropId::AlertPart, Value::str("title")),
        ("toggle", PropId::Destructive, Value::Bool(true)),
    ] {
        let target = subject(&plan, name);
        let mut builder = PlanBuilder::from_plan(plan);
        let expr = builder.constant(&value);
        plan = with_binding(
            builder.finish().unwrap(),
            target,
            BindingKind::Prop,
            prop as u16,
            Some(expr),
        );
    }
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(core.scene.tables().sides.dialogs.is_empty());
    for count in [1, 0] {
        let edit = Input::Tap("toggle".into());
        for v in [
            case_input(&mut core, &edit),
            case_input(&mut interim, &edit),
        ] {
            assert_eq!(v, Ok((Verdict::Queued, Verdict::Accepted)));
        }
        run.checkpoint("toggle alert role", &mut core, &mut interim);
        assert!(run.class() <= 1, "{:?}", run.every);
        let sides = core.scene.tables().sides;
        assert_eq!(sides.dialogs.len(), count);
        if count == 1 {
            let (dialog, _) = sides.dialogs.values().next().unwrap();
            assert_eq!((dialog.kind, dialog.closedby), (2, 2));
            let rows = sides
                .dialogparts
                .values()
                .map(|(r, _)| (r.part, r.style))
                .collect::<Vec<_>>();
            assert_eq!(rows, vec![(1, 0), (4, 2)]);
        } else {
            assert!(sides.dialogparts.is_empty());
        }
    }
}
