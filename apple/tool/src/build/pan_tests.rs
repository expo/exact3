use super::SwiftHooks;

#[test]
fn a_pan_without_styles_selects_input_and_the_uikit_scroll_policy() {
    let plan = contract::compile("component App:\n  state x = 0\n  action shift(dx: number, dy: number):\n    x = x + dx\n  view:\n    view pan=shift\n").unwrap();
    assert!(crate::selection::uses_box_transforms(&plan));
    assert!(super::super::plan_uses_gesture_commits(&plan));
    assert!(!exact_apple_stamp::gesture::needs_gesture_bridge(&plan));
    let captured =
        crate::build::captured_inputs::CapturedInputs::for_plan(&plan, false, false, false, false)
            .unwrap();
    assert!(captured.shown);
    crate::admit::ios_links(&plan, false, false, true, true).unwrap();
    assert!(exact_core_link::emit_native(&plan, false, false, true, true).is_err());
    exact_core_link::emit_appkit(&plan, false, false, true, true).unwrap();
    let mut wired = String::new();
    SwiftHooks {
        transform: true,
        layout_pan: exact_core_plan::presentation::hears_pan(&plan),
        ..Default::default()
    }
    .emit(&mut wired);
    assert!(wired.contains("host.nativeInput(target, .pancancel"));
    assert!(wired.contains("target.target.generation == generation"));
    assert!(!wired.contains("ExactGestureBridge"));

    let mut passive = String::new();
    SwiftHooks {
        transform: true,
        gesture_commits: true,
        ..Default::default()
    }
    .emit(&mut passive);
    assert!(passive.contains("return ScrollPolicyPan("));
    assert!(!passive.contains("return LayoutPan"));
}

#[test]
fn a_pan_cannot_share_a_moving_box_or_select_a_canvas() {
    let plan = contract::compile(
        r#"component App:
  state x = 0
  action shift(dx: number, dy: number):
    x = x + dx
  view:
    column:
      view pan=shift
      view pan=shift gesture="swipe(both, knee=28, commit=56)"
"#,
    )
    .unwrap();
    assert_eq!(crate::selection::style_refusals(&plan), vec![(2, "pan")]);
    assert_eq!(
        crate::selection::style_refusals_for_product(&plan, false, true),
        vec![(1, "pan"), (2, "pan")]
    );
}
