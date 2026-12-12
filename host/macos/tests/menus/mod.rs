use super::{exercise_window, workspace_root};

#[test]
#[ignore = "builds a macOS app and checks the live AppKit menu bar offscreen"]
fn menu_commands_follow_the_key_window() {
    let ws = workspace_root();
    let _home = exercise_window(
        &ws.join("host/macos/tests/menus"),
        &ws.join("target/macos-menu-window"),
        "Commands",
        include_str!("MenuWindow.swift"),
        false,
    );
}

#[test]
fn menu_names_and_sections_keep_the_existing_placement_rules() {
    let source = include_str!("app.contract");
    contract::compile(source).expect("named menu with sections and a Dock command");
    for invalid in [
        "message",
        "menu()",
        "menu(  )",
        "menu(File)",
        "menu(Broken",
        "menu(Foo)edit",
        "menu(A) menu(B)",
        "file menu(Message)",
        "status menu(Message)",
        "separator",
        "separator none",
        "separator dock",
        "file separator separator",
        "dock dock menu(Message)",
    ] {
        let bad = source.replace("separator menu(Message)", invalid);
        assert!(contract::compile(&bad).is_err(), "admitted {invalid}");
    }
}

#[test]
fn a_title_selects_tooltips_independently_of_menus() {
    use exact_macos::{
        build::{emit_links, select_for_plan},
        MacosAppConfig,
    };

    for (attr, help) in [(r#" title="Save this note""#, true), ("", false)] {
        let plan = contract::compile(&format!(
            "component App:\n  view:\n    text \"Save\"{attr}\n"
        ))
        .unwrap();
        let selected = select_for_plan(&plan, &MacosAppConfig::defaults_for("title"), true);
        assert!(!selected.menus);
        let (_, links) = emit_links(&selected);
        assert_eq!(links.contains("SceneTable.advisorytitle"), help);
        assert!(!links.contains("ExactSceneMenuCommand"));
    }
}
