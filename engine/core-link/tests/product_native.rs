//! Native product-link emission and admission regressions for full `apps/shop`, closed explicit
//! `border-color` on iOS, and open scalar/corner style bindings (`P9`-verified against `hello`).

#[test]
fn closed_explicit_border_color_admits_without_current_color_and_seed_refuses() {
    let explicit = r##"component App
  state picked = false
  view
    view width=80 height=40 border-width=1 border-style="solid" border-color=(picked ? "#1C1B19" : "#E6E1D9")
"##;
    let plan = contract::compile(explicit).unwrap();
    let ios_links = exact_core_link::dynamic(exact_core_plan::StyleColumn::Ios);
    let missing = ios_links.admit(&plan).unwrap().missing;
    assert!(
        !missing.contains_key("paint.border-current-colour"),
        "closed explicit border-color must not require currentColor on iOS: {missing:?}"
    );
    // W1 seed: if any arm evaluates to `currentcolor`, admission on iOS (`role_paint = false`)
    // must still surface `paint.border-current-colour`.
    let current = explicit.replace("\"#E6E1D9\"", "\"currentcolor\"");
    let seed_plan = contract::compile(&current).unwrap();
    let seed_missing = ios_links.admit(&seed_plan).unwrap().missing;
    assert_eq!(
        seed_missing.get("paint.border-current-colour"),
        Some(&1),
        "W1 seed arm with currentcolor must trigger paint.border-current-colour on iOS: {seed_missing:?}"
    );

    // Closed derive border-color overriding shorthand `border="1px solid"` admits on iOS.
    let via_derive = r##"component App
  state picked = false
  derive line = picked ? "#1C1B19" : "#E6E1D9"
  view
    view width=80 height=40 border="1px solid" border-color=line
"##;
    let derive_plan = contract::compile(via_derive).unwrap();
    let derive_missing = ios_links.admit(&derive_plan).unwrap().missing;
    assert!(
        !derive_missing.contains_key("paint.border-current-colour"),
        "border=\"1px solid\" overridden by closed-arm derive border-color must admit on iOS: {derive_missing:?}"
    );

    // Ternary choosing between two closed-arm derives (e.g. `region == "All" ? accent : border`)
    // must admit without `paint.border-current-colour` on literal-colour Apple hosts.
    let nested_derive = r##"component App
  state dark = false
  state active = true
  derive accent = dark ? "#60a5fa" : "#1d4ed8"
  derive border = dark ? "#2a3754" : "#e2e8f0"
  view
    button border-width=1 border-style="solid" border-color=(active ? accent : border) aria-label="Filter"
      text "All"
"##;
    let nested_plan = contract::compile(nested_derive).unwrap();
    let nested_missing = ios_links.admit(&nested_plan).unwrap().missing;
    assert!(
        !nested_missing.contains_key("paint.border-current-colour"),
        "ternary over closed-arm derives in border-color must admit without currentColor: {nested_missing:?}"
    );

    // W1 seed: `border="1px solid"` alone (without explicit border-color) must still refuse.
    let bare_shorthand = r##"component App
  view
    view width=80 height=40 border="1px solid"
"##;
    let bare_plan = contract::compile(bare_shorthand).unwrap();
    let bare_missing = ios_links.admit(&bare_plan).unwrap().missing;
    assert_eq!(
        bare_missing.get("paint.border-current-colour"),
        Some(&1),
        "bare border=\"1px solid\" with implicit currentcolor must refuse on iOS: {bare_missing:?}"
    );
    // Build-time literal-colour macOS emission (`literal_colours = true`) must also refuse bare
    // `border="1px solid"` at build time rather than waiting for runtime boot (`P13`), and must
    // admit the ternary-over-closed-derives plan cleanly.
    let mac_err =
        exact_core_link::emit_native_with_colours(&bare_plan, false, false, true, false, true)
            .unwrap_err();
    assert!(
        mac_err.contains("paint.border-current-colour"),
        "literal-colour build admission must catch paint.border-current-colour: {mac_err}"
    );
    exact_core_link::emit_native_with_colours(&nested_plan, false, false, true, false, true)
        .expect("literal-colour build admission must admit ternary over closed derives");

    // `rem` font sizes (`font-size="0.66rem"`) must admit cleanly across iOS and Web columns.
    let rem_font = "component App:\n  view:\n    text \"Small\" font-size=\"0.66rem\"\n";
    let rem_plan = contract::compile(rem_font).unwrap();
    let rem_missing = ios_links.admit(&rem_plan).unwrap().missing;
    assert!(
        rem_missing.is_empty(),
        "font-size=\"0.66rem\" must admit cleanly: {rem_missing:?}"
    );
}

