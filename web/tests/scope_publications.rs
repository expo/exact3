use exact_static_web::{build, build_with_cold_entries, Build, ColdEntries};
use std::path::{Path, PathBuf};

#[test]
#[ignore = "driven by the publication scope check"]
fn app_publications() {
    let output = PathBuf::from(std::env::var_os("EXACT_SCRIPT_SCOPE_APPS").unwrap());
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps");
    for (name, path) in [
        ("appearance", "apple-appearance"),
        ("hello", "hello"),
        ("notes", "notes"),
        ("forma", "forma-starter"),
        ("turn", "web-fixture/turn"),
        ("fixture", "web-fixture"),
        ("routes", "web-fixture/routes"),
        ("tabs", "apple-tabs"),
    ] {
        for (mode, development) in [("release", false), ("development", true)] {
            let result = build(&Build {
                app: apps.join(path),
                out: output.join(name).join(mode),
                development,
                fragment: None,
            });
            assert_eq!(result.exit_code, 0, "{path}/{mode}: {:?}", result.findings);
        }
    }
}

fn fixture_publication(output: &Path) {
    let result = build_with_cold_entries(
        &Build {
            app: Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture"),
            out: output.into(),
            development: false,
            fragment: None,
        },
        ColdEntries::CompareDeferred,
    );
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
}

#[test]
fn cold_routes_omit_unreachable_shop_arms() {
    let output = tempfile::tempdir().unwrap();
    let output = output.path().join("site");
    fixture_publication(&output);
    // The form records composition and samples its draft before a gesture.
    for (file, limit) in [("form/index.html", 21605), ("live/index.html", 20431)] {
        let html = std::fs::read_to_string(output.join(file)).unwrap();
        let script = html.split_once("<script>").unwrap().1;
        for code in [
            "routeHref(",
            "function routeURL(",
            "product-return",
            "cart-badge",
        ] {
            assert!(!script.contains(code), "{file}: emitted {code}");
        }
        assert!(html.len() < limit, "{file}: {} >= {limit}", html.len());
    }
}

#[test]
fn cold_product_links_accept_fragments_from_the_query() {
    let output = tempfile::tempdir().unwrap();
    let output = output.path().join("site");
    fixture_publication(&output);
    for file in ["routes/3.html", "routes/4.html"] {
        let html = std::fs::read_to_string(output.join(file)).unwrap();
        assert_eq!(
            html.matches("function routeHrefBase(").count(),
            1,
            "{file}: the decoded category can contain a fragment"
        );
        assert_eq!(
            html.matches("function routeURL(").count(),
            1,
            "{file}: URL prelude"
        );
    }
}

