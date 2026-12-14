use super::{exercise_window, workspace_root};

#[test]
#[ignore = "builds Pickup and exercises its native pop-up button offscreen"]
fn choosing_a_pickup_location() {
    let ws = workspace_root();
    exercise_window(
        &ws.join("host/macos/tests/select"),
        &ws.join("target/macos-pickup-window"),
        "Pickup",
        include_str!("PickupWindow.swift"),
        false,
    );
}
