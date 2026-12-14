//! Hostless tests for Android Material You dynamic colour and `Table::ColourRoles` resolution
//! (`LLP 1095`, `LLP 1115.001`, `P1`, `P3`, `P9`, `P11`, `P12`, `P13`).

#[cfg(exact_dynamic_colours)]
mod wire;

#[cfg(not(exact_dynamic_colours))]
#[test]
fn seeded_unlinked_colour_roles_plan_fails_closed_without_exact_dynamic_colours_p13() {
    use exact_android::{FixedMeasure, Session};
    use exact_engine_api::{SafeAreaInsets, Viewport};

    let plan = contract::compile(
        "component App\n  view\n    column background-color=\"Canvas\"\n      text \"Hi\" color=\"CanvasText\"\n",
    )
    .unwrap()
    .encode();
    let vp = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let err = Session::boot(&plan, 1, vp, SafeAreaInsets::default(), FixedMeasure)
        .err()
        .expect("non-product build without --cfg exact_dynamic_colours must refuse colour roles");
    assert!(
        err.contains("--cfg exact_dynamic_colours"),
        "refusal should name --cfg exact_dynamic_colours, got: {err}"
    );

    // Real shipping apps that use semantic colour roles also refuse cleanly without exact_dynamic_colours.
    #[cfg(exact_canvas_images)]
    {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let plant_plan = contract::compile_path(&root.join("apps/plant-life/app.contract"))
            .unwrap()
            .encode();
        let err = Session::boot(&plant_plan, 1, vp, SafeAreaInsets::default(), FixedMeasure)
            .err()
            .expect("apps/plant-life must refuse without exact_dynamic_colours");
        assert!(
            err.contains("--cfg exact_dynamic_colours"),
            "apps/plant-life refusal should name --cfg exact_dynamic_colours, got: {err}"
        );
        let shop_plan = contract::compile_path(&root.join("apps/shop/app.contract")).unwrap();
        let shop_err = exact_android::check_colour_boot_admission(&shop_plan, false, true)
            .expect_err("apps/shop must fail colour-boot admission without exact_dynamic_colours");
        assert!(
            shop_err.contains("--cfg exact_dynamic_colours"),
            "apps/shop colour refusal should name --cfg exact_dynamic_colours, got: {shop_err}"
        );
    }

    // Shipping literal-only apps and literal-border fixtures boot and produce deltas cleanly under
    // both `--cfg exact_no_scene_colours` and plain literal builds.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    for rel in ["apps/hello/app.contract", "apps/notes/app.contract"] {
        let app_plan = contract::compile_path(&root.join(rel)).unwrap().encode();
        let mut sess =
            Session::boot(&app_plan, 1, vp, SafeAreaInsets::default(), FixedMeasure).unwrap();
        assert!(sess.take_and_acknowledge_delta().is_some(), "{rel} delta");
    }
    let border_plan = contract::compile(
        "component App\n  view\n    column color=\"#112233\" border-top-width=1 border-top-style=\"solid\"\n      text \"Hi\"\n",
    )
    .unwrap()
    .encode();
    let mut border_sess =
        Session::boot(&border_plan, 1, vp, SafeAreaInsets::default(), FixedMeasure).unwrap();
    assert!(border_sess.take_and_acknowledge_delta().is_some());
}

#[cfg(all(exact_dynamic_colours, not(all(exact_native, exact_scene_admission))))]
#[test]
fn seeded_partial_cfg_refuses_colour_scope_plans_fail_closed_p13() {
    use exact_android::{FixedMeasure, Session};
    use exact_engine_api::{SafeAreaInsets, Viewport};

    let vp = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    for (label, src) in [
        (
            "accent-color",
            "component App\n  view\n    column accent-color=\"#0a84ff\"\n      text \"Hi\" color=\"AccentColor\"\n",
        ),
        (
            "color-scheme",
            "component App\n  view\n    column color-scheme=\"dark\"\n      text \"Hi\"\n",
        ),
    ] {
        let plan = contract::compile(src).unwrap().encode();
        let err = Session::boot(&plan, 1, vp, SafeAreaInsets::default(), FixedMeasure)
            .err()
            .unwrap_or_else(|| {
                panic!("partial build without exact_scene_admission must refuse {label}")
            });
        assert!(
            err.contains("exact_scene_admission"),
            "{label} refusal should name exact_scene_admission, got: {err}"
        );
    }
}

#[test]
fn check_colour_boot_admission_covers_all_four_cfg_combinations_p13() {
    let plain = contract::compile("component App\n  view\n    text \"Hello\"\n").unwrap();
    let roles = contract::compile(
        "component App\n  view\n    column background-color=\"Canvas\"\n      text \"Hi\" color=\"CanvasText\"\n",
    )
    .unwrap();
    let scheme = contract::compile(
        "component App\n  view\n    column color-scheme=\"dark\"\n      text \"Hi\"\n",
    )
    .unwrap();
    let accent = contract::compile(
        "component App\n  view\n    column accent-color=\"#0a84ff\"\n      text \"Hi\" color=\"AccentColor\"\n",
    )
    .unwrap();

    for (dyn_col, scopes) in [(false, false), (true, false), (false, true), (true, true)] {
        assert!(exact_android::check_colour_boot_admission(&plain, dyn_col, scopes).is_ok());
        assert_eq!(
            exact_android::check_colour_boot_admission(&roles, dyn_col, scopes).is_ok(),
            dyn_col,
            "roles plan admission mismatch for dyn_col={dyn_col}, scopes={scopes}"
        );
        assert_eq!(
            exact_android::check_colour_boot_admission(&scheme, dyn_col, scopes).is_ok(),
            scopes,
            "color-scheme plan admission mismatch for dyn_col={dyn_col}, scopes={scopes}"
        );
        assert_eq!(
            exact_android::check_colour_boot_admission(&accent, dyn_col, scopes).is_ok(),
            dyn_col && scopes,
            "accent-color plan admission mismatch for dyn_col={dyn_col}, scopes={scopes}"
        );
    }
}

