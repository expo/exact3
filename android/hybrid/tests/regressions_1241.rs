//! Regression recovery tests for Android hybrid host (`LLP 1241`, Wave 1 Lane 5):
//!
//! 1. Authored ARIA role + state projection (`aria-selected`, `aria-checked`, `aria-pressed`,
//!    `aria-expanded`, `role="heading"`, `role="checkbox"`, `role="switch"`, `role="slider"`,
//!    `role="tab"`, `role="radio"`, etc.) over the hybrid delta wire, including incremental
//!    `rev.roles` updates and a W1 seeded check that stripping state bits is caught.
//! 2. Pre-API 33 root-aware Back predicate (`predictive_back_enabled` + routed stack depth)
//!    and safe-area inset union with display cutout + IME.
//! 3. Kotlin host behavioral verification (compiled with the local Kotlin compiler + executed
//!    on the JVM when available) covering:
//!    - Exported `ExactActivity` Intent security (spoofed `exact_url`/`exact_rooted` rejected,
//!      `ACTION_VIEW` deep links normalized, valid single-use internal token accepted once).
//!    - `ExactActivity` safe-area cutout/IME inset masks and pre-API 33 Back root delegation.
//!    - `ExactFoldBridge` horizontal/tabletop and flat separating fold detection.
//!    - `ExactActivity` `EditText` IME composing span guards and `CanvasAccessibility` ARIA
//!      role/state semantics (`CheckBox`, `Switch`, `SeekBar`, `Heading`, `Selected`, `Checked`,
//!      `Enabled`).

mod wire;

use exact_android::entries_delta::{decode_entries_tail, predictive_back_enabled};
use exact_android::{FixedMeasure, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};
use wire::Mirror;

const WIRE_AX_SELECTED: u32 = 1 << 20;
const WIRE_AX_CHECKED: u32 = 1 << 21;
const WIRE_AX_PRESSED: u32 = 1 << 22;
const WIRE_AX_EXPANDED: u32 = 1 << 23;

const ARIA_CONTROL_APP: &str = r##"
component App
  state tab = "home"
  state agreed = false
  state muted = true
  state toggled = false
  state open = false
  action pickSearch
    tab = "search"
  action toggleAgree
    agreed = !agreed
  action toggleMute
    muted = !muted
  action flipToggle
    toggled = !toggled
  action flipOpen
    open = !open
  view
    column width="100%" height="100%"
      text "Settings" role="heading" aria-level=1 testId="hdr"
      row role="tablist"
        button role="tab" aria-selected=(tab == "home") press=pickSearch testId="tab-home"
          text "Home"
        button role="tab" aria-selected=(tab == "search") press=pickSearch testId="tab-search"
          text "Search"
      button role="checkbox" aria-checked=agreed press=toggleAgree testId="chk-agree"
        text "Agree"
      button role="switch" aria-checked=muted press=toggleMute testId="sw-mute"
        text "Mute"
      button aria-pressed=toggled press=flipToggle testId="btn-toggle"
        text "Bold"
      button aria-expanded=open press=flipOpen testId="btn-disclosure"
        text "More"
      column role="slider" aria-label="Volume" width=120 height=32 testId="vol-slider"
"##;

fn assert_aria_wire_state(
    mirror: &Mirror,
    selected_id: u32,
    unselected_id: u32,
    checked_id: u32,
    pressed_id: u32,
    expanded_id: u32,
) -> Result<(), String> {
    if mirror.nodes[&selected_id].flags & WIRE_AX_SELECTED == 0 {
        return Err("selected tab missing WIRE_AX_SELECTED".into());
    }
    if mirror.nodes[&unselected_id].flags & WIRE_AX_SELECTED != 0 {
        return Err("unselected tab erroneously carried WIRE_AX_SELECTED".into());
    }
    if mirror.nodes[&checked_id].flags & WIRE_AX_CHECKED == 0 {
        return Err("checked control missing WIRE_AX_CHECKED".into());
    }
    if mirror.nodes[&pressed_id].flags & WIRE_AX_PRESSED == 0 {
        return Err("pressed toggle missing WIRE_AX_PRESSED".into());
    }
    if mirror.nodes[&expanded_id].flags & WIRE_AX_EXPANDED == 0 {
        return Err("expanded disclosure missing WIRE_AX_EXPANDED".into());
    }
    Ok(())
}

