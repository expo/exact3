//! Regression tests for tactile press feedback (`Table::PressFeedback`) and CSS keyframe
//! animations (`Table::KeyframeAnim`), covering `exact-core-plan` admission, `exact-core-link`
//! P9 predicates & product emission, and `exact-core-engine` scene projection.

use exact_plan::Plan;
use std::path::Path;

fn compile(src: &str) -> Plan {
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}\n{src}"));
    Plan::decode(&plan.encode()).unwrap()
}

#[test]
fn hello_uses_neither_press_feedback_nor_animations() {
    let hello_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
    let compiled = contract::compile_path(&hello_path).expect("compile apps/hello");
    let plan = Plan::decode(&compiled.encode()).unwrap();
    assert!(!exact_core_link::plan_uses_press_feedback(&plan));
    assert!(!exact_core_link::plan_uses_animations(&plan));
}

#[test]
fn admits_press_feedback_and_closed_conditional_keyframes_and_emits_product_links() {
    let src = r##"keyframes onboardingIn
  from opacity=0 translate="0 12px"
  to opacity=1 translate="0 0"

keyframes cardExit
  from opacity=1 scale=1
  to opacity=0 scale=0.92

component App
  state still = false
  state firm = false
  action toggle
    still = !still
    firm = !firm
  view
    column
      box animation=(still ? "none" : "onboardingIn 400ms ease-out 120ms both") -exact-exit-animation="cardExit 200ms ease-in forwards" testId="hero"
        text "Welcome"
      button press=toggle -exact-press-opacity=0.72 testId="cta"
        :active
          scale=(firm ? 1 : 0.96)
          background-color="light-dark(#e5e7eb, #374151)"
        text "Continue"
"##;
    let plan = compile(src);
    assert!(exact_core_link::plan_uses_press_feedback(&plan));
    assert!(exact_core_link::plan_uses_animations(&plan));

    let admission = exact_core_link::admit(&plan).unwrap();
    assert!(
        admission.missing.is_empty(),
        "unexpected admission refusals: {:?}",
        admission.missing
    );

    let ios_admission = exact_core_link::admit_ios(&plan, false).unwrap();
    assert!(
        ios_admission.missing.is_empty(),
        "unexpected iOS admission refusals: {:?}",
        ios_admission.missing
    );

    let non_native_err = exact_core_link::emit(&plan).unwrap_err();
    assert!(
        non_native_err.contains("Table::PressFeedback") && non_native_err.contains("fix:"),
        "non-native emit must refuse press feedback with actionable fix, got: {non_native_err}"
    );
    let emitted = exact_core_link::emit_native(&plan, false, false, true, false)
        .expect("emit native product links");
    assert!(
        emitted.contains("KeyframeAnims(") && emitted.contains("EmptyAnim("),
        "expected KeyframeAnims and EmptyAnim arms in emitted links:\n{emitted}"
    );
    assert!(
        emitted.contains("press_opacity(")
            && emitted.contains("press_scale(")
            && emitted.contains("press_background_color("),
        "expected press feedback paint ops in emitted links:\n{emitted}"
    );
}

#[test]
fn refuses_unsupported_keyframe_property_fail_closed() {
    let src = r##"keyframes badBorder
  from border-top-color="#ff0000"
  to border-top-color="#0000ff"

component App
  view
    box animation="badBorder 300ms linear"
      text "Bad"
"##;
    let plan = compile(src);
    let admission = exact_core_link::admit(&plan).unwrap();
    assert!(
        admission.missing.contains_key("value.style.animation"),
        "unsupported keyframe property must be refused fail-closed, got: {:?}",
        admission.missing
    );
}

#[test]
fn static_default_press_and_none_animation_keep_predicates_false() {
    let src = r##"component App
  view
    column
      box animation="none"
        text "Still"
      button -exact-press-opacity=1
        :active
          scale=1
        text "Default"
      button -exact-press-opacity=0.9999995
        text "NearOne"
"##;
    let plan = compile(src);
    assert!(!exact_core_link::plan_uses_press_feedback(&plan));
    assert!(!exact_core_link::plan_uses_animations(&plan));
}

