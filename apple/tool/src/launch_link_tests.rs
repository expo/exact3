use super::*;
use serde_json::json;

#[test]
fn manifest_launch_link_defaults_and_refuses_wrong_values() {
    for (manifest, expected) in [
        (json!({}), true),
        (json!({"apple": {}}), true),
        (json!({"apple": {"launchLink": true}}), true),
        (json!({"apple": {"launchLink": false}}), false),
    ] {
        assert_eq!(launch_link(&manifest).unwrap(), expected);
    }
    for value in [json!(null), json!("false"), json!(0), json!([]), json!({})] {
        let error = launch_link(&json!({"apple": {"launchLink": value}}))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("apple.launchLink must be true or false; use false to opt out"),
            "{error}"
        );
    }
    for value in [json!(null), json!(false), json!("off"), json!([])] {
        assert!(launch_link(&json!({"apple": value}))
            .unwrap_err()
            .to_string()
            .contains("apple must be an object"));
    }
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../app.schema.json")).unwrap();
    assert_eq!(
        schema["properties"]["apple"]["properties"]["launchLink"]["type"],
        "boolean"
    );
    assert_eq!(
        schema["properties"]["apple"]["properties"]["launchLink"]["default"],
        true
    );
}

#[test]
fn wrong_manifest_value_refuses_before_compilation() {
    let directory = root().join(format!("target/launch-link/invalid-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("app.json"), json!({"app": {"id": "org.exact.invalid", "name": "Invalid"}, "apple": {"launchLink": "false"}}).to_string()).unwrap();
    let error = build_app_from(
        Options {
            simulator: true,
            development: false,
            reference: false,
        },
        "hello",
        &directory.join("missing.contract"),
    )
    .unwrap_err();
    fs::remove_dir_all(directory).unwrap();
    assert!(
        error
            .to_string()
            .contains("apple.launchLink must be true or false; use false to opt out"),
        "{error}"
    );
}

#[test]
fn worlds_manifest_plist_and_swift_hooks_add_zero_cost_to_hello() {
    // Missing or empty worlds map succeeds with empty map.
    assert!(worlds(&json!({})).unwrap().is_empty());
    assert!(worlds(&json!({"worlds": {}})).unwrap().is_empty());

    // Valid worlds map parses surface -> crate cleanly.
    let parsed = worlds(&json!({"worlds": {"world": "exact-game-plant-life"}})).unwrap();
    assert_eq!(
        parsed.get("world").map(String::as_str),
        Some("exact-game-plant-life")
    );

    // Invalid worlds declarations refuse with actionable errors.
    for bad in [
        json!({"worlds": []}),
        json!({"worlds": {"world": ""}}),
        json!({"worlds": {"world": 42}}),
        json!({"worlds": {"": "exact-game-plant-life"}}),
    ] {
        assert!(worlds(&bad).is_err(), "expected refusal for {bad}");
    }

    // Schema documents the optional worlds object.
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../app.schema.json")).unwrap();
    assert_eq!(schema["properties"]["worlds"]["type"], "object");

    // Info.plist emits CADisableMinimumFrameDurationOnPhone and MinimumOSVersion 17.0
    // (required by CAMetalDisplayLink) ONLY when high_refresh is true.
    let hello_plist = plist_for_world("org.exact.hello", false, false);
    assert!(!hello_plist.contains("CADisableMinimumFrameDurationOnPhone"));
    assert!(hello_plist.contains("<key>MinimumOSVersion</key><string>16.0</string>"));
    let world_plist = plist_for_world("org.exact.plant-life", false, true);
    assert!(world_plist.contains("<key>CADisableMinimumFrameDurationOnPhone</key><true/>"));
    assert!(world_plist.contains("<key>MinimumOSVersion</key><string>17.0</string>"));

    // SwiftHooks emits inline nil for hello (zero codegen), SceneCanvas for 2D canvas,
    // and WorldView for world apps.
    let emit = |hooks: swift_hooks::SwiftHooks| {
        let mut out = String::new();
        hooks.emit(&mut out);
        out
    };
    let hello_hooks = emit(swift_hooks::SwiftHooks::default());
    assert!(hello_hooks.contains("func canvasViewType() -> UIView.Type? { nil }"));
    assert!(hello_hooks.contains("@inline(__always) func attachWorldSurface(_ view: UIView) {}"));
    assert!(hello_hooks.contains("@inline(__always) func drainWorldPosts() {}"));
    assert!(!hello_hooks.contains("exact_session_set_surface_record"));
    assert!(!hello_hooks.contains("exact_session_take_surface_posts"));
    let canvas_hooks = emit(swift_hooks::SwiftHooks {
        canvas: true,
        ..swift_hooks::SwiftHooks::default()
    });
    assert!(canvas_hooks.contains("func canvasViewType() -> UIView.Type? { SceneCanvas.self }"));
    let world_hooks = emit(swift_hooks::SwiftHooks {
        canvas: true,
        worlds: true,
        world_surfaces: vec!["world".to_string()],
        ..swift_hooks::SwiftHooks::default()
    });
    assert!(world_hooks.contains("func canvasViewType() -> UIView.Type? { WorldView.self }"));
    assert!(world_hooks.contains("exact_session_set_surface_record"));
    assert!(world_hooks.contains("exact_session_take_surface_posts"));
    assert!(world_hooks.contains(
        r#"func canvasViewType(forSurface name: String) -> UIView.Type? { ["world"].contains(name) ? WorldView.self : SceneCanvas.self }"#
    ));
}