fn publish_witness(source: &str, output: &Path, development: bool) {
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    let app = tempfile::tempdir().unwrap();
    std::fs::write(
        app.path().join("app.json"),
        include_str!("../../apps/hello/app.json")
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    std::fs::write(app.path().join("app.contract"), source).unwrap();
    let result = build_with_cold_entries(
        &Build {
            app: app.path().into(),
            out: output.into(),
            development,
            fragment: None,
        },
        ColdEntries::CompareDeferred,
    );
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
}

const LIVE: &str = r#"routes nav
  home "/"
    about "/about"

component App
  derive dest = "/about"
  action follow(url: string)
    nav = go(nav, url)
  view
    main navigationKey=`${top(nav).id}` navigate=follow
      link href=dest testId="derived-link"
        text "About"
      text top(nav).name testId="route-name"
"#;

const SCALAR: &str = r#"routes nav
  home "/" render=build
    about "/about" render=request

component App
  state count = 0
  derive current = top(nav)
  action follow(url: string)
    nav = go(nav, url)
  action add
    count = count + 1
  view
    main navigationKey=`${top(nav).id}` navigate=follow
      if current.name == "home"
        text "function routeHref(" testId="authored-marker"
        text count.toFixed(1) testId="amount"
        button press=add testId="add"
          text "Add"
        link href="/about" testId="about"
          text "About"
        if current.name == "about" and current.name != "home"
          text "Unreachable" testId="and-dead"
        if current.name == "home" and count == 1
          text "Live state" testId="and-live"
      else
        text "About" testId="route-name"
"#;

#[test]
fn cold_and_prunes_only_route_invariant_guards() {
    let output = tempfile::tempdir().unwrap();
    let site = output.path().join("site");
    publish_witness(SCALAR, &site, false);
    let html = std::fs::read_to_string(site.join("index.html")).unwrap();
    let script = html.split_once("<script>").unwrap().1;
    assert!(!script.contains("and-dead"), "dead name guard emitted");
    assert!(script.contains("and-live"), "state-based guard omitted");
}
#[test]
fn live_derive_of_literal_selects_its_href_helper() {
    let output = tempfile::tempdir().unwrap();
    for development in [false, true] {
        let site = output.path().join(if development {
            "development"
        } else {
            "release"
        });
        publish_witness(LIVE, &site, development);
        let html = std::fs::read_to_string(site.join("index.html")).unwrap();
        assert!(
            html.contains("href:routeHref("),
            "development={development}: dynamic href"
        );
        assert_eq!(
            html.matches("function routeHref(").count(),
            1,
            "development={development}: href helper"
        );
    }
}

#[test]
fn dynamic_fragment_href_selects_the_wrapper() {
    let output = tempfile::tempdir().unwrap();
    let source = LIVE.replacen(
        "derive dest = \"/about\"",
        "derive dest = \"/about#purpose\"",
        1,
    );
    assert_ne!(source, LIVE);
    let site = output.path().join("site");
    publish_witness(&source, &site, false);
    let html = std::fs::read_to_string(site.join("index.html")).unwrap();
    assert_eq!(html.matches("function routeHrefBase(").count(), 1);
    assert_eq!(html.matches("function routeHref(").count(), 1);
}
#[test]
fn scalar_cold_counter_selects_its_fixed_helper() {
    let output = tempfile::tempdir().unwrap();
    let scalar = scalar_source();
    let site = output.path().join("site");
    publish_witness(&scalar, &site, false);
    let html = std::fs::read_to_string(site.join("index.html")).unwrap();
    assert!(
        html.contains("function render(){const v0=String($fixed("),
        "scalar text update"
    );
    assert_eq!(html.matches("const $fixed=").count(), 1, "fixed helper");
}

#[test]
#[ignore = "driven by the Chromium scope witnesses"]
fn helper_publications() {
    let output = PathBuf::from(std::env::var_os("EXACT_SCRIPT_SCOPE_APPS").unwrap());
    let scalar = scalar_source();
    for (mode, development) in [("release", false), ("development", true)] {
        for (name, source) in [
            ("literal-href", LIVE),
            ("scalar-fixed", scalar.as_str()),
            ("route-guards", SCALAR),
            ("stateless-key", PATTERN),
        ] {
            publish_witness(source, &output.join(name).join(mode), development);
        }
    }
}
// A changing structural guard uses the transaction; the scalar counter stands alone.
fn scalar_source() -> String {
    let state_guard = "        if current.name == \"home\" and count == 1\n          text \"Live state\" testId=\"and-live\"\n";
    assert_eq!(SCALAR.matches(state_guard).count(), 1);
    SCALAR.replace(state_guard, "")
}

const PATTERN: &str = r#"routes nav
  home "/" render=build
    item "/items/:id" render=request

component App
  view
    main
      for number in [1] key=(number + 1)
        text "Row" testId="pattern-row"
"#;

#[test]
fn stateless_pattern_selects_the_finite_key_helper() {
    let output = tempfile::tempdir().unwrap();
    let site = output.path().join("site");
    publish_witness(PATTERN, &site, false);
    let html = std::fs::read_to_string(site.join("routes/1.html")).unwrap();
    assert!(html.contains("'key')"), "arithmetic key is lowered");
    assert_eq!(html.matches("function finite(").count(), 1, "finite helper");
}

const SLOT_HANDOFF: &str = r#"routes nav
  home "/" render=build
  shop "/shop" render=request
    detail "/shop/:id" render=request

component App
  state shopCount = 7
  state count = 0
  derive current = top(nav)
  action follow(url: string)
    nav = go(nav, url)
  action add
    count = count + 1
  view
    main navigationKey=`${current.id}` navigate=follow
      if current.name == "shop" or current.name == "detail"
        text `Shop ${shopCount}` testId="shop-count"
      if count == 1
        text "One" testId="one"
      button press=add testId="add"
        text "Add"
      link href="/shop" testId="shop"
        text "Shop"
"#;

#[test]
fn cold_slot_handoff_uses_the_script_slots() {
    let output = tempfile::tempdir().unwrap();
    let site = output.path().join("site");
    publish_witness(SLOT_HANDOFF, &site, false);
    let html = std::fs::read_to_string(site.join("index.html")).unwrap();
    assert!(
        html.contains("const read=()=>[s0]"),
        "cold script has only count"
    );
    assert!(
        html.contains("Object.defineProperty(regionState.slots,1,{get:()=>s0});"),
        "continuation slot 1 reads the cold script's count"
    );
}

#[test]
#[ignore = "driven by the Chromium pruning witnesses"]
fn slot_handoff_publication() {
    let output = PathBuf::from(std::env::var_os("EXACT_SCRIPT_SCOPE_APPS").unwrap());
    for (mode, development) in [("release", false), ("development", true)] {
        publish_witness(SLOT_HANDOFF, &output.join(mode), development);
    }
}

const SCOPED_GUARD: &str = r#"routes nav
  form "/" render=build
  live "/live" render=request

component App
  state marked = false
  derive current = top(nav)
  action follow(url: string)
    nav = go(nav, url)
  action mark
    marked = not marked
  view
    main navigationKey=`${current.id}` navigate=follow
      if current.name == "live"
        Badge(show=(current.name == "live" and current.name != "form"))
        button press=mark testId="mark"
          text "Mark"
        if marked
          text "Marked" testId="marked"
      else
        link href="/live" testId="live"
          text "Live"

component Badge
  props
    show: bool
  view
    if show
      text "Visible" testId="shown"
    else
      text "Hidden" testId="hidden"
"#;

#[test]
fn cold_guards_without_their_owner_frame_keep_both_arms() {
    let output = tempfile::tempdir().unwrap();
    let site = output.path().join("site");
    publish_witness(SCOPED_GUARD, &site, false);
    let html = std::fs::read_to_string(site.join("live/index.html")).unwrap();
    let script = html.split_once("<script>").unwrap().1;
    assert!(script.contains("shown"), "true arm is emitted");
    assert!(script.contains("hidden"), "false arm is emitted");
}

#[test]
#[ignore = "driven by the Chromium pruning witnesses"]
fn scoped_guard_publication() {
    let output = PathBuf::from(std::env::var_os("EXACT_SCRIPT_SCOPE_APPS").unwrap());
    for (mode, development) in [("release", false), ("development", true)] {
        publish_witness(SCOPED_GUARD, &output.join(mode), development);
    }
}

const ROUTE_ENCODE: &str = r#"routes nav
  form "/" render=build
  shop "/shop" render=request
    detail "/shop/:id" render=request

component App
  state email = ""
  derive current = top(nav)
  derive target = "/shop"
  action follow(url: string)
    nav = go(nav, url)
  action edit(value: string)
    email = value
  view
    main navigationKey=`${current.id}` navigate=follow
      if current.name == "shop" or current.name == "detail"
        link href=target testId="shop-link"
          text "Shop"
      if current.name == "form"
        input value=email input=edit aria-label="Segment" testId="email"
        text encodeRouteSegment("x" + email) testId="encoded"
        link href="/shop" testId="visit-shop"
          text "Shop"
"#;

#[test]
fn cold_route_encoder_is_selected_by_the_form_binding() {
    let output = tempfile::tempdir().unwrap();
    let site = output.path().join("site");
    publish_witness(ROUTE_ENCODE, &site, false);
    let html = std::fs::read_to_string(site.join("index.html")).unwrap();
    assert!(
        html.contains("return urlEncode(v)"),
        "encoder call is emitted"
    );
    assert_eq!(html.matches("const urlEncode=").count(), 1);
    assert!(
        !html.contains("function routeURL("),
        "form needs only the encoder"
    );
}

#[test]
#[ignore = "driven by the Chromium pruning witnesses"]
fn route_encoder_publication() {
    let output = PathBuf::from(std::env::var_os("EXACT_SCRIPT_SCOPE_APPS").unwrap());
    for (mode, development) in [("release", false), ("development", true)] {
        publish_witness(ROUTE_ENCODE, &output.join(mode), development);
    }
}

const ACTION_FRAGMENT: &str = r#"routes nav
  form "/" render=build
  docs "/docs" render=request

component App
  state dest = "/docs"
  derive current = top(nav)
  derive linkTarget = dest
  derive purpose = "/docs#purpose"
  action follow(url: string)
    nav = go(nav, url)
  action setPurpose
    dest = "/docs#purpose"
  action refuse
    dest = "/missing#purpose"
  view
    main navigationKey=`${current.id}` navigate=follow
      if current.name == "form"
        link href=linkTarget testId="destination"
          text "Go to the guide"
        button press=setPurpose testId="set-purpose"
          text "Go to the purpose section"
        button press=refuse testId="refuse"
          text "Use a missing destination"
      else
        link href=purpose testId="purpose-link"
          text "Purpose"
        text "Purpose" id="purpose" testId="purpose"
"#;

#[test]
fn action_fragment_selects_the_fragment_wrapper() {
    let output = tempfile::tempdir().unwrap();
    let site = output.path().join("site");
    publish_witness(ACTION_FRAGMENT, &site, false);
    let html = std::fs::read_to_string(site.join("index.html")).unwrap();
    assert_eq!(html.matches("function routeHrefBase(").count(), 1);
}

#[test]
fn fragment_selection_follows_reaching_values() {
    let safe = ACTION_FRAGMENT
        .replace("dest = \"/docs#purpose\"", "dest = \"/docs\"")
        .replace("dest = \"/missing#purpose\"", "dest = \"/docs\"");
    let input = safe
        .replace(
            "  view\n    main",
            "  action edit(value: string)\n    dest = value\n  view\n    main",
        )
        .replace(
            "        link href=linkTarget",
            "        input value=dest input=edit aria-label=\"Target\"\n        link href=linkTarget",
        );
    let stored = ACTION_FRAGMENT
        .replace(
            "  derive current",
            "  state target = \"/docs\"\n  derive current",
        )
        .replace(
            "    dest = \"/docs#purpose\"",
            "    dest = target\n    target = \"/docs#purpose\"",
        )
        .replace("dest = \"/missing#purpose\"", "dest = \"/docs\"");
    let output = tempfile::tempdir().unwrap();
    for (name, source, wrapper) in [
        ("safe", safe, false),
        ("input", input, true),
        ("stored", stored, true),
    ] {
        let site = output.path().join(name);
        publish_witness(&source, &site, false);
        let html = std::fs::read_to_string(site.join("index.html")).unwrap();
        assert_eq!(html.matches("function routeHref(").count(), 1, "{name}");
        assert_eq!(html.contains("function routeHrefBase("), wrapper, "{name}");
    }
}

#[test]
#[ignore = "driven by the Chromium pruning witnesses"]
fn action_fragment_publication() {
    let output = PathBuf::from(std::env::var_os("EXACT_SCRIPT_SCOPE_APPS").unwrap());
    for (mode, development) in [("release", false), ("development", true)] {
        publish_witness(ACTION_FRAGMENT, &output.join(mode), development);
    }
}

#[test]
fn a_reply_can_supply_a_fragment_to_a_slot() {
    let source = r#"routes nav
  home "/"
    docs "/docs"

shape Destination
  url: string

source locate() as shape Destination
  url "https://routes.example/locate"
  method "POST"

component App
  state dest = "/docs"
  mutation answer as shape Destination then accept
  action accept
    dest = match answer { case some(reply) => reply.url, case none => "/docs" }
  action request
    send answer = locate()
  action follow(url: string)
    nav = go(nav, url)
  view
    main navigationKey=`${top(nav).id}` navigate=follow
      link href=dest
        text "Guide"
      button press=request
        text "Update link"
"#;
    let output = tempfile::tempdir().unwrap();
    for (name, development) in [("release", false), ("development", true)] {
        let site = output.path().join(name);
        publish_witness(source, &site, development);
        let html = std::fs::read_to_string(site.join("index.html")).unwrap();
        assert!(html.contains("function routeHrefBase("), "{name}");
    }
}

#[test]
fn cold_slot_layout_includes_inputs_of_root_validation() {
    let source = SLOT_HANDOFF.replace(
        "  derive current",
        "  state divisor = 2\n  derive validation = 1 / (count + divisor)\n  derive current",
    );
    let output = tempfile::tempdir().unwrap();
    let site = output.path().join("site");
    publish_witness(&source, &site, false);
    let html = std::fs::read_to_string(site.join("index.html")).unwrap();
    assert!(
        html.contains("const read=()=>[s0,s1]"),
        "count and its validation input"
    );
    assert!(html.contains("Object.defineProperty(regionState.slots,2,{get:()=>s1});"));
}
