use super::*;

#[test]
#[ignore = "builds Product Tabs and exercises its controls in AppKit offscreen"]
fn selecting_a_product_section_in_appkit() {
    let ws = workspace_root();
    let out = ws.join("target/macos-tab-window");
    let home = exercise_window(
        &ws.join("apps/product-tabs"),
        &out,
        "Product",
        include_str!("TabWindow.swift"),
        false,
    );
    fs::copy(home.path().join("tabs.png"), out.join("tabs.png")).unwrap();
}