fn validate_kotlin_palette_abi(kt: &str) -> Result<(), String> {
    let expected_stems = [
        "system_primary",
        "system_on_primary",
        "system_secondary_container",
        "system_surface",
        "system_on_surface",
        "system_on_surface_variant",
        "system_surface_container_low",
        "system_surface_container",
        "system_surface_container_high",
        "system_surface_container_highest",
        "system_outline_variant",
        "system_error",
    ];
    #[cfg(exact_dynamic_colours)]
    {
        use exact_android::dynamic_colours::{MaterialRole, DYNAMIC_ROLE_COUNT};
        let rust_roles = [
            (MaterialRole::Primary, 0usize),
            (MaterialRole::OnPrimary, 1),
            (MaterialRole::SecondaryContainer, 2),
            (MaterialRole::Surface, 3),
            (MaterialRole::OnSurface, 4),
            (MaterialRole::OnSurfaceVariant, 5),
            (MaterialRole::SurfaceContainerLow, 6),
            (MaterialRole::SurfaceContainer, 7),
            (MaterialRole::SurfaceContainerHigh, 8),
            (MaterialRole::SurfaceContainerHighest, 9),
            (MaterialRole::OutlineVariant, 10),
            (MaterialRole::Error, 11),
        ];
        if rust_roles.len() != DYNAMIC_ROLE_COUNT {
            return Err("MaterialRole count mismatch".into());
        }
        for (role, idx) in rust_roles {
            if role as usize != idx {
                return Err(format!("MaterialRole::{role:?} discriminant drifted"));
            }
        }
        if !kt.contains(&format!(
            "const val IDX_SURFACE = {}",
            MaterialRole::Surface as usize
        )) {
            return Err("IDX_SURFACE drifted from MaterialRole::Surface".into());
        }
        if !kt.contains(&format!(
            "const val IDX_ON_SURFACE = {}",
            MaterialRole::OnSurface as usize
        )) {
            return Err("IDX_ON_SURFACE drifted from MaterialRole::OnSurface".into());
        }
    }
    let extract_int_array = |anchor: &str| -> Vec<String> {
        let mut items = Vec::new();
        let mut in_block = false;
        for line in kt.lines() {
            let trimmed = line.trim();
            if !in_block {
                if trimmed.contains(anchor) {
                    in_block = true;
                }
                continue;
            }
            if trimmed.starts_with(')') {
                break;
            }
            if trimmed.is_empty() || trimmed.starts_with("//") {
                continue;
            }
            items.push(trimmed.trim_end_matches(',').to_owned());
        }
        items
    };
    let found_api34: Vec<String> = extract_int_array("val ids = intArrayOf(")
        .into_iter()
        .map(|s| s.strip_prefix("system.").unwrap_or(&s).to_owned())
        .collect();
    let mut expected_ids = Vec::with_capacity(24);
    for stem in expected_stems {
        expected_ids.push(format!("{stem}_light"));
    }
    for stem in expected_stems {
        expected_ids.push(format!("{stem}_dark"));
    }
    if found_api34 != expected_ids {
        return Err(format!(
            "readApi34 order mismatch: got {found_api34:?}, expected {expected_ids:?}"
        ));
    }

    let expected_api31: Vec<String> = [
        "c(system.system_accent1_600)",
        "c(system.system_accent1_0)",
        "c(system.system_accent2_100)",
        "neutral(98f)",
        "c(system.system_neutral1_900)",
        "c(system.system_neutral2_700)",
        "neutral(96f)",
        "neutral(94f)",
        "neutral(92f)",
        "c(system.system_neutral1_100)",
        "c(system.system_neutral2_200)",
        "0xFFB3261E.toInt()",
        "c(system.system_accent1_200)",
        "c(system.system_accent1_800)",
        "c(system.system_accent2_700)",
        "neutral(6f)",
        "c(system.system_neutral1_100)",
        "c(system.system_neutral2_200)",
        "c(system.system_neutral1_900)",
        "neutral(12f)",
        "neutral(17f)",
        "neutral(22f)",
        "c(system.system_neutral2_700)",
        "0xFFF2B8B5.toInt()",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if extract_int_array("return intArrayOf(") != expected_api31 {
        return Err("readApi31 tonal-spot entries drifted from Rust MaterialRole ABI order".into());
    }

    let expected_baseline: Vec<String> = [
        "0xFF6750A4.toInt()",
        "0xFFFFFFFF.toInt()",
        "0xFFE8DEF8.toInt()",
        "0xFFFEF7FF.toInt()",
        "0xFF1D1B20.toInt()",
        "0xFF49454F.toInt()",
        "0xFFF7F2FA.toInt()",
        "0xFFF3EDF7.toInt()",
        "0xFFECE6F0.toInt()",
        "0xFFE6E0E9.toInt()",
        "0xFFCAC4D0.toInt()",
        "0xFFB3261E.toInt()",
        "0xFFD0BCFF.toInt()",
        "0xFF381E72.toInt()",
        "0xFF4A4458.toInt()",
        "0xFF141218.toInt()",
        "0xFFE6E0E9.toInt()",
        "0xFFCAC4D0.toInt()",
        "0xFF1D1B20.toInt()",
        "0xFF211F26.toInt()",
        "0xFF2B2930.toInt()",
        "0xFF36343B.toInt()",
        "0xFF49454F.toInt()",
        "0xFFF2B8B5.toInt()",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if extract_int_array("fun baseline(): IntArray = intArrayOf(") != expected_baseline {
        return Err("baseline() entries drifted from Rust MaterialRole ABI order".into());
    }
    if !kt.contains("const val IDX_SURFACE = 3") || !kt.contains("const val IDX_ON_SURFACE = 4") {
        return Err("IDX_SURFACE / IDX_ON_SURFACE constants drifted".into());
    }
    Ok(())
}

#[test]
fn kotlin_palette_role_order_and_indices_match_rust_abi_p3_p11() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let kt = std::fs::read_to_string(
        manifest_dir.join("app/src/main/java/exact/android/colours/ExactDynamicPalette.kt"),
    )
    .expect("read ExactDynamicPalette.kt");
    validate_kotlin_palette_abi(&kt).expect("real ExactDynamicPalette.kt must match Rust ABI 1:1");

    // W1 seeded swaps: swapping two entries in Kotlin source must be refused by the real validator.
    let swapped_api34 = kt
        .replacen("system.system_surface_light,", "__TMP_SURFACE__,", 1)
        .replacen(
            "system.system_on_surface_light,",
            "system.system_surface_light,",
            1,
        )
        .replacen("__TMP_SURFACE__,", "system.system_on_surface_light,", 1);
    assert!(
        validate_kotlin_palette_abi(&swapped_api34).is_err(),
        "real validator must refuse swapped readApi34 entries"
    );
    let swapped_baseline = kt.replacen("0xFFFEF7FF.toInt(),", "0xFF1D1B20.toInt(),", 1);
    assert!(
        validate_kotlin_palette_abi(&swapped_baseline).is_err(),
        "real validator must refuse mutated baseline() entries"
    );
}

#[cfg(exact_dynamic_colours)]
mod dynamic_colour_tests {
    use super::wire::Mirror;
    use exact_android::dynamic_colours::{DynamicPalette, DYNAMIC_PALETTE_WORDS};
    use exact_android::{FixedMeasure, Session};
    use exact_engine_api::{SafeAreaInsets, Viewport};
    use exact_scene::ColourRole;

    fn viewport() -> Viewport {
        Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        }
    }

    fn sample_forest_palette_words() -> [i32; DYNAMIC_PALETTE_WORDS] {
        let light: [u32; 12] = [
            0xFF1B_6D3B, // primary (forest green)
            0xFFFF_FFFF, // onPrimary
            0xFFD0_E8D4, // secondaryContainer
            0xFFF6_FBF2, // surface (soft cream-green)
            0xFF18_1D18, // onSurface
            0xFF41_4941, // onSurfaceVariant
            0xFFF0_F5EC, // surfaceContainerLow
            0xFFEA_EFE7, // surfaceContainer
            0xFFE4_EAE1, // surfaceContainerHigh
            0xFFDF_E4DC, // surfaceContainerHighest
            0xFFC1_C9BF, // outlineVariant
            0xFFBA_1A1A, // error
        ];
        let dark: [u32; 12] = [
            0xFF87_D99E, // primary (mint)
            0xFF00_391B, // onPrimary
            0xFF39_4B3C, // secondaryContainer
            0xFF10_150F, // surface (deep forest)
            0xFFDF_E4DC, // onSurface
            0xFFC1_C9BF, // onSurfaceVariant
            0xFF18_1D18, // surfaceContainerLow
            0xFF1C_211B, // surfaceContainer
            0xFF26_2B25, // surfaceContainerHigh
            0xFF31_3630, // surfaceContainerHighest
            0xFF41_4941, // outlineVariant
            0xFFFF_B4AB, // error
        ];
        let mut out = [0i32; DYNAMIC_PALETTE_WORDS];
        for i in 0..12 {
            out[i] = light[i] as i32;
            out[12 + i] = dark[i] as i32;
        }
        out
    }

    fn sample_ocean_palette_words() -> [i32; DYNAMIC_PALETTE_WORDS] {
        let mut out = sample_forest_palette_words();
        out[0] = 0xFF00_61A4u32 as i32; // light primary (ocean blue)
        out[3] = 0xFFF8_F9FFu32 as i32; // light surface
        out[12] = 0xFF9E_CAFFu32 as i32; // dark primary
        out[15] = 0xFF11_1318u32 as i32; // dark surface
        out
    }

    #[test]
    fn every_colour_role_matches_schema_table_index_p11() {
        let mut count = 0usize;
        for id in 1u32..=64 {
            let Some(role) = ColourRole::of(id) else {
                break;
            };
            let schema_entry = exact_schema::metrics::role_of((id - 1) as u8)
                .expect("ColourRole discriminant must index exact_schema::COLOR_ROLES");
            assert_eq!(
                role.name(),
                schema_entry.name,
                "ColourRole({id}) name drifted from exact_schema::COLOR_ROLES"
            );
            count += 1;
        }
        assert_eq!(count, exact_schema::COLOR_ROLES.len());
    }

    #[test]
    fn dynamic_palette_resolves_roles_wallpaper_swaps_and_session_isolation_p12() {
        const APP: &str = r##"component App
  state q = ""
  action edit(v: string)
    q = v
  view
    column width="100%" height="100%" background-color="Canvas" testId="root"
      column background-color="-exact-grouped-background" border-bottom-width=1 border-bottom-style="solid" border-bottom-color="-exact-separator" testId="group"
        text "Heading" color="CanvasText" testId="heading"
        text "Subtitle" color="-exact-secondary-label" testId="sub"
        text "Disabled" color="GrayText" testId="muted"
        text "GreenHue" color="-exact-system-green" testId="green-hue"
      button background-color="AccentColor" testId="cta"
        text "Continue" color="AccentColorText" testId="cta-label"
      button background-color="ButtonFace" testId="secondary-btn"
        text "Cancel" color="ButtonText" testId="secondary-label"
      column background-color="-exact-system-red" border-width=2 border-style="inset" border-color="-exact-separator" testId="danger"
        text "Error" color="HighlightText"
      input value=q input=edit placeholder="Search" aria-label="Search" width=200 height=40 testId="search"
"##;
        let plan = contract::compile(APP).unwrap().encode();
        let mut s1 = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let mut s2 = Session::boot(
            &plan,
            2,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();

        // Session 1 gets forest wallpaper; Session 2 gets ocean wallpaper (P12 isolation).
        let forest = sample_forest_palette_words();
        let ocean = sample_ocean_palette_words();
        assert!(s1.set_dynamic_palette(&forest).unwrap());
        assert!(s2.set_dynamic_palette(&ocean).unwrap());

        let mut m1 = Mirror::default();
        let d1 = s1.take_and_acknowledge_delta().unwrap().to_vec();
        m1.apply(&d1);

        let mut m2 = Mirror::default();
        let d2 = s2.take_and_acknowledge_delta().unwrap().to_vec();
        m2.apply(&d2);

        // Forest light scheme roles.
        assert_eq!(
            m1.nodes[&m1.by_test_id("root").unwrap()].background,
            0xFFF6_FBF2
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("group").unwrap()].background,
            0xFFF0_F5EC
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("group").unwrap()].border_colors[2],
            0xFFC1_C9BF
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("heading").unwrap()].text_color,
            0xFF18_1D18
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("sub").unwrap()].text_color,
            0xFF41_4941
        );
        // GrayText = onSurface @ 38% alpha -> (255 * 38 + 50) / 100 = 97 = 0x61.
        assert_eq!(
            m1.nodes[&m1.by_test_id("muted").unwrap()].text_color,
            0x6118_1D18
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("cta").unwrap()].background,
            0xFF1B_6D3B
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("cta-label").unwrap()].text_color,
            0xFFFF_FFFF
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("secondary-btn").unwrap()].background,
            0xFFD0_E8D4
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("secondary-label").unwrap()].text_color,
            0xFF1B_6D3B
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("danger").unwrap()].background,
            0xFFBA_1A1A
        );
        // Non-red/non-blue system hue falls back to exact_schema neutral_light (`#048233ff`).
        assert_eq!(
            m1.nodes[&m1.by_test_id("green-hue").unwrap()].text_color,
            0xFF04_8233
        );
        // Inset border shades via exact_core_engine::inset_rgba (P11 single source of truth).
        let danger_borders = m1.nodes[&m1.by_test_id("danger").unwrap()].border_colors;
        let sep_rgba = (0xFFC1_C9BFu32 << 8) | (0xFFC1_C9BFu32 >> 24);
        let to_argb = |rgba: u32| (rgba >> 8) | (rgba << 24);
        assert_eq!(
            danger_borders[0],
            to_argb(exact_core_engine::inset_rgba(sep_rgba, true))
        );
        assert_eq!(
            danger_borders[2],
            to_argb(exact_core_engine::inset_rgba(sep_rgba, false))
        );
        assert_ne!(danger_borders[0], danger_borders[2]);
        // Unstyled Field picks up surfaceContainerHighest bg and onSurfaceVariant placeholder.
        let search_node = &m1.nodes[&m1.by_test_id("search").unwrap()];
        assert_eq!(search_node.background, 0xFFDF_E4DC);
        assert_eq!(search_node.text_color, 0xFF18_1D18);
        #[cfg(exact_native)]
        assert_eq!(
            search_node.field_hints.unwrap().placeholder_color,
            0xFF41_4941
        );

        // Session 2 remained completely isolated with ocean blue primary and surface (P12).
        assert_eq!(
            m2.nodes[&m2.by_test_id("root").unwrap()].background,
            0xFFF8_F9FF
        );
        assert_eq!(
            m2.nodes[&m2.by_test_id("cta").unwrap()].background,
            0xFF00_61A4
        );

        // P1 no-op: pushing the identical forest palette emits no delta.
        assert!(!s1.set_dynamic_palette(&forest).unwrap());
        assert!(s1.take_and_acknowledge_delta().is_none());

        // Switching s1 to dark theme uses forest dark palette.
        assert!(s1.set_dark(true));
        let d_dark = s1.take_and_acknowledge_delta().unwrap().to_vec();
        m1.apply(&d_dark);
        assert_eq!(
            m1.nodes[&m1.by_test_id("root").unwrap()].background,
            0xFF10_150F
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("cta").unwrap()].background,
            0xFF87_D99E
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("cta-label").unwrap()].text_color,
            0xFF00_391B
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("green-hue").unwrap()].text_color,
            0xFF63_BC72
        );

        // Live wallpaper swap while running emits a whole theme refresh with new dark primary.
        assert!(s1.set_dynamic_palette(&ocean).unwrap());
        let d_swap = s1.take_and_acknowledge_delta().unwrap().to_vec();
        let applied_swap = m1.apply(&d_swap);
        assert!(applied_swap.whole);
        assert_eq!(
            m1.nodes[&m1.by_test_id("cta").unwrap()].background,
            0xFF9E_CAFF
        );
        assert_eq!(
            m1.nodes[&m1.by_test_id("root").unwrap()].background,
            0xFF11_1318
        );
    }

    #[cfg(all(exact_native, exact_scene_admission))]
    #[test]
    fn colour_scope_dark_and_accent_color_override_follow_p1_invalidation() {
        const SCOPED: &str = r##"component App
  state brand = "light-dark(#a92d21, #ff9b90)"
  action flipBrand
    brand = brand == "light-dark(#a92d21, #ff9b90)" ? "light-dark(#fde047, #1e3a8a)" : "light-dark(#a92d21, #ff9b90)"
  view
    column width="100%" height="100%" background-color="Canvas" testId="host-canvas"
      button press=flipBrand testId="flip-brand"
        text "Flip"
      column accent-color=brand testId="brand-scope"
        text "PlainLabel" color="CanvasText" testId="plain-in-brand"
        button background-color="AccentColor" testId="brand-cta"
          text "Action" color="AccentColorText" testId="brand-cta-text"
        column background-color="Highlight" testId="brand-hi"
        column accent-color="auto" testId="auto-reset"
          text "ResetLink" color="LinkText" testId="reset-link"
      column color-scheme="dark" background-color="Canvas" testId="dark-card"
        text "DarkCardText" color="CanvasText" testId="dark-card-text"
        button background-color="AccentColor" testId="dark-card-cta"
          text "DarkCTA" color="AccentColorText"
"##;
        let plan = contract::compile(SCOPED).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);

        let host_canvas = mirror.by_test_id("host-canvas").unwrap();
        let plain_in_brand = mirror.by_test_id("plain-in-brand").unwrap();
        let brand_cta = mirror.by_test_id("brand-cta").unwrap();
        let brand_cta_text = mirror.by_test_id("brand-cta-text").unwrap();
        let brand_hi = mirror.by_test_id("brand-hi").unwrap();
        let reset_link = mirror.by_test_id("reset-link").unwrap();
        let dark_card = mirror.by_test_id("dark-card").unwrap();
        let dark_card_text = mirror.by_test_id("dark-card-text").unwrap();
        let dark_card_cta = mirror.by_test_id("dark-card-cta").unwrap();

        // Host light palette on outer canvas; dark forest palette inside `color-scheme="dark"` card.
        assert_eq!(mirror.nodes[&host_canvas].background, 0xFFF6_FBF2);
        assert_eq!(mirror.nodes[&dark_card].background, 0xFF10_150F);
        assert_eq!(mirror.nodes[&dark_card_text].text_color, 0xFFDF_E4DC);
        assert_eq!(mirror.nodes[&dark_card_cta].background, 0xFF87_D99E);

        // Branded accent-color (#a92d21 light crimson -> white AccentColorText; Highlight @ 40% = 0x66).
        assert_eq!(mirror.nodes[&brand_cta].background, 0xFFA9_2D21);
        assert_eq!(mirror.nodes[&brand_cta_text].text_color, 0xFFFF_FFFF);
        assert_eq!(mirror.nodes[&brand_hi].background, 0x66A9_2D21);
        // `accent-color="auto"` resets back to device dynamic primary (#1B6D3B).
        assert_eq!(mirror.nodes[&reset_link].text_color, 0xFF1B_6D3B);

        // Incremental accent-color change repaints brand-cta/text/hi ONLY, NOT plain-in-brand or reset-link (P1).
        let flip = mirror.by_test_id("flip-brand").unwrap();
        assert!(session.press(mirror.revision, flip, mirror.nodes[&flip].generation, 10));
        let d_flip = session.take_and_acknowledge_delta().unwrap().to_vec();
        let applied = mirror.apply(&d_flip);
        assert!(!applied.whole, "accent toggle must stay incremental");
        // Bright yellow #fde047 light accent -> black AccentColorText for contrast.
        assert_eq!(mirror.nodes[&brand_cta].background, 0xFFFD_E047);
        assert_eq!(mirror.nodes[&brand_cta_text].text_color, 0xFF00_0000);
        assert_eq!(mirror.nodes[&brand_hi].background, 0x66FD_E047);
        assert!(
            !applied.masks.contains_key(&plain_in_brand),
            "accent-only ColourScope edit must NOT repaint non-accent CanvasText sibling (P1)"
        );
        assert!(
            !applied.masks.contains_key(&reset_link),
            "accent-only ColourScope edit must stop at nested accent-color=\"auto\" boundary (P1)"
        );
        assert!(
            !applied.masks.contains_key(&dark_card),
            "accent-only ColourScope edit must not touch unrelated dark card (P1)"
        );
    }

    #[test]
    fn seeded_invalid_dynamic_palette_lengths_fail_closed_p13() {
        const APP: &str = "component App\n  view\n    column background-color=\"Canvas\"\n      text \"Hi\" color=\"CanvasText\"\n";
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        assert!(DynamicPalette::from_words(&[]).is_none());
        assert!(DynamicPalette::from_words(&[0; 12]).is_none());
        assert!(DynamicPalette::from_words(&[0; 23]).is_none());
        assert!(DynamicPalette::from_words(&[0; 25]).is_none());
        assert!(session.set_dynamic_palette(&[]).is_err());
        assert!(session.set_dynamic_palette(&[0; 23]).is_err());
        assert!(session.set_dynamic_palette(&[0; 25]).is_err());
    }

    #[test]
    fn incremental_role_to_literal_and_removal_transitions_update_wire() {
        const APP: &str = r##"component App
  state step = 0
  action next
    step = (step + 1) % 3
  view
    column width="100%" height="100%"
      button press=next testId="step-btn"
        text "Next"
      column width=120 height=48 background-color=(step == 0 ? "AccentColor" : step == 1 ? "#123456" : "transparent") testId="swatch"
        text "Sample" color=(step == 0 ? "AccentColorText" : step == 1 ? "#abcdef" : "CanvasText") testId="sample"
"##;
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);
        let swatch = mirror.by_test_id("swatch").unwrap();
        let sample = mirror.by_test_id("sample").unwrap();
        assert_eq!(mirror.nodes[&swatch].background, 0xFF1B_6D3B);
        assert_eq!(mirror.nodes[&sample].text_color, 0xFFFF_FFFF);

        // Step 0 -> 1: role replaced by literal hex (Table::ColourRoles removal + Paint/TextColour).
        let btn = mirror.by_test_id("step-btn").unwrap();
        assert!(session.press(mirror.revision, btn, mirror.nodes[&btn].generation, 10));
        let d1 = session.take_and_acknowledge_delta().unwrap().to_vec();
        let a1 = mirror.apply(&d1);
        assert!(!a1.whole);
        assert_eq!(mirror.nodes[&swatch].background, 0xFF12_3456);
        assert_eq!(mirror.nodes[&sample].text_color, 0xFFAB_CDEF);

        // Step 1 -> 2: literal replaced by transparent / CanvasText role.
        assert!(session.press(mirror.revision, btn, mirror.nodes[&btn].generation, 20));
        let d2 = session.take_and_acknowledge_delta().unwrap().to_vec();
        let a2 = mirror.apply(&d2);
        assert!(!a2.whole);
        assert_eq!(mirror.nodes[&swatch].background, 0);
        assert_eq!(mirror.nodes[&sample].text_color, 0xFF18_1D18);

        // Step 2 -> 0: back to AccentColor / AccentColorText.
        assert!(session.press(mirror.revision, btn, mirror.nodes[&btn].generation, 30));
        let d3 = session.take_and_acknowledge_delta().unwrap().to_vec();
        let a3 = mirror.apply(&d3);
        assert!(!a3.whole);
        assert_eq!(mirror.nodes[&swatch].background, 0xFF1B_6D3B);
        assert_eq!(mirror.nodes[&sample].text_color, 0xFFFF_FFFF);
    }

    #[cfg(all(exact_native, exact_scene_admission))]
    #[test]
    fn translucent_accent_composites_against_surface_for_contrast_ink() {
        const APP: &str = r##"component App
  view
    column width="100%" height="100%" background-color="Canvas"
      column accent-color="#00000020"
        button background-color="AccentColor" testId="light-btn"
          text "OnLightTranslucent" color="AccentColorText" testId="light-ink"
      column color-scheme="dark" background-color="Canvas" accent-color="#FFFFFF20"
        button background-color="AccentColor" testId="dark-btn"
          text "OnDarkTranslucent" color="AccentColorText" testId="dark-ink"
"##;
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);
        // #00000020 composited over light surface #F6FBF2 is light grey -> black ink.
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("light-ink").unwrap()].text_color,
            0xFF00_0000,
            "translucent dark accent on light surface must pick black high-contrast ink"
        );
        // #FFFFFF20 composited over dark surface #10150F is dark grey -> white ink.
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("dark-ink").unwrap()].text_color,
            0xFFFF_FFFF,
            "translucent white accent on dark surface must pick white high-contrast ink"
        );
    }

    #[cfg(all(exact_native, exact_scene_admission))]
    #[test]
    fn unstyled_text_inside_forced_dark_scope_resolves_dark_on_surface() {
        const APP: &str = r##"component App
  view
    column width="100%" height="100%" background-color="Canvas"
      text "Light Default" testId="light-txt"
      column color-scheme="dark" background-color="Canvas"
        text "Dark Default" testId="dark-txt"
        text "Authored" color="#123456" testId="authored-txt"
"##;
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);
        let light_txt = mirror.by_test_id("light-txt").unwrap();
        let dark_txt = mirror.by_test_id("dark-txt").unwrap();
        let authored_txt = mirror.by_test_id("authored-txt").unwrap();
        assert_eq!(
            mirror.nodes[&light_txt].text_color, 0xFF18_1D18,
            "unstyled text in light scope must resolve light Material You onSurface"
        );
        assert_eq!(
            mirror.nodes[&dark_txt].text_color, 0xFFDF_E4DC,
            "unstyled text inside forced dark scope must resolve dark onSurface on a light host"
        );
        assert_eq!(
            mirror.nodes[&authored_txt].text_color, 0xFF12_3456,
            "explicit authored text color must override default onSurface ink"
        );
    }

    #[cfg(all(exact_native, exact_scene_admission))]
    #[test]
    fn translucent_accent_resolves_painted_ancestor_backdrop_and_invalidates_on_change() {
        const APP: &str = r##"component App
  state darkBackdrop = true
  action flipBackdrop
    darkBackdrop = !darkBackdrop
  view
    column width="100%" height="100%" background-color="Canvas"
      button press=flipBackdrop testId="flip-bg"
        text "FlipBG"
      column background-color=(darkBackdrop ? "#000000" : "#FFFFFF") accent-color="#00000020" testId="backdrop-box"
        button background-color="AccentColor" testId="cta"
          text "OnBackdrop" color="AccentColorText" testId="ink"
"##;
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);
        let ink_id = mirror.by_test_id("ink").unwrap();
        // Light host, but black container underneath #00000020 accent -> white ink (21:1, not 1:1).
        assert_eq!(
            mirror.nodes[&ink_id].text_color, 0xFFFF_FFFF,
            "translucent dark accent over explicit black container must pick white ink"
        );

        // Incremental ancestor background flip (#000000 -> #FFFFFF) must re-evaluate AccentColorText.
        let flip = mirror.by_test_id("flip-bg").unwrap();
        assert!(session.press(mirror.revision, flip, mirror.nodes[&flip].generation, 10));
        let d1 = session.take_and_acknowledge_delta().unwrap().to_vec();
        let applied = mirror.apply(&d1);
        assert!(!applied.whole, "backdrop flip must stay incremental");
        assert_eq!(
            mirror.nodes[&ink_id].text_color, 0xFF00_0000,
            "translucent dark accent over explicit white container must flip to black ink"
        );
    }

    #[cfg(exact_canvas_images)]
    #[test]
    fn retained_image_switching_from_symbol_to_untinted_raster_clears_tint_and_tracks_transparent()
    {
        const APP: &str = r##"component App
  state asSymbol = true
  action swap
    asSymbol = !asSymbol
  view
    column width="100%" height="100%" background-color="Canvas"
      button press=swap testId="swap-btn"
        text "Swap"
      image (asSymbol ? "symbol:bag-fill" : "https://example.com/photo.png") width=32 height=32 testId="img"
      image "https://example.com/photo.png" -exact-tint-color="#00000000" width=32 height=32 testId="clear-black-tint"
      image "https://example.com/photo.png" -exact-tint-color="#ff000000" width=32 height=32 testId="clear-red-tint"
      image "https://example.com/photo.png" width=32 height=32 testId="untinted-photo"
      text "ClearBlackText" color="#00000000" testId="clear-black-text"
"##;
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);
        let img = mirror.by_test_id("img").unwrap();
        // Symbol starts with default onSurface tint (#181D18) and has_text_color=true.
        assert!(mirror.nodes[&img].has_text_color);
        assert_eq!(mirror.nodes[&img].text_color, 0xFF18_1D18);

        // Switching the retained Image node to an untinted raster photo clears has_text_color & text_color.
        let swap = mirror.by_test_id("swap-btn").unwrap();
        assert!(session.press(mirror.revision, swap, mirror.nodes[&swap].generation, 10));
        let d1 = session.take_and_acknowledge_delta().unwrap().to_vec();
        let a1 = mirror.apply(&d1);
        assert!(!a1.whole);
        assert!(
            !mirror.nodes[&img].has_text_color && mirror.nodes[&img].text_color == 0,
            "switching a retained symbol node to an untinted raster must clear stale tint"
        );

        // Transparent black (#00000000), transparent non-black (#FF000000 RGBA -> 0x00FF0000 ARGB),
        // and omitted tint stay distinguishable via has_text_color.
        let clear_black_tint = &mirror.nodes[&mirror.by_test_id("clear-black-tint").unwrap()];
        assert!(clear_black_tint.has_text_color);
        assert_eq!(clear_black_tint.text_color, 0x0000_0000);

        let clear_red_tint = &mirror.nodes[&mirror.by_test_id("clear-red-tint").unwrap()];
        assert!(clear_red_tint.has_text_color);
        assert_eq!(clear_red_tint.text_color, 0x00FF_0000);

        let untinted = &mirror.nodes[&mirror.by_test_id("untinted-photo").unwrap()];
        assert!(!untinted.has_text_color);
        assert_eq!(untinted.text_color, 0);

        let clear_black_text = &mirror.nodes[&mirror.by_test_id("clear-black-text").unwrap()];
        assert!(clear_black_text.has_text_color);
        assert_eq!(clear_black_text.text_color, 0x0000_0000);
    }

    #[test]
    fn palette_update_during_outstanding_publication_flushes_after_ack() {
        const APP: &str = "component App\n  view\n    column width=\"100%\" height=\"100%\" background-color=\"Canvas\" testId=\"root\"\n      text \"Hi\" color=\"CanvasText\"\n";
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        let ocean = sample_ocean_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        // Take initial publication WITHOUT acknowledging it yet (flight in progress).
        let d0 = session.take_delta().expect("initial delta").to_vec();
        let exact_android::FlightState::InFlight {
            flight_seq: seq0,
            revision: rev0,
            generation: gen0,
            ..
        } = session.flight_state()
        else {
            panic!("expected in-flight publication");
        };
        let mut mirror = Mirror::default();
        mirror.apply(&d0);
        let root = mirror.by_test_id("root").unwrap();
        assert_eq!(mirror.nodes[&root].background, 0xFFF6_FBF2);

        // Wallpaper swaps while publication `seq0` is still in flight.
        assert!(session.set_dynamic_palette(&ocean).unwrap());
        assert!(
            session.take_delta().is_none(),
            "in-flight publication must not be overwritten before ack"
        );

        // Once the host acknowledges `seq0`, the queued whole theme refresh flushes with ocean.
        assert!(session.acknowledge_delta(seq0, rev0, gen0));
        let d1 = session
            .take_delta()
            .expect("pending palette refresh after ack")
            .to_vec();
        let exact_android::FlightState::InFlight {
            flight_seq: seq1,
            revision: rev1,
            generation: gen1,
            ..
        } = session.flight_state()
        else {
            panic!("expected second in-flight publication");
        };
        let a1 = mirror.apply(&d1);
        assert!(a1.whole);
        assert_eq!(mirror.nodes[&root].background, 0xFFF8_F9FF);
        assert!(session.acknowledge_delta(seq1, rev1, gen1));
    }

    #[cfg(all(exact_native, exact_scene_admission))]
    #[test]
    fn nested_colour_scope_flip_invalidates_translucent_accent_text_matching_whole_encode() {
        // Outer container flips `color-scheme` between light and dark, changing its `Canvas`
        // backdrop. An inner `color-scheme="light"` override stops `inv.scheme` traversal, yet
        // the translucent `AccentColorText` descendant must still invalidate incrementally.
        const APP: &str = r##"component App
  state outerDark = false
  action toggle
    outerDark = !outerDark
  view
    column width="100%" height="100%" color-scheme=(outerDark ? "dark" : "light") background-color="Canvas"
      button testId="flip-btn" press=toggle
        text "Flip"
      column color-scheme="light" accent-color="#00000020"
        column background-color="AccentColor"
          text "Badge" testId="badge" color="AccentColorText"
"##;
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);
        let badge = mirror.by_test_id("badge").unwrap();
        // Light Canvas backdrop + 12.5% black accent -> light effective surface -> black ink.
        assert_eq!(mirror.nodes[&badge].text_color, 0xFF00_0000);

        let flip = mirror.by_test_id("flip-btn").unwrap();
        assert!(session.press(mirror.revision, flip, mirror.nodes[&flip].generation, 10));
        let d1 = session.take_and_acknowledge_delta().unwrap().to_vec();
        let a1 = mirror.apply(&d1);
        assert!(!a1.whole, "outer scheme flip must be an incremental delta");
        let incremental_ink = mirror.nodes[&badge].text_color;
        assert_eq!(
            incremental_ink, 0xFFFF_FFFF,
            "dark outer Canvas behind fixed-light inner scope must flip AccentColorText to white"
        );

        // Compare directly against a fresh whole encode under the same state.
        let ocean = sample_ocean_palette_words();
        assert!(session.set_dynamic_palette(&ocean).unwrap());
        let _ = session.take_and_acknowledge_delta().unwrap();
        assert!(session.set_dynamic_palette(&forest).unwrap());
        let d_whole = session.take_and_acknowledge_delta().unwrap().to_vec();
        let mut fresh = Mirror::default();
        let a_whole = fresh.apply(&d_whole);
        assert!(a_whole.whole);
        assert_eq!(
            incremental_ink,
            fresh.nodes[&fresh.by_test_id("badge").unwrap()].text_color
        );
    }

    #[cfg(all(exact_native, exact_scene_admission))]
    #[test]
    fn resolve_backdrop_handles_host_surface_outer_accent_and_deep_translucent_stacks() {
        // 1. Unbacked forced-dark subtree on a light host uses host Surface (light), not leaf dark.
        // 2. Outer opaque dark AccentColor container participates in inner translucent accent backdrop.
        // 3. >16 translucent layers over an opaque dark ancestor keep the opaque ancestor intact.
        let mut src = String::from(
            r##"component App
  view
    column width="100%" height="100%"
      column color-scheme="dark" accent-color="#FFFFFF20"
        column background-color="AccentColor"
          text "UnbackedDark" testId="unbacked-dark" color="AccentColorText"
      column accent-color="#111111" background-color="AccentColor"
        column accent-color="#00000020" background-color="AccentColor"
          text "NestedAccent" testId="nested-accent" color="AccentColorText"
      column background-color="#000000"
"##,
        );
        for depth in 0..18 {
            src.push_str(&"  ".repeat(4 + depth));
            src.push_str("column background-color=\"#FFFFFF05\"\n");
        }
        src.push_str(&"  ".repeat(22));
        src.push_str("column accent-color=\"#00000020\" background-color=\"AccentColor\"\n");
        src.push_str(&"  ".repeat(23));
        src.push_str("text \"Deep\" testId=\"deep-accent\" color=\"AccentColorText\"\n");

        let plan = contract::compile(&src).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);

        // Light host (`host_dark = false`) + unbacked `#FFFFFF20` -> light backdrop -> black ink.
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("unbacked-dark").unwrap()].text_color,
            0xFF00_0000,
            "unbacked forced-dark subtree on light host must composite over light host surface"
        );
        // Outer `#111111` AccentColor + inner `#00000020` AccentColor -> dark backdrop -> white ink.
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("nested-accent").unwrap()].text_color,
            0xFFFF_FFFF,
            "outer AccentColor ancestor must contribute to inner translucent accent backdrop"
        );
        // 18 translucent `#FFFFFF05` layers over opaque `#000000` -> still dark -> white ink.
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("deep-accent").unwrap()].text_color,
            0xFFFF_FFFF,
            "opaque dark ancestor past 16 translucent layers must not be dropped"
        );
    }

    #[cfg(all(exact_native, exact_scene_admission))]
    #[test]
    fn material_glass_tint_and_intervening_overlay_drive_translucent_accent_contrast() {
        // 1. Glass-tinted Material ancestor switching between black and white invalidates and
        //    drives AccentColorText contrast incrementally.
        // 2. A translucent #FFFFFFCC overlay between #000000AA AccentColor fill and AccentColorText
        //    composites in true stack order (#FFFFFF -> #000000AA -> #FFFFFFCC ≈ #DDDDDD -> black ink).
        const APP: &str = r##"component App
  state darkGlass = true
  action flipGlass
    darkGlass = !darkGlass
  view
    column width="100%" height="100%"
      button testId="flip-glass" press=flipGlass
        text "Flip"
      column backgroundMaterial="glass" -exact-glass-tint=(darkGlass ? "#000000" : "#FFFFFF")
        column accent-color="#00000020" background-color="AccentColor"
          text "GlassText" testId="glass-text" color="AccentColorText"
      column background-color="#FFFFFF" accent-color="#000000AA"
        column background-color="AccentColor"
          column background-color="#FFFFFFCC"
            text "OverlayText" testId="overlay-text" color="AccentColorText"
"##;
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);

        let glass_text = mirror.by_test_id("glass-text").unwrap();
        let overlay_text = mirror.by_test_id("overlay-text").unwrap();
        // Opaque black glass tint behind 12.5% black accent -> white ink.
        assert_eq!(
            mirror.nodes[&glass_text].text_color, 0xFFFF_FFFF,
            "opaque black glass tint behind translucent accent must yield white ink"
        );
        // True stack order: #FFFFFF -> #000000AA (#555555) -> #FFFFFFCC (#DDDDDD) -> black ink.
        assert_eq!(
            mirror.nodes[&overlay_text].text_color, 0xFF00_0000,
            "intervening translucent white overlay over AccentColor fill must yield black ink"
        );

        // Flip glass tint to opaque white incrementally -> ink flips to black without whole encode.
        let flip = mirror.by_test_id("flip-glass").unwrap();
        assert!(session.press(mirror.revision, flip, mirror.nodes[&flip].generation, 10));
        let d1 = session.take_and_acknowledge_delta().unwrap().to_vec();
        let a1 = mirror.apply(&d1);
        assert!(!a1.whole);
        assert_eq!(
            mirror.nodes[&glass_text].text_color, 0xFF00_0000,
            "flipping glass tint to white must invalidate AccentColorText incrementally to black"
        );
    }

    #[cfg(exact_canvas_images)]
    #[test]
    fn symbol_ignores_exact_tint_color_role_in_favor_of_symbol_tint() {
        const APP: &str = r#"component App
  view
    column width="100%" height="100%"
      image "symbol:star" testId="sym" width=24 height=24 color="CanvasText" -exact-tint-color="-exact-system-red"
"#;
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);
        let sym = &mirror.nodes[&mirror.by_test_id("sym").unwrap()];
        assert!(sym.has_text_color);
        assert_eq!(
            sym.text_color, 0xFF18_1D18,
            "symbol: image must resolve symbol_tint (CanvasText -> onSurface), ignoring -exact-tint-color"
        );
    }

    #[cfg(all(exact_native, exact_scene_admission))]
    #[test]
    fn opaque_overlay_above_translucent_accent_yields_high_contrast_ink() {
        // An opaque or high-alpha white overlay above either a translucent `#000000AA` or opaque
        // `#000000` AccentColor ancestor hides the dark accent fill; AccentColorText must contrast
        // against the visible white overlay (black ink) and update incrementally when the overlay
        // colour flips.
        const APP: &str = r##"component App
  state lightOverlay = false
  action flip
    lightOverlay = !lightOverlay
  view
    column width="100%" height="100%" background-color="#FFFFFF" accent-color="#000000AA"
      button "Flip" testId="flip-ov" press=flip
      column background-color="AccentColor"
        column background-color="#FFFFFF"
          text "OpaquePaint" testId="opaque-paint" color="AccentColorText"
        column backgroundMaterial="glass" -exact-glass-tint="#FFFFFF"
          text "OpaqueGlass" testId="opaque-glass" color="AccentColorText"
      column accent-color="#000000" background-color="AccentColor"
        column background-color="AccentColorText" testId="bg-act"
          text "SelfAct" testId="self-act" color="AccentColorText"
        column background-color="#FFFFFF"
          text "OpaqueAccentOpaqueOverlay" testId="oa-opaque" color="AccentColorText"
          column background-color="AccentColorText" testId="nested-act-bg"
            text "NestedAct" testId="nested-act-txt" color="AccentColorText"
        column background-color="#FFFFFFD8"
          text "OpaqueAccentTransOverlay" testId="oa-trans" color="AccentColorText"
        column background-color=(lightOverlay ? "#FFFFFF" : "#000000")
          text "OpaqueAccentFlip" testId="oa-flip" color="AccentColorText"
      column accent-color="auto" background-color="AccentColor"
        column background-color="#FFFFFF"
          text "PlatformAccentOverlay" testId="plat-ov" color="AccentColorText"
      column accent-color="light-dark(#000000, #FFFFFF)" color-scheme="light" background-color="AccentColor"
        column color-scheme="dark" background-color="#000000"
          text "CrossScheme" testId="cross-scheme" color="AccentColorText"
      column accent-color="#00000000" background-color="AccentColor" backgroundMaterial="glass" -exact-glass-tint="#000000"
        text "GlassTransparentRole" testId="glass-trans-role" color="AccentColorText"
"##;
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);

        assert_eq!(
            mirror.nodes[&mirror.by_test_id("opaque-paint").unwrap()].text_color,
            0xFF00_0000,
            "opaque white paint overlay over translucent AccentColor must yield black ink"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("opaque-glass").unwrap()].text_color,
            0xFF00_0000,
            "opaque white glass overlay over translucent AccentColor must yield black ink"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("bg-act").unwrap()].background,
            0xFFFF_FFFF,
            "background-color=AccentColorText inside opaque black AccentColor must not self-invert"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("self-act").unwrap()].text_color,
            0xFF00_0000,
            "AccentColorText text inside AccentColorText white background must yield black ink"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("nested-act-bg").unwrap()].background,
            0xFF00_0000,
            "AccentColorText background over white overlay must resolve black"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("nested-act-txt").unwrap()].text_color,
            0xFFFF_FFFF,
            "AccentColorText text inside black AccentColorText background must resolve white"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("cross-scheme").unwrap()].text_color,
            0xFFFF_FFFF,
            "cross color-scheme dark #000000 overlay over light-dark AccentColor must yield white ink"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("glass-trans-role").unwrap()].text_color,
            0xFFFF_FFFF,
            "transparent AccentColor with dark Glass fallback must yield white ink"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("plat-ov").unwrap()].text_color,
            0xFF00_0000,
            "opaque white overlay over platform forest Primary AccentColor must yield black ink"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("oa-opaque").unwrap()].text_color,
            0xFF00_0000,
            "opaque white overlay over opaque black AccentColor must yield black ink"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("oa-trans").unwrap()].text_color,
            0xFF00_0000,
            "high-alpha white overlay over opaque black AccentColor must yield black ink"
        );
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("oa-flip").unwrap()].text_color,
            0xFFFF_FFFF,
            "black overlay over opaque black AccentColor yields white ink"
        );

        let flip_id = mirror.by_test_id("flip-ov").unwrap();
        assert!(session.press(
            mirror.revision,
            flip_id,
            mirror.nodes[&flip_id].generation,
            10,
        ));
        let d1 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d1);
        assert_eq!(
            mirror.nodes[&mirror.by_test_id("oa-flip").unwrap()].text_color,
            0xFF00_0000,
            "incremental flip to white overlay over opaque black AccentColor must yield black ink"
        );
    }

    #[cfg(all(exact_native, exact_scene_admission, exact_canvas_images))]
    #[test]
    fn native_button_symbol_honors_semantic_and_literal_tint_over_inherited_color() {
        // Native button caption symbols publish `-exact-tint-color` through `ImageStyle`:
        // - semantic role -> `ImageStyle.symbol_ink` (tracks dynamic accent-color changes)
        // - literal tint  -> `ImageStyle.tint` (must not be clobbered by inherited `color` role)
        // - AccentColorText -> tracks ancestor backdrop changes incrementally
        const APP: &str = r##"component App
  state alt = false
  action flip
    alt = !alt
  view
    column width="100%" height="100%" color="CanvasText" accent-color=(alt ? "#FF2D55" : "#0A84FF")
      button testId="flip-btn" press=flip
        image "symbol:star" testId="btn-accent" font-size=20 -exact-tint-color="AccentColor"
        text "Flip"
      button testId="lit-btn" press=flip
        image "symbol:heart" testId="btn-literal" font-size=20 -exact-tint-color="#FF0055"
        text "Lit"
      column background-color=(alt ? "#000000" : "#FFFFFF") accent-color="#00000020"
        column background-color="AccentColor"
          button testId="contrast-btn" press=flip
            image "symbol:star" testId="btn-contrast" font-size=20 -exact-tint-color="AccentColorText"
            text "Contrast"
"##;
        let plan = contract::compile(APP).unwrap().encode();
        let mut session = Session::boot(
            &plan,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let forest = sample_forest_palette_words();
        assert!(session.set_dynamic_palette(&forest).unwrap());

        let mut mirror = Mirror::default();
        let d0 = session.take_and_acknowledge_delta().unwrap().to_vec();
        mirror.apply(&d0);

        let flip = mirror.by_test_id("flip-btn").unwrap();
        assert_eq!(
            mirror.nodes[&flip].kind,
            exact_scene::Kind::Button as u8,
            "button with symbol + text caption must lower as native Kind::Button"
        );
        let accent_sym = mirror.by_test_id("btn-accent").unwrap();
        let literal_sym = mirror.by_test_id("btn-literal").unwrap();
        let contrast_sym = mirror.by_test_id("btn-contrast").unwrap();
        assert_eq!(
            mirror.nodes[&accent_sym].text_color, 0xFF0A_84FF,
            "native button symbol semantic -exact-tint-color must resolve ImageStyle.symbol_ink"
        );
        assert_eq!(
            mirror.nodes[&literal_sym].text_color, 0xFFFF_0055,
            "native button symbol literal -exact-tint-color must not be overwritten by inherited CanvasText"
        );
        assert_eq!(
            mirror.nodes[&contrast_sym].text_color, 0xFF00_0000,
            "native button symbol AccentColorText over light backdrop must yield black ink"
        );

        assert!(session.press(mirror.revision, flip, mirror.nodes[&flip].generation, 10));
        let d1 = session.take_and_acknowledge_delta().unwrap().to_vec();
        let a1 = mirror.apply(&d1);
        assert!(!a1.whole, "incremental update after accent/backdrop flip");
        assert_eq!(
            mirror.nodes[&accent_sym].text_color, 0xFFFF_2D55,
            "native button symbol ImageStyle.symbol_ink must invalidate on accent-color change"
        );
        assert_eq!(
            mirror.nodes[&literal_sym].text_color, 0xFFFF_0055,
            "native button symbol literal tint stays unchanged across accent flip"
        );
        assert_eq!(
            mirror.nodes[&contrast_sym].text_color, 0xFFFF_FFFF,
            "native button symbol AccentColorText must invalidate to white over dark backdrop"
        );
    }
}
