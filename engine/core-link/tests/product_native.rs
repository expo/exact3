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
}

#[test]
fn open_scalar_style_component_links_and_hello_stays_free_of_open_scalar_runtime() {
    let open_comp = r##"component App {
  state w = 40
  state h = 20
  state r = 8
  action grow {
    w = w + 10
    h = h + 4
    r = r + 2
  }
  view {
    button(press=grow, aria-label="Grow") {
      view(width=w, height=h, border-radius=r, background-color="#EDE9E3")
    }
  }
}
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
