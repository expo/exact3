//! End-to-end hostless tests for `app.forma` `family.*` tokens, bundled fonts, custom font
//! stack admission, `exact_scene::TextStyle.family`, Android Tier-1 measurement/wire encoding,
//! and Tier-2 custom stack resolution (`LLP 1019`, `P9`, `P12`, `W1`).
use exact_android::{AndroidMeasure, Session};
use exact_engine_api::{Metrics, SafeAreaInsets, Viewport};
use std::sync::{Arc, Mutex};

struct RecordingMeasure {
    calls: Arc<Mutex<Vec<(String, u16, bool, u16)>>>,
}

impl AndroidMeasure for RecordingMeasure {
    fn measure(
        &self,
        text: &str,
        font_size: f32,
        _font_weight: u16,
        line_height: f32,
        _tabular_nums: bool,
        _max_width: f32,
    ) -> Metrics {
        let lh = if line_height > 0.0 {
            line_height
        } else {
            font_size * 1.25
        };
        Metrics {
            width: text.chars().count() as f32 * font_size * 0.6,
            height: lh,
            baseline: font_size,
        }
    }

    fn measure_styled(
        &self,
        text: &str,
        font_size: f32,
        font_weight: u16,
        font_family: u16,
        italic: bool,
        line_height: f32,
        tabular_nums: bool,
        max_width: f32,
    ) -> Metrics {
        self.calls
            .lock()
            .unwrap()
            .push((text.to_owned(), font_family, italic, font_weight));
        self.measure(
            text,
            font_size,
            font_weight,
            line_height,
            tabular_nums,
            max_width,
        )
    }
}

#[test]
fn changing_only_the_last_run_requires_its_own_measurement() {
    let plan = contract::compile(
        r#"component App:
  view:
    column width="100%" height="100%":
      text width=200:
        text "Order 📚 "
        strong "today" font-size=16
      text width=200:
        text "Order 📚 "
        strong "today" font-size=36
"#,
    )
    .unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut session = Session::boot(
        &plan.encode(),
        1,
        Viewport {
            width: 360.0,
            height: 640.0,
            font: 16.0,
        },
        SafeAreaInsets::default(),
        RecordingMeasure {
            calls: calls.clone(),
        },
    )
    .unwrap();
    session.take_delta().unwrap();
    let calls = calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .filter(|(text, ..)| text == "Order 📚 today")
            .count(),
        2,
        "{calls:?}"
    );
}