#[test]
fn open_scalar_style_component_links_and_hello_stays_free_of_open_scalar_runtime() {
    let open_comp = r##"component App:
  state w = 40
  state h = 20
  state r = 8
  action grow:
    w = w + 10
    h = h + 4
    r = r + 2
  view:
    button(press=grow, aria-label="Grow"):
      view(width=w, height=h, border-radius=r, background-color="#EDE9E3")
"##;
    let plan = contract::compile(open_comp).unwrap();
    let links = exact_core_link::emit(&plan).unwrap();
    assert!(
        links.contains("parse_scalar_open") && links.contains("bind_scalar_style"),
        "open scalar component must link scalar open binding helpers:\n{links}"
    );
    assert!(
        links.contains("dynamic_bound_with"),
        "open corner radius must link dynamic_bound_with:\n{links}"
    );
    // P9 check: hello must not link open scalar helpers or native tables.
    let hello = contract::compile_path(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract"),
    )
    .unwrap();
    let hello_links = exact_core_link::emit_native(&hello, true, false, true, false).unwrap();
    assert!(
        !hello_links.contains("parse_scalar_open")
            && !hello_links.contains("bind_scalar_style")
            && !hello_links.contains("dynamic_bound_with")
            && hello_links.contains("native: None"),
        "hello must not pay for open scalar styles or native tables:\n{hello_links}"
    );
}

#[test]
fn shop_emits_native_tables_and_admits_with_zero_missing_constructs() {
    let shop_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/shop/app.contract");
    let plan = contract::compile_path(&shop_path).unwrap();
    let links = exact_core_link::emit_native(&plan, true, true, true, false).unwrap();
    assert!(
        links.contains(
            "native: Some(const { &exact_core_plan::native_tables::NativeTables::select::<"
        ),
        "apps/shop native links must select non-empty NativeTables"
    );
    assert!(
        links.contains("parse_scalar_open") && links.contains("bind_scalar_style"),
        "apps/shop must emit open scalar binding support for Skeleton"
    );
    let admission = exact_core_link::dynamic_images(exact_core_plan::StyleColumn::Ios)
        .admit(&plan)
        .unwrap();
    assert!(
        admission.missing.is_empty(),
        "apps/shop must admit with zero missing constructs: {:?}",
        admission.missing
    );
}

