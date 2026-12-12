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
fn refuses_uikit_unpresented_aria_roles_and_admits_presented_roles() {
    let (dir, alert_plan) = compile_ios_plan(
        "component App:\n  view:\n    main:\n      row(role=\"alert\"):\n        text(\"Failed\")\n",
    );
    let refusals = admit_ios_plan(&alert_plan, dir.path(), false).unwrap_err();
    assert!(
        refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-role.alert")),
        "expected unpresented-role.alert refusal, got: {refusals:?}"
    );

    let (dir_dyn, dyn_plan) = compile_ios_plan(
        "component App:\n  state urgent = false\n  view:\n    main:\n      row(role=(urgent ? \"alert\" : \"status\")):\n        text(\"Notice\")\n",
    );
    let dyn_refusals = admit_ios_plan(&dyn_plan, dir_dyn.path(), false).unwrap_err();
    assert!(
        dyn_refusals
            .iter()
            .any(|r| r.key.as_deref() == Some("host.ios.unpresented-role.alert")),
        "dynamic ternary role reaching alert must be refused, got: {dyn_refusals:?}"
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

    // Unpresented form controls outside checkbox/range/radio (date, file, time, datetime-local) are also refused.
    for (ty, expected_key) in [
        ("date", "host.ios.unpresented-control.date"),
        ("time", "host.ios.unpresented-control.time"),
        (
            "datetime-local",
            "host.ios.unpresented-control.datetime-local",
        ),
        ("file", "host.ios.unpresented-control.file"),
    ] {
        let src = format!(
            "component App:\n  view:\n    main:\n      input(aria-label=\"Field\", type=\"{ty}\")\n"
        );
        let (dir_ctrl, ctrl_plan) = compile_ios_plan(&src);
        let ctrl_refusals = admit_ios_plan(&ctrl_plan, dir_ctrl.path(), false).unwrap_err();
        assert!(
            ctrl_refusals
                .iter()
                .any(|r| r.key.as_deref() == Some(expected_key)),
            "expected {expected_key} refusal for input type={ty}, got: {ctrl_refusals:?}"
        );
    }
}