#[test]
fn refuses_unresolved_keyframes_over_limits_and_f32_overflow_fail_closed() {
    let base = compile(
        r##"keyframes a
  from opacity=0
  to opacity=1

component App
  view
    box animation="a 100ms linear"
      text "Target"
"##,
    );
    // Helper: parse a direct `Value::str(...)` through `exact_core_link::parse_style` on `base`'s animation binding.
    let anim_binding = base
        .bindings
        .iter()
        .find(|b| {
            b.kind == exact_plan::BindingKind::Style
                && b.id == exact_kernel_style::StyleId::Animation as u16
        })
        .expect("animation binding");

    // 1. >8 animations refused fail-closed at plan link time (even if bypassing Contract frontend).
    let nine_anims = exact_plan::Value::str(
        "a 100ms, a 100ms, a 100ms, a 100ms, a 100ms, a 100ms, a 100ms, a 100ms, a 100ms",
    );
    assert!(
        exact_core_link::parse_style(&base, &anim_binding, &nine_anims).is_none(),
        ">8 animations must be refused fail-closed"
    );

    // 2. >32 stops refused fail-closed at admission / link time.
    let mut dense_css = String::new();
    for i in 0..33 {
        dense_css.push_str(&format!("{}%{{opacity:{:.3}}}", i * 3, (i as f32) / 33.0));
    }
    let mut dense_plan = base.clone();
    let css_id = exact_plan::StrId(dense_plan.strings.len() as u32);
    dense_plan.strings.push(dense_css);
    dense_plan.keyframes[0].css = css_id;
    let admission = exact_core_link::admit(&dense_plan).unwrap();
    assert!(
        admission.missing.contains_key("value.style.animation"),
        ">32 stops must be refused fail-closed, got: {:?}",
        admission.missing
    );

    // 3. Unresolved @keyframes name in closed plan refused fail-closed.
    let mut unresolved = base.clone();
    unresolved.keyframes.clear();
    let admission = exact_core_link::admit(&unresolved).unwrap();
    assert!(
        admission.missing.contains_key("value.style.animation"),
        "unresolved @keyframes name must be refused fail-closed, got: {:?}",
        admission.missing
    );

    // 4. f64 -> f32 overflow on duration*1000, delay*1000, iterations, scale, translate, rotate.
    for (label, anim_val) in [
        ("duration overflow", "a 1e38s linear"),
        ("delay overflow", "a 1s linear 1e38s"),
        ("iterations overflow", "a 1s linear 1e40"),
    ] {
        assert!(
            exact_core_link::parse_style(&base, &anim_binding, &exact_plan::Value::str(anim_val))
                .is_none(),
            "{label} must be refused fail-closed"
        );
    }
    for (label, css) in [
        ("scale overflow", "from{scale:1}to{scale:1e40}"),
        (
            "translate overflow",
            "from{translate:0 0}to{translate:1e40px 0}",
        ),
        ("rotate overflow", "from{rotate:0deg}to{rotate:1e40deg}"),
    ] {
        let mut p = base.clone();
        let id = exact_plan::StrId(p.strings.len() as u32);
        p.strings.push(css);
        p.keyframes[0].css = id;
        let admission = exact_core_link::admit(&p).unwrap();
        assert!(
            admission.missing.contains_key("value.style.animation"),
            "{label} must be refused fail-closed, got: {:?}",
            admission.missing
        );
    }
}

#[cfg(exact_native)]
mod native_projection {
    use super::compile;
    use exact_core_engine::{CoreEngine, HostInputs};
    use exact_core_plan::StyleColumn;
    use exact_engine_api::{Answered, Engine, Event, Question, StyledPlatform, Verdict, Viewport};
    use exact_scene::{
        motion::{anim_flag, press_flag},
        Acknowledgement, KeyframeAnim, Metrics, PressFeedback, Snapshot,
    };