#[test]
fn plan_uses_material_distinguishes_static_none_from_active_and_dynamic_materials() {
    let compile = |body: &str| {
        let src = format!("component App\n{body}");
        contract::compile(&src).unwrap_or_else(|e| panic!("compile failed for `{src}`: {e}"))
    };

    // Statically cleared material ("none") does not select native material support.
    let explicit_none = compile(
        r#"  view
    column backgroundMaterial="none"
      text "Plain"
"#,
    );
    assert!(
        !exact_core_link::plan_uses_material(&explicit_none),
        "static backgroundMaterial=\"none\" must not select material support"
    );

    // Closed ternary whose every arm is "none" is also statically inactive.
    let closed_all_none = compile(
        r#"  state flag = false
  view
    column backgroundMaterial=(flag ? "none" : "none")
      text "Plain"
"#,
    );
    assert!(
        !exact_core_link::plan_uses_material(&closed_all_none),
        "closed backgroundMaterial with only \"none\" arms must not select material support"
    );

    // Active static material ("glass", "regular") selects material support.
    for mat in ["glass", "regular", "thin"] {
        let active = compile(&format!(
            "  view\n    column backgroundMaterial=\"{mat}\"\n      text \"Mat\"\n"
        ));
        assert!(
            exact_core_link::plan_uses_material(&active),
            "backgroundMaterial=\"{mat}\" must select material support"
        );
    }

    // Dynamic state-bound material (closed choice with one active arm, or open state) selects support.
    let dynamic_choice = compile(
        r#"  state on = false
  view
    column backgroundMaterial=(on ? "glass" : "none")
      text "Toggle"
"#,
    );
    assert!(
        exact_core_link::plan_uses_material(&dynamic_choice),
        "dynamic backgroundMaterial ternary with active arm must select material support"
    );

    let open_state = compile(
        r#"  state mat = "none"
  action setMat(v: string)
    mat = v
  view
    column backgroundMaterial=mat
      input value=mat input=setMat aria-label="Material"
"#,
    );
    assert!(
        exact_core_link::plan_uses_material(&open_state),
        "open state-bound backgroundMaterial must conservatively select material support"
    );

    // Active glassGroup, buttonStyle, glassInteractive=true, and -exact-glass-tint select support.
    let group_auto = compile(
        r#"  view
    row glassGroup="auto" gap=8
      text "Group"
"#,
    );
    assert!(exact_core_link::plan_uses_material(&group_auto));

    let group_zero = compile(
        r#"  view
    row glassGroup=0
      text "Group"
"#,
    );
    assert!(exact_core_link::plan_uses_material(&group_zero));

    let button_style = compile(
        r#"  action go
  view
    button "Go" appearance="auto" buttonStyle="glass" press=go
"#,
    );
    assert!(exact_core_link::plan_uses_material(&button_style));

    // Static glassInteractive=false without any active material stays inactive; true selects support.
    let inactive_interactive = compile(
        r#"  view
    box backgroundMaterial="none" glassInteractive=false
      text "Inactive"
"#,
    );
    assert!(
        !exact_core_link::plan_uses_material(&inactive_interactive),
        "backgroundMaterial=\"none\" + glassInteractive=false must stay inactive"
    );

    let active_interactive = compile(
        r#"  view
    box backgroundMaterial="none" glassInteractive=true
      text "Active"
"#,
    );
    assert!(
        exact_core_link::plan_uses_material(&active_interactive),
        "glassInteractive=true must select material support"
    );

    let tinted = compile(
        r#"  view
    box backgroundMaterial="glass" -exact-glass-tint="rgba(232, 192, 99, 0.9)"
      text "Tint"
"#,
    );
    assert!(exact_core_link::plan_uses_material(&tinted));
}

#[test]
fn plan_uses_color_scheme_gates_only_color_scheme_bindings() {
    let compile = |body: &str| {
        let src = format!("component App\n{body}");
        contract::compile(&src).unwrap_or_else(|e| panic!("compile failed for `{src}`: {e}"))
    };
    let hello = contract::compile_path(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract"),
    )
    .unwrap();
    assert!(!exact_core_link::plan_uses_color_scheme(&hello));

    let accent_only = compile(
        r##"  view
    column accent-color="#0a84ff"
      text "AccentOnly"
"##,
    );
    assert!(
        !exact_core_link::plan_uses_color_scheme(&accent_only),
        "accent-color alone must not link color-scheme admission on Android"
    );

    let dark_scope = compile(
        r#"  view
    main color-scheme="dark"
      text "Dark"
"#,
    );
    assert!(exact_core_link::plan_uses_color_scheme(&dark_scope));

    let lexical_scope = compile(
        r#"  view:
    with style(color-scheme="dark"):
      column:
        text "Scoped"
"#,
    );
    assert!(exact_core_link::plan_uses_color_scheme(&lexical_scope));
}

