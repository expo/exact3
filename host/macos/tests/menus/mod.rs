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