    struct FixedMeasure;
    impl StyledPlatform for FixedMeasure {
        fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
            let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
            Metrics::new((text.len() as f32 * 8.0).max(8.0), 20.0, 15.0)
        }
    }

    fn apply_next(engine: &mut CoreEngine, snapshot: &mut Snapshot) {
        let Some(rev) = engine.take_revision().unwrap() else {
            return;
        };
        snapshot.apply(&rev).unwrap();
        assert_eq!(
            engine.acknowledge(Acknowledgement {
                session: rev.header.session,
                generation: rev.header.generation,
                revision: rev.header.revision,
            }),
            Verdict::Accepted
        );
    }

    fn find_by_test_id(engine: &mut CoreEngine, id: &str) -> u32 {
        match engine.sync(Question::Find { test_id: id.into() }) {
            Ok(Answered::Node(Some(node))) => node,
            other => panic!("node with testId={id:?} not found: {other:?}"),
        }
    }

    #[test]
    fn projects_press_feedback_and_keyframe_anim_and_toggles_cleanly() {
        let src = r##"keyframes onboardingIn
  from opacity=0 translate="0 12px"
  to opacity=1 translate="0 0"

keyframes fadeOut
  from opacity=1
  to opacity=0

component App
  state still = false
  state firm = false
  action toggle
    still = !still
    firm = !firm
  view
    column
      box animation=(still ? "none" : "onboardingIn 400ms ease-out 120ms both") testId="animated"
        text "Hero"
      box -exact-exit-animation="fadeOut 200ms ease-in forwards" testId="exiting"
        text "Modal"
      button press=toggle -exact-press-opacity=0.75 testId="cta"
        :active
          scale=(firm ? 1 : 0.96)
          background-color="light-dark(#e5e7eb, #374151)"
        text "Tap"
      button -exact-press-opacity=1 testId="plain"
        :active
          scale=1
        text "Plain"
"##;
        let plan = compile(src);
        let host = HostInputs {
            viewport: Viewport {
                width: 390.0,
                height: 844.0,
                font: 16.0,
            },
            platform: Box::new(FixedMeasure),
            column: StyleColumn::Ios,
        };
        let mut engine = CoreEngine::new(plan, 1, host).unwrap();
        let mut snapshot = Snapshot::default();
        engine.open("/").unwrap();
        apply_next(&mut engine, &mut snapshot);

        let animated = find_by_test_id(&mut engine, "animated");
        let exiting = find_by_test_id(&mut engine, "exiting");
        let cta = find_by_test_id(&mut engine, "cta");
        let plain = find_by_test_id(&mut engine, "plain");

        // Plain pressable with default opacity=1, scale=1 emits NO Table::PressFeedback row.
        assert!(
            snapshot.row::<PressFeedback>(plain).is_none(),
            "default press styles must not emit Table::PressFeedback"
        );

        // CTA emits Table::PressFeedback with opacity, scale, and light/dark bg.
        let (pf, _) = snapshot
            .row::<PressFeedback>(cta)
            .expect("cta emits Table::PressFeedback");
        assert_eq!(
            pf.flags,
            press_flag::HAS_OPACITY | press_flag::HAS_SCALE | press_flag::HAS_BG
        );
        assert!((pf.opacity - 0.75).abs() < 1e-4);
        assert!((pf.scale - 0.96).abs() < 1e-4);
        assert_eq!(pf.bg_light, 0xe5e7ebff);
        assert_eq!(pf.bg_dark, 0x374151ff);

        // Animated box emits Table::KeyframeAnim with HAS_ENTER and valid EXKA base64 wire.
        let (ka, wire) = snapshot
            .row::<KeyframeAnim>(animated)
            .expect("animated emits Table::KeyframeAnim");
        assert_eq!(ka.flags, anim_flag::HAS_ENTER);
        assert!(
            wire.starts_with("RVhLQQ"),
            "expected EXKA base64 prefix, got {wire}"
        );

        // Exiting box emits Table::KeyframeAnim with HAS_EXIT.
        let (xka, xwire) = snapshot
            .row::<KeyframeAnim>(exiting)
            .expect("exiting emits Table::KeyframeAnim");
        assert_eq!(xka.flags, anim_flag::HAS_EXIT);
        assert!(
            xwire.starts_with("RVhLQQ"),
            "expected EXKA base64 prefix, got {xwire}"
        );

        // Press CTA to toggle `still = true` and `firm = true`.
        assert_eq!(engine.post(Event::Press { node: cta }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        apply_next(&mut engine, &mut snapshot);

        // `still == true` -> animation="none" removes Table::KeyframeAnim row cleanly.
        assert!(
            snapshot.row::<KeyframeAnim>(animated).is_none(),
            "animation=none must remove Table::KeyframeAnim row"
        );
        // `firm == true` -> press_scale=1 clears HAS_SCALE while keeping HAS_OPACITY and HAS_BG.
        let (pf2, _) = snapshot
            .row::<PressFeedback>(cta)
            .expect("cta retains PressFeedback for opacity + bg");
        assert_eq!(pf2.flags, press_flag::HAS_OPACITY | press_flag::HAS_BG);
        assert!((pf2.scale - 1.0).abs() < 1e-6);
    }

    #[test]
    fn press_opacity_near_one_and_inline_animation_none_override_match_predicates() {
        let src = r##"keyframes pulse
  from opacity=0.2
  to opacity=1

style Pulsing
  animation="pulse 300ms linear"

component App
  state clear = false
  action flip
    clear = !clear
  view
    column
      button press=flip -exact-press-opacity=0.9999995 testId="nearOne"
        text "Near"
      box class=Pulsing animation="none" testId="inlineNone"
        text "Cleared"
      box class=Pulsing animation=(clear ? "none" : "pulse 300ms linear") testId="dynNone"
        text "Dynamic"
"##;
        let plan = compile(src);
        assert!(!exact_core_link::plan_uses_press_feedback(&plan));
        let host = HostInputs {
            viewport: Viewport {
                width: 390.0,
                height: 844.0,
                font: 16.0,
            },
            platform: Box::new(FixedMeasure),
            column: StyleColumn::Ios,
        };
        let mut engine = CoreEngine::new(plan, 1, host).unwrap();
        let mut snapshot = Snapshot::default();
        engine.open("/").unwrap();
        apply_next(&mut engine, &mut snapshot);

        let near_one = find_by_test_id(&mut engine, "nearOne");
        let inline_none = find_by_test_id(&mut engine, "inlineNone");
        let dyn_none = find_by_test_id(&mut engine, "dynNone");

        assert!(
            snapshot.row::<PressFeedback>(near_one).is_none(),
            "-exact-press-opacity=0.9999995 must agree with plan_uses_press_feedback (no row)"
        );
        assert!(
            snapshot.row::<KeyframeAnim>(inline_none).is_none(),
            "inline animation=none must clear earlier animation declaration"
        );
        assert!(
            snapshot.row::<KeyframeAnim>(dyn_none).is_some(),
            "dynamic animation starts active"
        );

        assert_eq!(
            engine.post(Event::Press { node: near_one }),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        apply_next(&mut engine, &mut snapshot);
        assert!(
            snapshot.row::<KeyframeAnim>(dyn_none).is_none(),
            "switching dynamic animation to none must clear Table::KeyframeAnim"
        );
    }
}