#[test]
fn ios_literal_admission_admits_hr_form_controls_textarea_rows_and_fixed_forma_tokens() {
    let dir = std::env::temp_dir().join(format!("exact-core-link-w3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.forma"),
        "forma sample\n\ndials\n  accent: color = #2563eb\n  roundness: length = 12px in 4px..24px\n\ntheme\n  sample.accent = accent scheme=fixed\n  sample.radius = roundness\n  sample.ink = light-dark(#0f172a, #f8fafc)\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("app.contract"),
        r#"component App:
  state checked = false
  state amount = 50
  state choice = "a"
  state note = ""
  action setChecked(v: bool):
    checked = v
  action setAmount(v: number):
    amount = v
  action setChoice(v: string):
    choice = v
  action setNote(v: string):
    note = v
  view:
    column width="100%" max-width="40rem" padding=16 gap=12 border-radius="sample.radius" color="sample.ink":
      text "Title" color="sample.accent"
      hr
      input type="checkbox" checked=checked change=setChecked aria-label="Done"
      input type="range" value=amount min=0 max=100 input=setAmount aria-label="Amount"
      select value=choice change=setChoice aria-label="Choice":
        option value="a" "Alpha"
        option value="b" "Beta"
      textarea value=note input=setNote rows=6 aria-label="Body"
"#,
    )
    .unwrap();
    let plan = contract::compile_path(&dir.join("app.contract")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    exact_core_link::admit_ios(&plan, false)
        .expect("bare hr, form controls, textarea rows, rem widths, and fixed Forma tokens must admit under iOS literal colours");

    // Verify textarea rows actually changes measured intrinsic height in CoreSession.
    let sess_two = exact_core_link::boot(
        contract::compile(
            "component App:\n  view:\n    textarea value=\"\" aria-label=\"A\" rows=2\n",
        )
        .unwrap(),
        1,
        exact_core::layout_seam::Constraints::new(320 * 64, 640 * 64),
        exact_core_plan::StyleColumn::Ios,
    )
    .unwrap();
    let sess_six = exact_core_link::boot(
        contract::compile(
            "component App:\n  view:\n    textarea value=\"\" aria-label=\"A\" rows=6\n",
        )
        .unwrap(),
        2,
        exact_core::layout_seam::Constraints::new(320 * 64, 640 * 64),
        exact_core_plan::StyleColumn::Ios,
    )
    .unwrap();
    let h2 = sess_two
        .reader()
        .node_at(0)
        .unwrap()
        .layout
        .unwrap()
        .rect
        .height;
    let h6 = sess_six
        .reader()
        .node_at(0)
        .unwrap()
        .layout
        .unwrap()
        .rect
        .height;
    assert!(h6 > h2 * 2, "rows=6 ({h6}) must exceed 2x rows=2 ({h2})");
}

#[test]
fn cross_platform_styles_admit_on_ios_and_transform_text() {
    let plan = contract::compile(
        r#"component App:
  view:
    column cursor="pointer" box-shadow="0 2px 6px rgba(0, 0, 0, 0.12)" content-visibility="auto" contain-intrinsic-height="auto 320px":
      text "hello world" text-transform="uppercase"
      text "HELLO WORLD" text-transform="lowercase"
      text "hello world" text-transform="capitalize"
"#,
    )
    .unwrap();
    exact_core_link::admit_ios(&plan, false)
        .expect("cursor, box-shadow, text-transform, content-visibility, and contain-intrinsic-height must admit on iOS");
    assert!(exact_core_link::plan_uses_box_shadow(&plan));

    let none_shadow = contract::compile(
        "component App:\n  view:\n    box box-shadow=\"none\":\n      text \"plain\"\n",
    )
    .unwrap();
    assert!(!exact_core_link::plan_uses_box_shadow(&none_shadow));

    // Verify CoreSession computes text-transform styles and apply_text_transform transforms text.
    let session = exact_core_link::boot(
        plan,
        3,
        exact_core::layout_seam::Constraints::new(320 * 64, 640 * 64),
        exact_core_plan::StyleColumn::Ios,
    )
    .unwrap();
    let texts: Vec<_> = [(1, "hello world"), (2, "HELLO WORLD"), (3, "hello world")]
        .into_iter()
        .map(|(i, raw)| {
            let row = session.reader().node_at(i).unwrap();
            let style = session.core().computed_style(row.id).unwrap();
            exact_core::style_ir::apply_text_transform(raw, style.text_transform()).into_owned()
        })
        .collect();
    assert_eq!(texts, vec!["HELLO WORLD", "hello world", "Hello World"]);
}

#[test]
fn emit_matches_resolved_fixed_forma_token_literals_for_paint_and_linked_styles() {
    let dir =
        std::env::temp_dir().join(format!("exact-core-link-forma-emit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.forma"),
        "forma sample\n\ndials\n  accent: color = #2563eb\n  roundness: length = 12px in 4px..24px\n\ntheme\n  sample.accent = accent scheme=fixed\n  sample.radius = roundness\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("app.contract"),
        r#"component App:
  view:
    column width="100%" padding=16 border-radius="sample.radius" background-color="sample.accent":
      text "Hello" color="sample.accent"
"#,
    )
    .unwrap();
    let plan = contract::compile_path(&dir.join("app.contract")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let resolved_accent = exact_core_plan::theme_fixed_literal(&plan, "sample.accent")
        .expect("sample.accent resolves to a fixed colour literal");
    let resolved_radius = exact_core_plan::theme_fixed_literal(&plan, "sample.radius")
        .expect("sample.radius resolves to a fixed length literal");
    assert_eq!(resolved_radius, "12px");

    let emitted = exact_core_link::emit(&plan).unwrap();
    assert!(
        emitted.contains("\"sample.accent\"") && emitted.contains(&format!("{resolved_accent:?}")),
        "emitted style parse arms must match both raw and resolved colour token values:\n{emitted}"
    );
    assert!(
        emitted.contains("\"sample.radius\"") && emitted.contains("\"12px\""),
        "emitted style parse arms must match both raw and resolved length token values:\n{emitted}"
    );

    let native_emitted =
        exact_core_link::emit_native_with_colours(&plan, true, false, true, false, true).unwrap();
    assert!(
        native_emitted.contains(&format!("{resolved_accent:?}"))
            && native_emitted.contains("\"12px\""),
        "emitted native literal-colour links must match resolved fixed Forma token values:\n{native_emitted}"
    );
}

#[test]
fn named_text_style_headline_publishes_semibold_scene_weight_and_scroll_flex_end_resolves() {
    // `font="-exact-headline"` must publish weight 600 in `scene_weight` while
    // `font="-exact-body"` stays regular (0) and explicit `font-weight=500` overrides.
    let src = r#"component App:
  view:
    column width="100%" height="100%":
      scroll flex=1 min-height=0:
        column min-height="100%" box-sizing="border-box" padding=16 gap=8 justify-content="flex-end" width="100%":
          text "Short line" font="-exact-headline"
          text "Body line" font="-exact-body"
          text "Medium line" font="-exact-headline" font-weight=500
          button:
            text "Button inside"
"#;
    let plan = contract::compile(src).unwrap();
    let session = exact_core_link::boot(
        plan,
        3,
        exact_core::layout_seam::Constraints::new(402 * 64, 800 * 64),
        exact_core_plan::StyleColumn::Ios,
    )
    .unwrap();
    let reader = session.reader();
    let headline = reader.node_at(3).unwrap();
    let body = reader.node_at(4).unwrap();
    let medium = reader.node_at(5).unwrap();
    for (node, weight) in [(headline.id, 600), (body.id, 0), (medium.id, 500)] {
        let style = session.core().computed_style(node).unwrap();
        assert_eq!(style.text.scene_weight(false), weight);
    }
    // Inside a bounded flex parent (`column height="100%" > scroll flex=1 min-height=0`),
    // `min-height="100%"` + `justify-content="flex-end"` places children near the bottom.
    assert!(
        headline.frame()[1] > 400.0,
        "justify-content=flex-end under bounded scroll should place content near bottom, got y={}",
        headline.frame()[1]
    );
}

#[test]
fn a_capped_body_size_tracks_the_host_below_a_fixed_size_parent() {
    for size in [
        r#""min(-exact-body, 19px)""#,
        r#"(on ? "min(19px, -exact-body)" : "14px")"#,
    ] {
        let src = format!("component App:\n  state on = true\n  view:\n    column font-size=12:\n      text \"Body\" font-size={size}\n");
        let plan = contract::compile(&src).unwrap();
        let links = exact_core_link::emit_native(&plan, false, false, false, false).unwrap();
        assert!(links.contains("NAMED_STYLES") && links.contains("CappedFont("));
        let space = exact_core::layout_seam::Constraints::new(402 * 64, 800 * 64);
        let mut session =
            exact_core_link::boot(plan, 1, space, exact_core_plan::StyleColumn::Ios).unwrap();
        let root = session.reader().node_at(0).unwrap().id;
        let text = session.reader().node_at(1).unwrap().id;
        for size in [24., 17.6] {
            let body = exact_core::style_ir::BodyFont::from_points(size).unwrap();
            session.resize_session(&[root], space, body).unwrap();
            let style = session.core().computed_style(text).unwrap();
            assert_eq!(style.text.size(style.font_size), size.min(19.));
        }
    }
}