fn compile_with_forma(tag: &str, forma: &str, contract_src: &str) -> exact_plan::Plan {
    let dir = std::env::temp_dir().join(format!("exact-custom-fonts-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    std::fs::write(dir.join("app.forma"), forma).expect("write app.forma");
    let contract_path = dir.join("app.contract");
    std::fs::write(&contract_path, contract_src).expect("write app.contract");
    let plan = contract::compile_path(&contract_path).expect("compile contract with app.forma");
    let _ = std::fs::remove_dir_all(&dir);
    plan
}

#[test]
fn app_forma_family_tokens_and_font_family_pass_core_admission_measurement_and_wire() {
    let forma = r#"forma sample

theme
  family.display = "CustomHeavy", sans-serif
  family.digits = "CustomDigits", sans-serif
"#;
    let contract_src = r#"component App:
  view:
    column width="100%" height="100%":
      text "DISPLAY TITLE" font-family="family.display" font-size=28 font-weight=900
      text "00:45" font-family="family.digits" font-size=20 font-style="italic"
      text "Plain" font-size=16
"#;
    let plan = compile_with_forma("used", forma, contract_src);
    assert!(
        exact_core_link::plan_uses_custom_fonts(&plan),
        "plan with app.forma family.* must select custom font support"
    );
    let stacks_json =
        exact_core_link::serialize_custom_font_stacks(&plan).expect("custom stacks must serialize");
    let stacks_str = String::from_utf8(stacks_json).unwrap();
    assert!(
        stacks_str.contains("CustomHeavy") && stacks_str.contains("CustomDigits"),
        "serialized font-stacks.json must preserve custom family names: {stacks_str}"
    );

    // Core admission must admit both `family.*` usage AND unused `family.*` entries without `theme.contextual`.
    let admission = exact_core_link::admit(&plan).expect("admit plan");
    assert!(
        admission.missing.is_empty(),
        "core admission must have zero missing items for app.forma family.*: {:?}",
        admission.missing
    );

    let unused_family_plan = compile_with_forma(
        "unused",
        forma,
        "component App:\n  view:\n    column:\n      text \"No font attr\"\n",
    );
    let unused_admission = exact_core_link::admit(&unused_family_plan).expect("admit unused");
    assert!(
        unused_admission.missing.is_empty(),
        "leaving family.* in app.forma without font-family= must stay admitted: {:?}",
        unused_admission.missing
    );

    // Boot Android Session and verify Tier-1 measurement receives the distinct custom stack IDs
    // and italic bit.
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let mut session = Session::boot(
        &plan.encode(),
        1,
        Viewport {
            width: 360.0,
            height: 640.0,
            font: 16.0,
        },
        SafeAreaInsets::default(),
        RecordingMeasure {
            calls: recorded.clone(),
        },
    )
    .expect("boot Android session with app.forma family.*");
    let delta = session.take_delta().expect("initial scene delta");
    assert!(!delta.is_empty());

    let calls = recorded.lock().unwrap();
    let display_call = calls
        .iter()
        .find(|(t, _, _, _)| t == "DISPLAY TITLE")
        .expect("display text measured");
    let digits_call = calls
        .iter()
        .find(|(t, _, _, _)| t == "00:45")
        .expect("digits text measured");
    let plain_call = calls
        .iter()
        .find(|(t, _, _, _)| t == "Plain")
        .expect("plain text measured");

    assert!(
        display_call.1 >= 8,
        "family.display must resolve to a custom stack >= 8, got {}",
        display_call.1
    );
    assert!(
        digits_call.1 >= 8 && digits_call.1 != display_call.1,
        "family.digits must resolve to a distinct custom stack >= 8, got {} vs {}",
        digits_call.1,
        display_call.1
    );
    assert!(digits_call.2, "italic bit must reach measure_styled");
    assert_eq!(plain_call.1, 0, "plain text must remain default family 0");

    // Verify exact_core_link::emit_native succeeds for a product linking app.forma family.* tokens
    // and bakes the stack indices cleanly.
    let emitted = exact_core_link::emit_native(&plan, false, false, true, false)
        .expect("emit_native must admit plan with app.forma family.*");
    assert!(
        emitted.contains("exact_core_plan::THEME"),
        "emitted links must include THEME for app.forma family.*: {emitted}"
    );

    // Verify dynamic/conditional font-family bindings (`?:` over generic and custom stacks)
    // admit and resolve cleanly through `style::parse`.
    let dynamic_contract = r#"component App:
  state alt = false
  view:
    column width="100%" height="100%":
      text "Dynamic" font-family=(alt ? "family.display" : "family.digits") font-size=18
      text "GenericDyn" font-family=(alt ? "serif" : "monospace") font-size=16
"#;
    let dyn_plan = compile_with_forma("dynamic", forma, dynamic_contract);
    let dyn_admission = exact_core_link::admit(&dyn_plan).expect("admit dynamic font-family");
    assert!(
        dyn_admission.missing.is_empty(),
        "dynamic font-family must have zero missing items: {:?}",
        dyn_admission.missing
    );
    let dyn_emitted = exact_core_link::emit_native(&dyn_plan, false, false, true, false)
        .expect("emit_native must admit dynamic font-family");
    assert!(!dyn_emitted.is_empty());
}

#[cfg(all(feature = "tier2-text", exact_tier2_text))]
#[test]
fn tier2_android_shaper_resolves_custom_font_stacks_by_family_key() {
    use exact_text_android::{AndroidShaperBridge, HostGlyph, HostShapeRequest, HostShapedRun};

    struct CapturingBridge {
        seen_keys: Arc<Mutex<Vec<String>>>,
    }
    impl AndroidShaperBridge for CapturingBridge {
        fn shape_run(&mut self, req: &HostShapeRequest<'_>) -> HostShapedRun {
            self.seen_keys.lock().unwrap().push(req.face_key.to_owned());
            let mut glyphs = Vec::new();
            for (idx, _) in req
                .context
                .encode_utf16()
                .enumerate()
                .skip(req.target_utf16_start)
                .take(req.target_utf16_len)
            {
                glyphs.push(HostGlyph {
                    id: 1,
                    face_key: req.face_key.to_owned(),
                    advance: req.size * 0.5,
                    x_offset: 0.0,
                    y_offset: 0.0,
                    utf16_index: idx as u32,
                });
            }
            let total_advance = glyphs.len() as f32 * req.size * 0.5;
            HostShapedRun {
                glyphs,
                total_advance,
            }
        }
        fn font_metrics(
            &mut self,
            _face_key: &str,
            size: f32,
            _weight: u16,
        ) -> exact_layout::FontMetrics {
            exact_layout::FontMetrics {
                ascent: size * 0.8,
                descent: size * 0.2,
                line_gap: 0.0,
                x_height: size * 0.5,
                alphabetic_baseline: 0.0,
                ideographic_baseline: -size * 0.2,
                hanging_baseline: size * 0.8,
            }
        }
        fn word_boundaries(&mut self, _text: &str, _lang_tag: &str) -> Option<Vec<usize>> {
            None
        }
        fn provider_version(&self) -> String {
            "test-tier2".into()
        }
    }

    let forma = "forma t2\n\ntheme\n  family.display = \"CustomHeavy\", sans-serif\n";
    let contract_src = "component App:\n  view:\n    column width=300:\n      text \"DISPLAY TITLE\" font-family=\"family.display\" font-size=28 font-weight=900 text-wrap=\"balance\"\n";
    let plan = compile_with_forma("tier2", forma, contract_src);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut session = Session::boot_tier2_with_bridge(
        &plan.encode(),
        2,
        Viewport {
            width: 300.0,
            height: 600.0,
            font: 16.0,
        },
        SafeAreaInsets::default(),
        exact_android::FixedMeasure,
        CapturingBridge {
            seen_keys: seen.clone(),
        },
    )
    .expect("boot Tier-2 Android session with custom font stack");
    let delta = session.take_delta().expect("Tier-2 delta");
    assert!(!delta.is_empty());
    let keys = seen.lock().unwrap();
    assert!(
        keys.iter()
            .any(|k| k.starts_with("stack:CustomHeavy|sans-serif")),
        "Tier-2 shaper must receive full ordered custom stack key, got {keys:?}"
    );

    // Verify `FontId::custom_stack` and `FontId::generic` ranges are strictly disjoint across all u16.
    for stack in [8u16, 0x7F00, 0x7FFF, 0x8000, 0xFFFF] {
        for italic in [false, true] {
            let id = exact_layout::FontId::custom_stack(stack, italic);
            assert_eq!(id.generic_spec(), None);
            assert_eq!(id.custom_stack_spec(), Some((stack, italic)));
        }
    }
    for fam in 0u8..=7 {
        for italic in [false, true] {
            let id = exact_layout::FontId::generic(fam, italic);
            assert_eq!(id.custom_stack_spec(), None);
            assert_eq!(id.generic_spec(), Some((fam, italic)));
        }
    }
}

#[test]
fn hello_plan_has_zero_custom_font_cost() {
    let hello =
        contract::compile_path(std::path::Path::new("../../apps/hello/app.contract")).unwrap();
    assert!(
        !exact_core_link::plan_uses_custom_fonts(&hello),
        "apps/hello must NOT select custom fonts (P9)"
    );
    assert!(
        exact_core_link::serialize_custom_font_stacks(&hello).is_none(),
        "apps/hello must emit no font-stacks.json (P9)"
    );
}