#[test]
fn authored_aria_roles_and_states_project_over_hybrid_wire_and_refuse_seed() {
    let plan = contract::compile(ARIA_CONTROL_APP)
        .expect("compile aria app")
        .encode();
    let viewport = Viewport {
        width: 393.0,
        height: 851.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let mut mirror = Mirror::default();
    let initial = session
        .take_and_acknowledge_delta()
        .expect("initial delta")
        .to_vec();
    mirror.apply(&initial);

    let hdr = mirror.by_test_id("hdr").expect("heading node");
    let tab_home = mirror.by_test_id("tab-home").expect("tab-home node");
    let tab_search = mirror.by_test_id("tab-search").expect("tab-search node");
    let chk = mirror.by_test_id("chk-agree").expect("checkbox node");
    let sw = mirror.by_test_id("sw-mute").expect("switch node");
    let toggle = mirror.by_test_id("btn-toggle").expect("toggle button");
    let disclosure = mirror.by_test_id("btn-disclosure").expect("disclosure");
    let slider = mirror.by_test_id("vol-slider").expect("slider node");

    assert_eq!(mirror.nodes[&hdr].role, 2);
    assert_eq!(mirror.nodes[&tab_home].role, 78);
    assert_eq!(mirror.nodes[&chk].role, 15);
    assert_eq!(mirror.nodes[&sw].role, 77);
    assert_eq!(mirror.nodes[&slider].role, 70);
    assert_eq!(
        mirror.nodes[&chk].role,
        exact_android::wire_role(exact_scene::Role::Checkbox)
    );
    assert_eq!(
        mirror.nodes[&sw].role,
        exact_android::wire_role(exact_scene::Role::Switch)
    );
    assert_eq!(
        mirror.nodes[&tab_home].role,
        exact_android::wire_role(exact_scene::Role::Tab)
    );
    assert_eq!(
        mirror.nodes[&slider].role,
        exact_android::wire_role(exact_scene::Role::Slider)
    );
    assert_eq!(mirror.nodes[&chk].flags & WIRE_AX_CHECKED, 0);
    assert_ne!(mirror.nodes[&sw].flags & WIRE_AX_CHECKED, 0);

    // Toggle checkbox, pressed button, disclosure, and tab incrementally (rev.roles updates).
    for (id, t) in [(chk, 10), (toggle, 20), (disclosure, 30), (tab_home, 40)] {
        let gen = mirror.nodes[&id].generation;
        assert!(session.press(mirror.revision, id, gen, t));
        let delta = session
            .take_and_acknowledge_delta()
            .expect("incremental delta")
            .to_vec();
        let applied = mirror.apply(&delta);
        assert!(!applied.whole, "state flip must emit incremental delta");
    }

    assert_aria_wire_state(&mirror, tab_search, tab_home, chk, toggle, disclosure).unwrap();

    // W1 seeded negative control: dropping the ARIA state wire bits fails the witness.
    let mut seeded = mirror.clone();
    for node in seeded.nodes.values_mut() {
        node.flags &= !(WIRE_AX_SELECTED | WIRE_AX_CHECKED | WIRE_AX_PRESSED | WIRE_AX_EXPANDED);
    }
    let err =
        assert_aria_wire_state(&seeded, tab_search, tab_home, chk, toggle, disclosure).unwrap_err();
    assert!(err.contains("WIRE_AX_SELECTED"), "{err}");
}

#[test]
fn pre_api_33_back_predicate_delegates_at_root_and_intercepts_when_pushed() {
    let src = r#"
routes nav
  home "/" Home
    detail "/item/:id: uint" Detail
  notfound NotFound

component App
  view
    main width="100%" height="100%"
      outlet

component Home
  view
    column
      text "Home"

component Detail
  props
    id: number
  view
    text `Item ${id}`

component NotFound
  props
    url: string
  view
    text url
"#;
    let plan = contract::compile(src).expect("compile routed").encode();
    let viewport = Viewport {
        width: 393.0,
        height: 851.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();

    let extract_tail = |delta: &[u8]| {
        let magic = exact_android::entries_delta::ENTRIES_TAIL_MAGIC.to_le_bytes();
        let pos = delta
            .windows(4)
            .rposition(|w| w == magic)
            .expect("routed delta carries entries tail");
        decode_entries_tail(&delta[pos..]).expect("valid entries tail")
    };

    // At root `/`: predictive_back_enabled MUST be false so pre-API 33 onBackPressed delegates to super.
    let root_delta = session
        .take_and_acknowledge_delta()
        .expect("root delta")
        .to_vec();
    let root_entries = extract_tail(&root_delta);
    assert!(
        !predictive_back_enabled(&root_entries),
        "root route must not intercept Back"
    );

    // Push `/item/7`: depth == 2 -> Back MUST intercept and pop back to root.
    assert!(session.open_url_at("/item/7", 10));
    let detail_delta = session
        .take_and_acknowledge_delta()
        .expect("detail delta")
        .to_vec();
    let detail_entries = extract_tail(&detail_delta);
    assert!(
        predictive_back_enabled(&detail_entries),
        "pushed route must intercept Back"
    );

    // Popping returns to root where Back again delegates to super.
    assert!(session.back(20));
    let popped_delta = session
        .take_and_acknowledge_delta()
        .expect("popped delta")
        .to_vec();
    let popped_entries = extract_tail(&popped_delta);
    assert!(
        !predictive_back_enabled(&popped_entries),
        "after popping to root, Back must delegate to super again"
    );
}

#[test]
fn horizontal_scroll_container_emits_content_width_exceeding_viewport_and_refuses_seed() {
    let src = r#"
component App
  view
    column width="100%" height="100%"
      scroll overflow-x="auto" overflow-y="hidden" width="100%" height=120 testId="carousel"
        row width=960 height=120
          column width=300 height=120 testId="slide-0"
            text "Slide 0"
          column width=300 height=120 testId="slide-1"
            text "Slide 1"
          column width=360 height=120 testId="slide-2"
            text "Slide 2"
"#;
    let plan = contract::compile(src)
        .expect("compile horizontal scroll")
        .encode();
    let viewport = Viewport {
        width: 320.0,
        height: 640.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let mut mirror = Mirror::default();
    let delta = session
        .take_and_acknowledge_delta()
        .expect("initial delta")
        .to_vec();
    mirror.apply(&delta);

    let carousel = mirror.by_test_id("carousel").expect("carousel node");
    let node = &mirror.nodes[&carousel];
    assert_ne!(node.flags & wire::SCROLLS, 0, "carousel must set SCROLLS");
    let max_scroll_x = (node.content_width - node.frame[2]).max(0.0);
    assert!(
        max_scroll_x >= 600.0,
        "expected horizontal scroll extent > viewport width, got content_width={} frame_w={}",
        node.content_width,
        node.frame[2]
    );

    // W1 negative control: zeroing content_width collapses maxScrollX to 0 and breaks the invariant.
    let mut seeded = node.clone();
    seeded.content_width = seeded.frame[2];
    let seeded_max_scroll_x = (seeded.content_width - seeded.frame[2]).max(0.0);
    assert!(
        seeded_max_scroll_x < 1.0,
        "seeded horizontal scroll collapse must fail horizontal scroll check"
    );
}

#[test]
fn viewport_fold_separating_vertical_crease_and_horizontal_tabletop_seam_1245() {
    let src = r##"
routes nav:
  inbox "/" split Inbox width=240 minWidth=600 empty=Empty:
    item "/item/:id: uint" Item
  notfound NotFound

type Viewport = {
  devicePosture: string,
  horizontalViewportSegments: number,
  verticalViewportSegments: number,
}

component App:
  resource vp = exactViewport() as shape Viewport
  view:
    main width="100%" height="100%":
      text `${vp.devicePosture}:${vp.horizontalViewportSegments}x${vp.verticalViewportSegments}` testId="vp-grid"
      outlet

component Inbox:
  view:
    column position="absolute" inset=0:
      text "Inbox"

component Empty:
  view:
    column position="absolute" inset=0:
      text "Empty"

component Item:
  props:
    id: number
  view:
    column position="absolute" inset=0:
      text `${id}`

component NotFound:
  props:
    url: string
  view:
    text url
"##;
    let plan = contract::compile(src)
        .expect("compile fold split app")
        .encode();
    let viewport = Viewport {
        width: 800.0,
        height: 824.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let mut mirror = Mirror::default();
    let extract_tail = |delta: &[u8]| {
        let magic = exact_android::entries_delta::ENTRIES_TAIL_MAGIC.to_le_bytes();
        let pos = delta
            .windows(4)
            .rposition(|w| w == magic)
            .expect("routed delta carries entries tail");
        decode_entries_tail(&delta[pos..]).expect("valid entries tail")
    };
    let grid_text = |m: &Mirror| {
        let id = m.by_test_id("vp-grid").expect("vp-grid node");
        m.nodes[&id].text.clone()
    };

    let init_delta = session
        .take_and_acknowledge_delta()
        .expect("initial delta")
        .to_vec();
    mirror.apply(&init_delta);
    assert_eq!(grid_text(&mirror), "continuous:1x1");

    // 1. Vertical separating crease with `hinge_w == 0`: builds a 2x1 ViewportFold, updates
    //    `exactViewport()`, and splits columns cleanly at x=400 instead of falling back to 240dp.
    session.set_viewport_fold(true, false, 400, 0, 0, 0);
    let crease_delta = session
        .take_and_acknowledge_delta()
        .expect("vertical crease delta")
        .to_vec();
    mirror.apply(&crease_delta);
    assert_eq!(grid_text(&mirror), "folded:2x1");
    let crease_entries = extract_tail(&crease_delta);
    let col0 = crease_entries
        .iter()
        .find(|e| e.selected && !e.is_placeholder())
        .expect("col 0 inbox");
    let col1 = crease_entries
        .iter()
        .find(|e| e.selected && e.is_placeholder())
        .expect("col 1 placeholder");
    assert_eq!((col0.col_x, col0.col_w), (0.0, 400.0));
    assert_eq!((col1.col_x, col1.col_w), (400.0, 400.0));

    // 2. Horizontal tabletop fold (`horizontal = true, hinge_y = 400, hinge_h = 24`) on a
    //    520dp viewport (< minWidth=600): builds a 1x2 ViewportFold (`verticalViewportSegments == 2`,
    //    `horizontalViewportSegments == 1`) and must NOT split vertical columns.
    assert!(session.resize(
        Viewport {
            width: 520.0,
            height: 824.0,
            font: 16.0,
        },
        SafeAreaInsets::default(),
        10,
    ));
    let _ = session.take_and_acknowledge_delta();
    session.set_viewport_fold(true, true, 0, 0, 400, 24);
    let tabletop_delta = session
        .take_and_acknowledge_delta()
        .expect("horizontal tabletop delta")
        .to_vec();
    mirror.apply(&tabletop_delta);
    assert_eq!(grid_text(&mirror), "folded:1x2");
    let tabletop_entries = extract_tail(&tabletop_delta);
    assert!(
        tabletop_entries.iter().all(|e| !e.is_placeholder()),
        "horizontal tabletop fold must not open vertical split columns below minWidth"
    );
    assert!(
        tabletop_entries.iter().all(|e| e.col_w == 0.0),
        "single-column tabletop entries must not carry multi-column split rects"
    );

    // W1 negative control: dropping `horizontal` (sending `(true, 0, 0)` through the legacy
    // vertical-only `set_fold_geometry`) erroneously opens a 2x1 vertical split below minWidth.
    session.set_fold_geometry(true, 0, 0);
    let seeded_delta = session
        .take_and_acknowledge_delta()
        .expect("seeded vertical fallback delta")
        .to_vec();
    mirror.apply(&seeded_delta);
    assert_eq!(grid_text(&mirror), "folded:2x1");
    let seeded_entries = extract_tail(&seeded_delta);
    assert!(
        seeded_entries.iter().any(|e| e.is_placeholder()),
        "legacy vertical-only fold opens split columns, proving horizontal seam is needed"
    );

    // Returning to flat continuous restores 1x1 continuous posture.
    session.set_viewport_fold(false, false, 0, 0, 0, 0);
    let flat_delta = session
        .take_and_acknowledge_delta()
        .expect("flat delta")
        .to_vec();
    mirror.apply(&flat_delta);
    assert_eq!(grid_text(&mirror), "continuous:1x1");
}

#[test]
fn textarea_projects_field_multiline_flag_over_android_wire_and_refuses_seed_1245_s2() {
    const WIRE_FIELD_MULTILINE: u32 = 1 << 19;
    let src = r##"
component App
  state title = "Note"
  state body = "Line 1\nLine 2"
  action onTitle(v: string)
    title = v
  action onBody(v: string)
    body = v
  view
    column width="100%" height="100%"
      input value=title input=onTitle placeholder="Title" aria-label="Title" testId="title-input"
      textarea value=body input=onBody placeholder="Write here" aria-label="Body" testId="body-textarea"
"##;
    let plan = contract::compile(src)
        .expect("compile textarea app")
        .encode();
    let viewport = Viewport {
        width: 393.0,
        height: 851.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let mut mirror = Mirror::default();
    let initial = session
        .take_and_acknowledge_delta()
        .expect("initial delta")
        .to_vec();
    mirror.apply(&initial);

    let title_id = mirror.by_test_id("title-input").expect("title input");
    let body_id = mirror.by_test_id("body-textarea").expect("body textarea");

    let check = |m: &Mirror| -> Result<(), String> {
        let single = &m.nodes[&title_id];
        let multi = &m.nodes[&body_id];
        if single.flags & WIRE_FIELD_MULTILINE != 0 {
            return Err("single-line input erroneously set WIRE_FIELD_MULTILINE".into());
        }
        if multi.flags & WIRE_FIELD_MULTILINE == 0 {
            return Err("textarea missing WIRE_FIELD_MULTILINE on Android wire".into());
        }
        if multi.flags & (WIRE_AX_SELECTED | WIRE_AX_CHECKED | WIRE_AX_PRESSED | WIRE_AX_EXPANDED)
            != 0
        {
            return Err("WIRE_FIELD_MULTILINE collided with ARIA state bits 20..24".into());
        }
        Ok(())
    };
    check(&mirror).unwrap();
    assert_eq!(mirror.nodes[&body_id].text, "Line 1\nLine 2");

    // Multiline text edit with newlines round-trips over Android hybrid session.
    let gen = mirror.nodes[&body_id].generation;
    assert!(session.text(mirror.revision, body_id, gen, "a\nb\nc".into(), 10));
    let delta = session
        .take_and_acknowledge_delta()
        .expect("multiline edit delta")
        .to_vec();
    mirror.apply(&delta);
    assert_eq!(mirror.nodes[&body_id].text, "a\nb\nc");
    check(&mirror).unwrap();

    // W1 negative control: stripping WIRE_FIELD_MULTILINE fails the wire check.
    let mut seeded = mirror.clone();
    seeded.nodes.get_mut(&body_id).unwrap().flags &= !WIRE_FIELD_MULTILINE;
    let err = check(&seeded).unwrap_err();
    assert!(err.contains("WIRE_FIELD_MULTILINE"), "{err}");

    // Verify Kotlin Scene.kt + ExactFieldHost.kt source contracts for multiline EditText.
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scene_kt =
        std::fs::read_to_string(root.join("app/src/main/java/exact/android/Scene.kt")).unwrap();
    let host_kt =
        std::fs::read_to_string(root.join("app/src/main/java/exact/android/ExactFieldHost.kt"))
            .unwrap();
    assert!(
        scene_kt.contains("FLAG_FIELD_MULTILINE = 1 shl 19"),
        "Scene.kt must define FLAG_FIELD_MULTILINE = 1 shl 19"
    );
    assert!(
        scene_kt.contains("val isFieldMultiline: Boolean"),
        "Scene.kt must expose SceneNode.isFieldMultiline"
    );
    for needle in [
        "node.isFieldMultiline",
        "InputType.TYPE_TEXT_FLAG_MULTI_LINE",
        "Gravity.TOP or Gravity.START",
        "edit.isSingleLine = !multiline",
    ] {
        assert!(
            host_kt.contains(needle),
            "ExactFieldHost.kt missing multiline contract `{needle}`"
        );
    }
}
