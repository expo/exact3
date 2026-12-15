use super::*;
use std::fs;

fn compile_ios_plan(source: &str) -> (tempfile::TempDir, exact_plan::Plan) {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.contract");
    fs::write(&entry, source).unwrap();
    fs::write(
        dir.path().join("app.json"),
        r#"{"app":{"id":"org.exact.test","name":"Test"}}"#,
    )
    .unwrap();
    let compiled = contract::compile_path_ported_for_target(&entry, "ios").unwrap();
    let plan = match compiled {
        contract::PortCompiled::Ordinary(plan, _) => plan,
        contract::PortCompiled::Collection(_) => panic!("expected ordinary plan"),
    };
    (dir, plan)
}

#[test]
fn date_picker_admits_a_controlled_time_and_refuses_canvas() {
    let source = r#"component App:
  state meal = "12:30"
  action choose(v: string):
    meal = v
  view:
    main:
      input type="time" value=meal input=choose change=choose aria-label="Meal time"
"#;
    let (dir, plan) = compile_ios_plan(source);
    admit_ios_plan(&plan, dir.path(), false).unwrap();
    check_ios_plan(&plan, dir.path(), false, false).unwrap();

    let (_, canvas) = compile_ios_plan(&format!(
        "{source}      canvas surface=rectangle(20,\"#14954a\") width=40 height=32\n"
    ));
    let drawers = crate::root().join("apple/tool/tests/canvas/resident");
    let refusals = admit_ios_plan(&canvas, &drawers, false).unwrap_err();
    assert_eq!(
        refusals[0].key.as_deref(),
        Some("host.ios.unpresented-control.time")
    );
    assert_eq!(refusals[0].nodes, [NodesId(1)]);
    assert!(product_refusals(&canvas, true, false)
        .iter()
        .any(|r| r.contains("time")));
}

