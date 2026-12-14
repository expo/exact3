use super::*;

#[cfg(target_os = "macos")]
#[test]
fn routed_haptic_update_selects_one_release_for_every_window() {
    use super::super::{DeliveryHooks, SwiftHooks};
    use std::process::Command;

    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("Launch.swift");
    let header = temp.path().join("App.h");
    let bin = temp.path().join("Launch");
    // Each release is represented by its cue byte. The app handle exposes the selected byte.
    std::fs::write(
        &header,
        r#"#include <stdint.h>
#include <stddef.h>
static inline void *exact_app_create(const uint8_t *bytes, size_t count) {
    return count == 1 ? (void *)(uintptr_t)*bytes : NULL;
}
static inline void exact_app_destroy(void *app) {}
"#,
    )
    .unwrap();
    let fixture = include_str!("../../tests/haptics/Routed.swift");
    for ibex_carrier in [false, true] {
        let mut links = String::new();
        SwiftHooks {
            window_host: true,
            in_app_abi: true,
            delivery: DeliveryHooks::View,
            ibex_carrier,
            ..Default::default()
        }
        .emit(&mut links);
        let mut hooks = String::new();
        emit_app_hooks(&mut hooks, true, ibex_carrier);
        assert!(links.contains(&hooks));
        assert!(!links.contains("DeliveryHost.transfer(from: screen"));
        let prepare = links
            .lines()
            .find(|line| line.contains("func prepareIbexCarrier("))
            .unwrap();
        let screen = format!("extension ScreenController {{\n{prepare}\n}}");
        std::fs::write(&source, format!("{fixture}\n{hooks}\n{screen}")).unwrap();
        let mut build = Command::new("xcrun");
        build.args(["swiftc", "-parse-as-library", "-warnings-as-errors"]);
        build.arg("-import-objc-header").arg(&header);
        if ibex_carrier {
            build.args(["-D", "CARRIER"]);
        }
        let output = build.arg(&source).arg("-o").arg(&bin).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(Command::new(&bin).status().unwrap().success());
    }
}

#[test]
fn declared_route_detents_emit_links_swift_table_and_omit_when_unused() {
    let src = r#"
routes nav
  home "/" Home
    sheet "/sheet" modal Sheet detents="medium,large"
    custom "/custom" modal Custom detents="240 60% fit-content large"
    huge "/huge" modal Huge detents="1e70"
component App
  view
    column
      outlet
component Home
  view
    text "Home"
component Sheet
  view
    text "Sheet"
component Custom
  view
    text "Custom"
component Huge
  view
    text "Huge"
"#;
    let plan = contract::compile(src).unwrap();
    let specs = route_detent_specs(&plan);
    assert_eq!(specs.len(), 3);
    assert_eq!(specs[0], (2, vec!["medium".into(), "large".into()]));
    assert_eq!(
        specs[1],
        (
            3,
            vec![
                "240".into(),
                "60%".into(),
                "fit-content".into(),
                "large".into(),
            ]
        )
    );
    assert_eq!(specs[2], (4, vec!["1e70".into()]));
    let mut out = String::new();
    emit_session_hooks(&mut out, true, false, false, false, false, &[], &specs);
    assert!(
        out.contains("case 2: return [.medium(), .large()]"),
        "{out}"
    );
    assert!(
        out.contains("exact.route.3.pt.0")
            && out.contains("CGFloat(2.4e2)")
            && out.contains("exact.route.3.pct.1")
            && out.contains("exact.route.3.fit.2")
            && out.contains("$0.visit == visit")
            && out.contains(".large()")
            && out.contains("CGFloat(1e70)"),
        "{out}"
    );
    // Zero-cost inline stub when no route declares valid detents (P9).
    for empty_specs in [&[][..], &[(9, vec!["bogus".into()])][..]] {
        let mut plain = String::new();
        emit_session_hooks(
            &mut plain,
            true,
            false,
            false,
            false,
            false,
            &[],
            empty_specs,
        );
        assert!(
            plain.contains("@inline(__always) func declaredRouteDetents"),
            "{plain}"
        );
    }
}

#[test]
fn development_templates_link_the_native_effects_a_stamped_plan_can_use() {
    let plain = contract::compile("component App:\n  view:\n    text \"Hello\"\n").unwrap();
    let selectable =
        contract::compile("component App:\n  view:\n    text \"Entry\" user-select=\"text\"\n")
            .unwrap();
    let grouped = contract::compile(
        "component App:\n  view:\n    column user-select=\"text\":\n      text \"One\"\n      text \"Two\"\n",
    )
    .unwrap();
    let painted = contract::compile(r#"component App:
  view:
    column rotate="45deg" background-image="linear-gradient(to top, #000000 0%, #ffffff 100%)" box-shadow="0px 2px 3px #000000":
      text "Entry"
"#).unwrap();
    let files = [
        "SelectableParagraph.swift",
        "TextSelection.swift",
        "TextSelectionLayout.swift",
        "NativeGradient.swift",
        "UIKitGradient.swift",
        "BoxShadowHost.swift",
        "TransformHost.swift",
        "TransitionTiming.swift",
    ];
    let readers = |plan: &exact_plan::Plan, canvas, resident, dynamic_core| {
        let mut sources = Vec::new();
        attach_effect_hosts(
            plan,
            canvas,
            resident,
            dynamic_core,
            crate::selection::uses_box_transforms(plan),
            &mut sources,
        );
        files
            .into_iter()
            .filter(|file| sources.iter().any(|p| p.ends_with(file)))
            .collect::<Vec<_>>()
    };
    assert!(readers(&plain, false, false, false).is_empty());
    assert_eq!(
        readers(&selectable, false, false, false),
        ["SelectableParagraph.swift"]
    );
    assert_eq!(readers(&grouped, false, false, false), files[1..3]);
    assert!(readers(&grouped, true, false, false).is_empty());
    assert_eq!(readers(&painted, false, false, false), files[3..]);
    assert_eq!(readers(&plain, false, true, false), files);
    assert_eq!(readers(&plain, false, false, true), files);
    assert!(readers(&painted, true, false, false).is_empty());
    assert!(readers(&selectable, true, false, false).is_empty());
}
