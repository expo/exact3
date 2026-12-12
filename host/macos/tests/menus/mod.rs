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