#[test]
fn date_picker_rejects_unsupported_clock_precision_and_overnight_bounds() {
    for attrs in [
        r#"value="10:20:30""#,
        r#"min="20:00" max="06:00""#,
        r#"step="30""#,
    ] {
        let source = format!(
            "component App:\n  view:\n    input type=\"time\" {attrs} aria-label=\"Time\"\n"
        );
        let (dir, plan) = compile_ios_plan(&source);
        let refusals = admit_ios_plan(&plan, dir.path(), false).unwrap_err();
        assert!(refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.time-precision")));
    }
}

#[test]
fn date_picker_admits_a_controlled_date_and_refuses_canvas() {
    let source = r#"component App:
  state day = "2024-02-29"
  action choose(v: string):
    day = v
  view:
    main:
      input type="date" value=day input=choose change=choose aria-label="Sample date"
"#;
    let (dir, plan) = compile_ios_plan(source);
    admit_ios_plan(&plan, dir.path(), false).unwrap();
    check_ios_plan(&plan, dir.path(), false, false).unwrap();

    let (_, canvas) = compile_ios_plan(&format!(
        "{source}      canvas surface=rectangle(20,\"#14954a\") width=40 height=32\n"
    ));
    let drawers = crate::root().join("apple/tool/tests/canvas/resident");
    let refusals = admit_ios_plan(&canvas, &drawers, false).unwrap_err();
    assert_eq!(
        refusals[0].key.as_deref(),
        Some("host.ios.unpresented-control.date")
    );
    assert_eq!(refusals[0].nodes, [NodesId(1)]);
    assert!(product_refusals(&canvas, true, false)
        .iter()
        .any(|r| r.contains("date")));
}

#[test]
fn select_uses_the_native_control_catalogue_during_admission() {
    let (dir, plan) = compile_ios_plan(
        r#"component App:
  state sort = "a"
  action choose(v: string):
    sort = v
  view:
    select value=sort change=choose aria-label="Sort":
      option "A" value="a"
      option "B" value="b"
"#,
    );
    assert!(exact_core_link::plan_uses_select(&plan));
    admit_ios_plan(&plan, dir.path(), false).unwrap();
    check_ios_plan(&plan, dir.path(), false, false).unwrap();

    let (_dir, canvas) = compile_ios_plan(
        r##"component App:
  view:
    main:
      select aria-label="Sort":
        option "A" value="a"
      canvas surface=rectangle(20,"#14954a") width=40 height=32
"##,
    );
    assert!(product_refusals(&plan, false, false).is_empty());
    let build = product_refusals(&canvas, true, false);
    assert_eq!(build.len(), 1);
    assert!(build[0].contains("select"), "{build:?}");
    let drawers = crate::root().join("apple/tool/tests/canvas/resident");
    let refusals = admit_ios_plan(&canvas, &drawers, false).unwrap_err();
    assert_eq!(refusals.len(), 1);
    assert_eq!(
        refusals[0].key.as_deref(),
        Some("host.ios.unpresented-control.select")
    );
    assert_eq!(refusals[0].nodes, [NodesId(1)]);

    let (dir, mixed) = compile_ios_plan(
        r#"component App:
  view:
    main:
      select aria-label="Sort":
        option "A" value="a"
      row role="combobox":
        text "Other"
"#,
    );
    let rejected = admit_ios_plan(&mixed, dir.path(), false).unwrap_err();
    assert_eq!(rejected.len(), 1);
    assert_eq!(
        rejected[0].key.as_deref(),
        Some("host.ios.unpresented-role.combobox")
    );
    assert_eq!(rejected[0].nodes, [NodesId(3)]);
}

#[test]
fn a_switch_is_admitted_as_a_native_control_and_its_role_stays_with_it() {
    let switch = r#"component App:
  state on = false
  action toggle(v: bool):
    on = v
  view:
    main:
      input type="checkbox" switch checked=on change=toggle aria-label="Wi-Fi"
"#;
    let (dir, plan) = compile_ios_plan(switch);
    admit_ios_plan(&plan, dir.path(), false).unwrap();
    check_ios_plan(&plan, dir.path(), false, false).unwrap();
    assert!(product_refusals(&plan, false, false).is_empty());
    let build = product_refusals(&plan, true, false);
    assert!(build.len() == 1 && build[0].contains("switch"), "{build:?}");

    let (dir, button) = compile_ios_plan(
        r#"component App:
  state on = false
  action flip:
    on = !on
  view:
    main:
      button role="switch" aria-checked=on press=flip:
        text "Wi-Fi"
"#,
    );
    let refused = admit_ios_plan(&button, dir.path(), false).unwrap_err();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(
        refused[0].key.as_deref(),
        Some("host.ios.unpresented-role.switch")
    );
}

#[test]
fn refuses_uikit_unpresented_aria_roles_and_admits_presented_roles() {
    let (dir, alert_plan) = compile_ios_plan(
        "component App:\n  view:\n    main:\n      row(role=\"alert\"):\n        text(\"Failed\")\n",
    );
    admit_ios_plan(&alert_plan, dir.path(), false).unwrap();
    let (dir, article_plan) = compile_ios_plan(
        "component App:\n  view:\n    main:\n      row(role=\"article\"):\n        text(\"Read\")\n",
    );
    let refusals = admit_ios_plan(&article_plan, dir.path(), false).unwrap_err();
    assert!(
        refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-role.article")),
        "expected unpresented-role.article refusal, got: {refusals:?}"
    );

    let (dir_dyn, dyn_plan) = compile_ios_plan(
        "component App:\n  state urgent = false\n  view:\n    main:\n      row(role=(urgent ? \"article\" : \"status\")):\n        text(\"Notice\")\n",
    );
    let dyn_refusals = admit_ios_plan(&dyn_plan, dir_dyn.path(), false).unwrap_err();
    assert!(
        dyn_refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-role.article")),
        "dynamic ternary role reaching article must be refused, got: {dyn_refusals:?}"
    );

    let (dir_invalid, invalid_plan) = compile_ios_plan(
        "component App:\n  view:\n    main:\n      row(role=\"doc-noteref\"):\n        text(\"Note\")\n",
    );
    let invalid_refusals = admit_ios_plan(&invalid_plan, dir_invalid.path(), false).unwrap_err();
    assert!(
        invalid_refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.invalid-role")),
        "excluded role must be refused, got: {invalid_refusals:?}"
    );

    let (dir_ok, status_plan) = compile_ios_plan(
        "component App:\n  view:\n    main:\n      text(\"Saved\", role=\"status\")\n",
    );
    admit_ios_plan(&status_plan, dir_ok.path(), false).unwrap();
}

#[test]
fn ios_links_sheet_properties_only_on_dialogs() {
    let source = r#"component App:
  view:
    main:
      button commandfor="sheet" command="show-modal":
        text "Open"
      dialog id="sheet" navigationDetent="medium large" navigationGrabber="visible":
        text "Contents"
"#;
    let (dir, plan) = compile_ios_plan(source);
    admit_ios_plan(&plan, dir.path(), false).unwrap();
    let (dir, column) = compile_ios_plan(
        r#"component App:
  view:
    main:
      column navigationDetent="medium large" navigationGrabber="visible":
        text "Contents"
"#,
    );
    let refused = admit_ios_plan(&column, dir.path(), false).unwrap_err();
    assert!(
        refused
            .iter()
            .any(|r| r.key.as_deref() == Some("prop.navigationDetent")
                && r.message.contains("prop.navigationGrabber")),
        "{refused:?}"
    );
}

#[test]
fn refuses_uikit_unpresented_popovers_and_admits_alertdialog_close_and_dialogs() {
    let (dir, popover_plan) = compile_ios_plan(
        "component App:\n  view:\n    main:\n      button(popovertarget=\"menu\"):\n        text(\"Open\")\n      column(id=\"menu\", popover=\"auto\"):\n        text(\"Item\")\n",
    );
    let refusals = admit_ios_plan(&popover_plan, dir.path(), false).unwrap_err();
    assert!(
        refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "expected unpresented-popover refusal, got: {refusals:?}"
    );

    // Popover root with mixed-case "AlertDialog" does not match native.rs exact `== "alertdialog"`.
    let (dir_case, case_plan) = compile_ios_plan(
        "component App:\n  view:\n    main:\n      column(id=\"warn\", popover=\"auto\", role=\"AlertDialog\"):\n        text(\"Warn\")\n",
    );
    let case_refusals = admit_ios_plan(&case_plan, dir_case.path(), false).unwrap_err();
    assert!(
        case_refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "mixed-case AlertDialog popover must be refused to match Dialogs::entry, got: {case_refusals:?}"
    );

    // `popovertarget` + `popovertargetaction="hide"` without an alertdialog popover target must fail.
    let (dir_orphan, orphan_plan) = compile_ios_plan(
        "component App:\n  view:\n    main:\n      button(popovertarget=\"missing\", popovertargetaction=\"hide\"):\n        text(\"Hide\")\n",
    );
    let orphan_refusals = admit_ios_plan(&orphan_plan, dir_orphan.path(), false).unwrap_err();
    assert!(
        orphan_refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "popovertarget hide targeting missing/non-alertdialog must be refused, got: {orphan_refusals:?}"
    );

    // `popovertarget` combined with `commandfor` is refused by native.rs (`popover_close_of` returns None).
    let (dir_both, both_plan) = compile_ios_plan(
        "component App:\n  state closed = false\n  action dismiss:\n    closed = true\n  view:\n    main:\n      column(id=\"warn\", popover=\"auto\", role=\"alertdialog\"):\n        text(\"Warn\")\n        button(press=dismiss, popovertarget=\"warn\", popovertargetaction=\"hide\", commandfor=\"warn\", command=\"close\"):\n          text(\"Dismiss\")\n",
    );
    let both_refusals = admit_ios_plan(&both_plan, dir_both.path(), false).unwrap_err();
    assert!(
        both_refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "popovertarget + commandfor must be refused to match Dialogs::publish, got: {both_refusals:?}"
    );

    // `popovertargetaction="hide"` targeting a declared alertdialog popover without commandfor is admitted.
    let (dir_alert_hide, alert_hide_plan) = compile_ios_plan(
        "component App:\n  state closed = false\n  action dismiss:\n    closed = true\n  view:\n    main:\n      column(id=\"warn\", popover=\"auto\", role=\"alertdialog\"):\n        text(\"Warn\")\n        button(press=dismiss, popovertarget=\"warn\", popovertargetaction=\"hide\"):\n          text(\"OK\")\n",
    );
    admit_ios_plan(&alert_hide_plan, dir_alert_hide.path(), false).unwrap();

    // `command="toggle-popover"` (static or dynamic branch) is refused.
    let (dir_cmd, cmd_plan) = compile_ios_plan(
        "component App:\n  state pop = false\n  view:\n    main:\n      button(commandfor=\"d\", command=(pop ? \"toggle-popover\" : \"show-modal\")):\n        text(\"Toggle\")\n      dialog(id=\"d\"):\n        text(\"Body\")\n",
    );
    let cmd_refusals = admit_ios_plan(&cmd_plan, dir_cmd.path(), false).unwrap_err();
    assert!(
        cmd_refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "dynamic command reaching toggle-popover must be refused, got: {cmd_refusals:?}"
    );

    let (dir_dlg, dlg_plan) = compile_ios_plan(
        "component App:\n  view:\n    main:\n      button(commandfor=\"d\", command=\"show-modal\"):\n        text(\"Open\")\n      dialog(id=\"d\"):\n        text(\"Body\")\n",
    );
    admit_ios_plan(&dlg_plan, dir_dlg.path(), false).unwrap();

    // Conditional empty/non-matching arms on popover role, action, and target fail closed (`closed_string_words`).
    let (dir_null_role, null_role_plan) = compile_ios_plan(
        "component App:\n  state active = true\n  view:\n    main:\n      column(id=\"warn\", popover=\"auto\", role=(active ? \"alertdialog\" : \"\")):\n        text(\"Warn\")\n",
    );
    assert!(
        admit_ios_plan(&null_role_plan, dir_null_role.path(), false)
            .unwrap_err()
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "conditional empty role on popover root must be refused"
    );

    let (dir_null_act, null_act_plan) = compile_ios_plan(
        "component App:\n  state active = true\n  action dismiss:\n    active = false\n  view:\n    main:\n      column(id=\"warn\", popover=\"auto\", role=\"alertdialog\"):\n        text(\"Warn\")\n        button(press=dismiss, popovertarget=\"warn\", popovertargetaction=(active ? \"hide\" : \"\")):\n          text(\"OK\")\n",
    );
    assert!(
        admit_ios_plan(&null_act_plan, dir_null_act.path(), false)
            .unwrap_err()
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "conditional empty popovertargetaction must be refused"
    );

    let (dir_null_tgt, null_tgt_plan) = compile_ios_plan(
        "component App:\n  state active = true\n  action dismiss:\n    active = false\n  view:\n    main:\n      column(id=\"warn\", popover=\"auto\", role=\"alertdialog\"):\n        text(\"Warn\")\n        button(press=dismiss, popovertarget=(active ? \"warn\" : \"\"), popovertargetaction=\"hide\"):\n          text(\"OK\")\n",
    );
    assert!(
        admit_ios_plan(&null_tgt_plan, dir_null_tgt.path(), false)
            .unwrap_err()
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "conditional empty popovertarget must be refused"
    );

    // Conditional multi-branch alertdialog ID, shadowed ID, and out-of-scope conditional alertdialog must be refused.
    let (dir_branch_id, branch_id_plan) = compile_ios_plan(
        "component App:\n  state active = false\n  action dismiss:\n    active = true\n  view:\n    main:\n      column(id=(active ? \"warn\" : \"other\"), popover=\"auto\", role=\"alertdialog\"):\n        text(\"Warn\")\n      button(press=dismiss, popovertarget=\"warn\", popovertargetaction=\"hide\"):\n        text(\"OK\")\n",
    );
    assert!(
        admit_ios_plan(&branch_id_plan, dir_branch_id.path(), false)
            .unwrap_err()
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "multi-branch conditional alertdialog ID must be refused"
    );

    let (dir_shadow, shadow_plan) = compile_ios_plan(
        "component App:\n  state closed = false\n  action dismiss:\n    closed = true\n  view:\n    main:\n      row(id=\"warn\"):\n        text(\"Shadow\")\n      column(id=\"warn\", popover=\"auto\", role=\"alertdialog\"):\n        text(\"Warn\")\n        button(press=dismiss, popovertarget=\"warn\", popovertargetaction=\"hide\"):\n          text(\"OK\")\n",
    );
    assert!(
        admit_ios_plan(&shadow_plan, dir_shadow.path(), false)
            .unwrap_err()
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "shadowed alertdialog ID must be refused"
    );

    let (dir_scope_bad, scope_bad_plan) = compile_ios_plan(
        "component App:\n  state show = false\n  action dismiss:\n    show = false\n  view:\n    main:\n      if show:\n        column(id=\"warn\", popover=\"auto\", role=\"alertdialog\"):\n          text(\"Warn\")\n          button(press=dismiss, popovertarget=\"warn\", popovertargetaction=\"hide\"):\n            text(\"Inside\")\n      button(press=dismiss, popovertarget=\"warn\", popovertargetaction=\"hide\"):\n        text(\"Outside\")\n",
    );
    assert!(
        admit_ios_plan(&scope_bad_plan, dir_scope_bad.path(), false)
            .unwrap_err()
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "unconditional button targeting conditional alertdialog must be refused"
    );

    let (dir_scope_ok, scope_ok_plan) = compile_ios_plan(
        "component App:\n  state show = false\n  action dismiss:\n    show = false\n  view:\n    main:\n      if show:\n        column(id=\"warn\", popover=\"auto\", role=\"alertdialog\"):\n          text(\"Warn\")\n          button(press=dismiss, popovertarget=\"warn\", popovertargetaction=\"hide\"):\n            text(\"OK\")\n",
    );
    admit_ios_plan(&scope_ok_plan, dir_scope_ok.path(), false).unwrap();

    // Unproven dynamic role, open command domain, and orphan literal hide target alongside dynamic alertdialog ID.
    let (dir_open_role, open_role_plan) = compile_ios_plan(
        "component App:\n  state raw = \"status\"\n  action edit(v: string):\n    raw = v\n  view:\n    main:\n      input(aria-label=\"Role\", value=raw, input=edit)\n      row(role=raw):\n        text(\"Body\")\n",
    );
    assert!(
        admit_ios_plan(&open_role_plan, dir_open_role.path(), false)
            .unwrap_err()
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unproven-role")),
        "open dynamic role domain must be refused"
    );

    let (dir_open_cmd, open_cmd_plan) = compile_ios_plan(
        "component App:\n  state raw = \"show-modal\"\n  action edit(v: string):\n    raw = v\n  view:\n    main:\n      input(aria-label=\"Cmd\", value=raw, input=edit)\n      button(commandfor=\"d\", command=raw):\n        text(\"Open\")\n      dialog(id=\"d\"):\n        text(\"Body\")\n",
    );
    assert!(
        admit_ios_plan(&open_cmd_plan, dir_open_cmd.path(), false)
            .unwrap_err()
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "open dynamic command domain must be refused"
    );

    let (dir_dyn_orphan, dyn_orphan_plan) = compile_ios_plan(
        "component App:\n  state dyn_id = \"warn\"\n  action edit(v: string):\n    dyn_id = v\n  view:\n    main:\n      input(aria-label=\"Id\", value=dyn_id, input=edit)\n      column(id=dyn_id, popover=\"auto\", role=\"alertdialog\"):\n        text(\"Warn\")\n      button(popovertarget=\"orphan\", popovertargetaction=\"hide\"):\n        text(\"Hide\")\n",
    );
    assert!(
        admit_ios_plan(&dyn_orphan_plan, dir_dyn_orphan.path(), false)
            .unwrap_err()
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-popover")),
        "orphan literal popovertarget alongside dynamic alertdialog ID must be refused"
    );

    let (dir, plan) = compile_ios_plan(
        "component App:\n  view:\n    main:\n      input(aria-label=\"Field\", type=\"datetime-local\")\n",
    );
    assert!(admit_ios_plan(&plan, dir.path(), false)
        .unwrap_err()
        .iter()
        .any(|r| r.key.as_deref() == Some("host.ios.unpresented-control.datetime-local")));
}

#[test]
fn file_picker_selects_only_uikit_and_delivers_a_typed_list() {
    let (dir, plan) = compile_ios_plan(
        r#"component App:
  state n = 0
  action picked(files: Picked[]):
    n = files.length
  view:
    input type="file" accept="image/*" multiple change=picked aria-label="Choose Photos"
"#,
    );
    admit_ios_plan(&plan, dir.path(), false).unwrap();
    assert!(crate::selection::file_picker(&plan, false, false));
    assert!(!crate::selection::file_picker(&plan, true, false));
    let (_, plain) = compile_ios_plan("component App:\n  view:\n    text \"hello\"\n");
    assert!(!crate::selection::file_picker(&plain, false, false));
}

#[test]
fn bar_menu_needs_a_local_target_and_actionable_rows() {
    let source = r#"routes nav:
  home "/"
component App:
  state checked = false
  action toggle:
    checked = !checked
  view:
    main:
      for e in stack(nav) key=e.id:
        column navigationKey=`${e.id}`:
          header:
            h2 "Page"
            row role="group":
              button popovertarget="choices" testId="open":
                text "Collections"
          column id="choices" popover="auto" role="menu" testId="menu":
            for i in ["Lake", "City"] key=i:
              button role="menuitemcheckbox" aria-checked=checked press=toggle popovertarget="choices" popovertargetaction="hide" testId=i:
                text i
"#;
    let (dir, plan) = compile_ios_plan(source);
    admit_ios_plan(&plan, dir.path(), false).unwrap();
    let history = source.replace("header:", "head title=\"History\"\n          header:");
    let conditional = source.replace(
        "h2 \"Page\"",
        "if checked:\n              head title=\"Checked\"\n            h2 \"Page\"",
    );
    for fixture in [history, conditional] {
        let (dir, plan) = compile_ios_plan(&fixture);
        admit_ios_plan(&plan, dir.path(), false).unwrap();
    }
    for (from, to) in [
        ("popover=\"auto\"", "popover=\"manual\""),
        ("press=toggle ", ""),
        (
            "popovertarget=\"choices\" testId",
            "popovertarget=\"other\" testId",
        ),
        ("action=\"hide\"", "action=\"show\""),
        ("header:", "column:"),
        ("h2 \"Page\"", "h2 \"Page\"\n            h2 \"More\" display=(checked ? \"flex\" : \"none\")"),
        ("h2 \"Page\"", "for name in [\"Lake\", \"City\"] key=name:\n              h2 name"),
        ("h2 \"Page\"", "h2 \"Page\"\n            h2 \"Second\""),
        ("main:", "main:\n      column contextmenu=toggle contextPopover=\"choices\":\n        text \"Context\""),
        ("navigationKey=", "navigationBar=\"none\" navigationKey="),
        ("header:", "header display=\"none\":"),
        (
            "button popovertarget=",
            "button press=toggle popovertarget=",
        ),
        ("text i", "text i\n                text i"),
    ] {
        let (dir, plan) = compile_ios_plan(&source.replace(from, to));
        assert!(
            admit_ios_plan(&plan, dir.path(), false).is_err(),
            "{from} -> {to}"
        );
    }
}

#[test]
fn context_menu_requires_a_link_and_actionable_submenu() {
    let source = r#"routes nav:
  home "/"
component App:
  state aimed = ""
  state saved = ""
  action aim(item: string):
    aimed = item
  action save:
    saved = aimed
  view:
    main:
      for e in stack(nav) key=e.id:
        column navigationKey=`${e.id}`:
          for item in ["Lake", "City"] key=item:
            link href="/" contextmenu=aim(item) contextPopover=`card-${e.id}` testId=item:
              text item
          column:
            column id=`card-${e.id}` popover="auto" role="menu" testId="root":
              button press=save popovertarget=`card-${e.id}` popovertargetaction="hide":
                image "symbol:heart"
                text "Save"
              button popovertarget=`inner-${e.id}` testId="opener":
                text "Collections"
              column id=`inner-${e.id}` popover="auto" role="menu" testId="inner":
                for trip in ["Lake", "City"] key=trip:
                  button role="menuitemcheckbox" aria-checked=(saved == aimed) press=save popovertarget=`inner-${e.id}` popovertargetaction="hide" testId=trip:
                    text trip
"#;
    let (dir, plan) = compile_ios_plan(source);
    admit_ios_plan(&plan, dir.path(), false).unwrap();
    for (from, to) in [
        ("link href=\"/\"", "column"),
        ("contextPopover=`card-${e.id}`", "contextPopover=\"other\""),
        (
            "contextPopover=`card-${e.id}`",
            "contextPopover=`other-${e.id}`",
        ),
        (
            "button popovertarget=`inner-${e.id}`",
            "button popovertarget=`card-${e.id}`",
        ),
        (
            "press=save popovertarget=`inner-${e.id}`",
            "press=save popovertarget=`other-${e.id}`",
        ),
        ("contextmenu=aim(item) ", ""),
        ("action=\"hide\"", "action=\"show\""),
        ("press=save ", ""),
        ("button popovertarget=", "button press=save popovertarget="),
        ("text trip", "text trip\n                    text \"Other\""),
    ] {
        let (dir, plan) = compile_ios_plan(&source.replace(from, to));
        assert!(
            admit_ios_plan(&plan, dir.path(), false).is_err(),
            "{from} -> {to}"
        );
    }
}

#[test]
fn range_requires_the_native_slider_and_its_own_role() {
    let (dir, plan) = compile_ios_plan(
        r#"component App:
  state level = 4
  view:
    input type="range" min=2 max=9 step=2 bind=level aria-label="Level"
"#,
    );
    admit_ios_plan(&plan, dir.path(), false).unwrap();
    check_ios_plan(&plan, dir.path(), false, false).unwrap();
    assert!(product_refusals(&plan, false, false).is_empty());

    let (_, canvas) = compile_ios_plan(
        r##"component App:
  view:
    main:
      input type="range" aria-label="Level"
      canvas surface=rectangle(20,"#14954a") width=40 height=32
"##,
    );
    assert!(product_refusals(&canvas, true, false)
        .iter()
        .any(|r| r.contains("range")));
    let drawers = crate::root().join("apple/tool/tests/canvas/resident");
    let refused = admit_ios_plan(&canvas, &drawers, false).unwrap_err();
    assert_eq!(refused.len(), 1);
    assert_eq!(
        refused[0].key.as_deref(),
        Some("host.ios.unpresented-control.range")
    );
    assert_eq!(refused[0].nodes, [NodesId(1)]);

    let (dir, mixed) = compile_ios_plan(
        r#"component App:
  view:
    main:
      input type="range" aria-label="Level"
      row role="slider" aria-label="Other":
        text "Other"
"#,
    );
    let refused = admit_ios_plan(&mixed, dir.path(), false).unwrap_err();
    assert_eq!(refused.len(), 1);
    assert_eq!(
        refused[0].key.as_deref(),
        Some("host.ios.unpresented-role.slider")
    );
    assert_eq!(refused[0].nodes, [NodesId(2)]);
}

#[test]
fn range_with_default_bounds_still_selects_the_form_control_row() {
    let (_, plan) = compile_ios_plan(
        "component App:\n  view:\n    input type=\"range\" value=33 aria-label=\"Level\"\n",
    );
    assert!(exact_core_plan::needs_columns(&plan));
}

#[test]
fn check_ios_refuses_url_opens_the_build_cannot_run() {
    let source = |call: &str| {
        format!(
            "component App:\n  action go:\n    {call}\n  view:\n    column:\n      text \"Status\" id=\"status\"\n      button press=go:\n        text \"Open\"\n"
        )
    };
    let keys = |refusals: Vec<IosAdmissionRefusal>| {
        refusals
            .into_iter()
            .filter_map(|r| r.key)
            .collect::<Vec<_>>()
    };
    let (dir, open) = compile_ios_plan(&source("openURL(\"https://example.com/\")"));
    check_ios_plan(&open, dir.path(), false, false).unwrap();
    let origin = keys(check_ios_plan(&open, dir.path(), true, false).unwrap_err());
    assert!(origin.iter().any(|k| k == "command.openURL"), "{origin:?}");
    let (_, canvas) = compile_ios_plan(&format!(
        "{}      canvas surface=rectangle(20,\"#14954a\") width=40 height=32\n",
        source("openURL(\"https://example.com/\")")
    ));
    let drawers = crate::root().join("apple/tool/tests/canvas/resident");
    let canvas = keys(check_ios_plan(&canvas, &drawers, false, false).unwrap_err());
    assert!(canvas.iter().any(|k| k == "command.openURL"), "{canvas:?}");
    let (dir, reply) = compile_ios_plan(&source("openURL(\"https://example.com/\", \"status\")"));
    let reply = keys(check_ios_plan(&reply, dir.path(), false, false).unwrap_err());
    assert!(
        reply.iter().any(|k| k == "command.openURL.reply"),
        "{reply:?}"
    );
}

#[test]
fn svg_path_admission_reports_the_vector_operand_with_and_without_paint() {
    for paint in ["", " fill=\"gray\""] {
        let source = format!(
            "component App:\n  state pathData = \"M0 0 L100 100\"\n  view:\n    svg width=40 height=40 viewBox=\"0 0 100 100\":\n      path d=pathData{paint}\n"
        );
        let (dir, plan) = compile_ios_plan(&source);
        let refused = admit_ios_plan(&plan, dir.path(), false).unwrap_err();
        let [issue] = refused.as_slice() else {
            panic!("{refused:?}")
        };
        assert_eq!(issue.key.as_deref(), Some("host.ios.vector"));
        assert_eq!(issue.nodes, [NodesId(1)]);
        assert!(
            issue.message.contains("dynamic") && issue.message.contains("d"),
            "{issue:?}"
        );
        assert!(issue.guidance.is_some(), "{issue:?}");
        let (dir, fixed) = compile_ios_plan(&source.replace("d=pathData", "d=\"M0 0 L100 100\""));
        admit_ios_plan(&fixed, dir.path(), false).unwrap();
    }
}
