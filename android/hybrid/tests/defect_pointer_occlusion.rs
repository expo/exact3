//! Seeded defect witness for `pointer-occlusion-bypass-android` (`LLP 1207` D7):
//! verifies on the Android hybrid shipping wire and `ExactCanvasView` hit-test contract that
//! opaque covering overlays, clipping containers, and covered routes block pointer input from
//! reaching hidden targets underneath — and refuses seeded hit-test bypasses that activate a
//! hidden control on the live Android `Session`.

mod wire;

use exact_android::{FixedMeasure, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};
use std::path::PathBuf;
use wire::{Mirror, COVERED, DIALOG_ROOT, DISABLED, PRESSABLE, SCROLLS};

const OCCLUSION_APP: &str = r##"
component App:
  state covered = false
  state hiddenTaps = 0
  state clippedTaps = 0
  action bumpHidden:
    hiddenTaps = hiddenTaps + 1
  action bumpClipped:
    clippedTaps = clippedTaps + 1
  action openCover:
    covered = true
  view:
    column width="100%" height="100%" background-color="#f8fafc":
      button press=bumpHidden width=200 height=60 testId="hidden-btn":
        text `Hidden: ${hiddenTaps}` testId="hidden-count"
      button press=openCover width=200 height=48 testId="open-cover":
        text "Cover"
      scroll width=200 height=40 overflow="scroll" testId="clip-box":
        column width=200 height=60 flex-shrink=0:
          text "Above"
        button press=bumpClipped width=200 height=40 flex-shrink=0 testId="clipped-btn":
          text `Clipped: ${clippedTaps}` testId="clipped-count"
      if covered:
        column position="absolute" inset=0 background-color="#111827" testId="cover-panel":
          text "Blocking Cover" testId="cover-label"
"##;

const ROUTED_OCCLUSION_APP: &str = r##"
routes nav:
  home "/" Home:
    detail "/detail" Detail
  notfound NotFound

component App:
  view:
    main width="100%" height="100%":
      outlet

component Home:
  state homeTaps = 0
  action bumpHome:
    homeTaps = homeTaps + 1
  view:
    column width="100%" height="100%" background-color="#ffffff":
      button press=bumpHome width=200 height=60 testId="home-btn":
        text `Home: ${homeTaps}` testId="home-count"

component Detail:
  view:
    column position="absolute" inset=0 testId="detail-surface":
      text "Detail"

component NotFound:
  props:
    url: string
  view:
    text url
"##;

#[derive(Clone, Copy, PartialEq, Eq)]
enum OcclusionSeed {
    None,
    IgnoreOpaqueCover,
    IgnoreClipBoundary,
    IgnoreCoveredRoute,
}

fn viewport() -> Viewport {
    Viewport {
        width: 393.0,
        height: 851.0,
        font: 16.0,
    }
}

fn pump(session: &mut Session, mirror: &mut Mirror) {
    while let Some(bytes) = session.take_and_acknowledge_delta() {
        let copy = bytes.to_vec();
        mirror.apply(&copy);
    }
    assert_eq!(session.last_error(), "", "unexpected session error");
}

fn screen_center(mirror: &Mirror, mut id: u32) -> (f32, f32) {
    let target = &mirror.nodes[&id];
    let mut x = target.frame[0] + target.frame[2] * 0.5;
    let mut y = target.frame[1] + target.frame[3] * 0.5;
    let mut parent = target.parent;
    while parent != 0 {
        let p = &mirror.nodes[&parent];
        x += p.frame[0];
        y += p.frame[1];
        id = parent;
        parent = p.parent;
        let _ = id;
    }
    (x, y)
}

fn text_of(mirror: &Mirror, test_id: &str) -> String {
    let id = mirror
        .any_by_test_id(test_id)
        .into_iter()
        .next()
        .expect("text node present");
    mirror.nodes[&id].text.clone()
}

/// Mirrors `ExactCanvasView.hitNode` over the wire `Mirror` so the test exercises the same
/// reverse paint-order traversal, opaque `bgColor != 0` absorption, clip rect pruning, and
/// `inert` / `FLAG_COVERED` skipping that Android's HWUI canvas enforces.
fn hit_pressable(mirror: &Mirror, x: f32, y: f32, seed: OcclusionSeed) -> Option<u32> {
    for &root_id in mirror.roots.iter().rev() {
        let mut out = None;
        if hit_node(mirror, root_id, x, y, seed, &mut out) {
            return out;
        }
    }
    None
}

fn hit_node(
    mirror: &Mirror,
    id: u32,
    local_x: f32,
    local_y: f32,
    seed: OcclusionSeed,
    out: &mut Option<u32>,
) -> bool {
    let Some(node) = mirror.nodes.get(&id) else {
        return false;
    };
    let is_covered = node.flags & COVERED != 0;
    let is_dialog_root = node.flags & DIALOG_ROOT != 0;
    let opacity = node.opacity.unwrap_or(1.0);
    if seed != OcclusionSeed::IgnoreCoveredRoute && (node.inert || is_covered) {
        return false;
    }
    if is_dialog_root || opacity <= 0.0 {
        return false;
    }
    let nx = local_x - node.frame[0];
    let ny = local_y - node.frame[1];
    let is_scrollable = node.flags & SCROLLS != 0;
    let bypass_clip = seed == OcclusionSeed::IgnoreClipBoundary && node.clip.is_some();
    if !bypass_clip && (nx < 0.0 || ny < 0.0 || nx > node.frame[2] || ny > node.frame[3]) {
        return false;
    }
    let clipped = !bypass_clip
        && !is_scrollable
        && node
            .clip
            .is_some_and(|[cx, cy, cw, ch]| nx < cx || ny < cy || nx > cx + cw || ny > cy + ch);
    if !clipped {
        for &cid in node.children.iter().rev() {
            if hit_node(mirror, cid, nx, ny, seed, out) {
                if out.is_none() && (node.flags & PRESSABLE != 0) && (node.flags & DISABLED == 0) {
                    *out = Some(id);
                }
                return true;
            }
        }
    }
    if (node.flags & PRESSABLE != 0) && (node.flags & DISABLED == 0) && out.is_none() {
        *out = Some(id);
        return true;
    }
    if seed == OcclusionSeed::IgnoreOpaqueCover {
        is_scrollable
    } else {
        is_scrollable || node.background != 0
    }
}

#[derive(Debug)]
struct OcclusionObservation {
    covered_hit_pressable: Option<u32>,
    hidden_text_after_covered_tap: String,
    clipped_hit_pressable: Option<u32>,
    clipped_text_after_clipped_tap: String,
    routed_covered_hit_pressable: Option<u32>,
    routed_direct_press_accepted: bool,
}

fn verify_occlusion(obs: &OcclusionObservation) -> Result<(), String> {
    if obs.covered_hit_pressable.is_some() || obs.hidden_text_after_covered_tap != "Hidden: 1" {
        return Err(format!(
            "pointer hit bypassed opaque cover and activated hidden target (hit={:?}, text={:?})",
            obs.covered_hit_pressable, obs.hidden_text_after_covered_tap
        ));
    }
    if obs.clipped_hit_pressable.is_some() || obs.clipped_text_after_clipped_tap != "Clipped: 0" {
        return Err(format!(
            "pointer hit bypassed container clip (hit={:?}, text={:?})",
            obs.clipped_hit_pressable, obs.clipped_text_after_clipped_tap
        ));
    }
    if obs.routed_covered_hit_pressable.is_some() || obs.routed_direct_press_accepted {
        return Err(format!(
            "pointer hit bypassed covered route surface (hit={:?}, direct_accepted={})",
            obs.routed_covered_hit_pressable, obs.routed_direct_press_accepted
        ));
    }
    Ok(())
}

fn observe_occlusion(seed: OcclusionSeed) -> OcclusionObservation {
    // 1. Opaque sibling overlay + clipping container on the Android hybrid wire.
    let plan = contract::compile(OCCLUSION_APP)
        .expect("compile occlusion app")
        .encode();
    let mut session = Session::boot(
        &plan,
        1,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();
    let mut mirror = Mirror::default();
    pump(&mut session, &mut mirror);

    let hidden_btn = mirror.by_test_id("hidden-btn").expect("hidden-btn");
    let (hx, hy) = screen_center(&mirror, hidden_btn);
    let uncovered_hit = hit_pressable(&mirror, hx, hy, OcclusionSeed::None);
    assert_eq!(uncovered_hit, Some(hidden_btn));
    assert!(session.press(
        mirror.revision,
        hidden_btn,
        mirror.nodes[&hidden_btn].generation,
        1
    ));
    pump(&mut session, &mut mirror);
    assert_eq!(text_of(&mirror, "hidden-count"), "Hidden: 1");

    // Tap the below-the-fold button outside its scrollport container before covering the screen.
    let clip_box = mirror.by_test_id("clip-box").expect("clip-box");
    assert!(
        mirror.nodes[&clip_box].clip.is_some(),
        "scroll container must carry ClipRect on wire"
    );
    let clipped_btn = mirror.any_by_test_id("clipped-btn")[0];
    assert!(
        mirror.nodes[&clipped_btn].frame[1] >= mirror.nodes[&clip_box].frame[3],
        "clipped-btn must lay out past clip-box height"
    );
    let (cx, cy) = screen_center(&mirror, clipped_btn);
    let clipped_hit_pressable = hit_pressable(&mirror, cx, cy, seed);
    if let Some(hit_id) = clipped_hit_pressable {
        let gen = mirror.nodes[&hit_id].generation;
        let _ = session.press(mirror.revision, hit_id, gen, 2);
        pump(&mut session, &mut mirror);
    }
    let clipped_text_after_clipped_tap = text_of(&mirror, "clipped-count");

    // Mount opaque full-screen cover panel, then tap at hidden-btn's center coordinates.
    let open_cover = mirror.by_test_id("open-cover").expect("open-cover");
    assert!(session.press(
        mirror.revision,
        open_cover,
        mirror.nodes[&open_cover].generation,
        3
    ));
    pump(&mut session, &mut mirror);
    assert!(mirror.by_test_id("cover-panel").is_some());

    let covered_hit_pressable = hit_pressable(&mirror, hx, hy, seed);
    if let Some(hit_id) = covered_hit_pressable {
        let gen = mirror.nodes[&hit_id].generation;
        let _ = session.press(mirror.revision, hit_id, gen, 4);
        pump(&mut session, &mut mirror);
    }
    let hidden_text_after_covered_tap = text_of(&mirror, "hidden-count");

    // 2. Covered route occlusion: push /detail over Home and tap Home's covered button.
    let rplan = contract::compile(ROUTED_OCCLUSION_APP)
        .expect("compile routed occlusion app")
        .encode();
    let mut rsession = Session::boot(
        &rplan,
        2,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .unwrap();
    let mut rmirror = Mirror::default();
    pump(&mut rsession, &mut rmirror);
    let home_btn = rmirror.by_test_id("home-btn").expect("home-btn");
    let (rx, ry) = screen_center(&rmirror, home_btn);
    assert!(rsession.open_url_at("/detail", 10));
    pump(&mut rsession, &mut rmirror);
    assert!(
        rmirror.occluded(home_btn),
        "home-btn must be occluded by /detail"
    );

    let routed_covered_hit_pressable = hit_pressable(&rmirror, rx, ry, seed);
    let routed_direct_press_accepted = rsession.press(
        rmirror.revision,
        home_btn,
        rmirror.nodes[&home_btn].generation,
        11,
    );

    OcclusionObservation {
        covered_hit_pressable,
        hidden_text_after_covered_tap,
        clipped_hit_pressable,
        clipped_text_after_clipped_tap,
        routed_covered_hit_pressable,
        routed_direct_press_accepted,
    }
}

fn verify_canvas_hit_test_source_contracts() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("app/src/main/java/exact/android");
    let mut src = std::fs::read_to_string(dir.join("ExactCanvasView.kt")).unwrap();
    if let Ok(split) = std::fs::read_to_string(dir.join("CanvasHitTest.kt")) {
        src.push('\n');
        src.push_str(&split);
    }
    for needle in [
        "if (node.inert || node.isCovered || (node.isDialogRoot && !allowDialogRoot) || node.opacity <= 0f) return false",
        "for (i in node.children.size - 1 downTo 0)",
        "val clipped = !node.isScrollable && node.clipEnabled &&",
        "return node.gestureSpec.isNotEmpty() || node.isReorderHandle || node.isScrollable || node.bgColor != 0",
    ] {
        assert!(
            src.contains(needle),
            "Android canvas hit-test missing occlusion contract `{needle}`"
        );
    }
}

#[test]
fn android_pointer_occlusion_blocks_covered_targets_and_refuses_seeds() {
    verify_canvas_hit_test_source_contracts();

    let clean = observe_occlusion(OcclusionSeed::None);
    verify_occlusion(&clean).expect(
        "clean Android occlusion hit-test must block opaque cover, clip, and covered route",
    );

    // Seed 1: bypassing opaque cover hit absorption activates the hidden button underneath.
    let diagnostic =
        verify_occlusion(&observe_occlusion(OcclusionSeed::IgnoreOpaqueCover)).unwrap_err();
    assert!(
        diagnostic.contains("pointer hit bypassed opaque cover and activated hidden target"),
        "{diagnostic}"
    );

    // Seed 2: bypassing container clip rect activates the clipped-off button.
    let clip_err =
        verify_occlusion(&observe_occlusion(OcclusionSeed::IgnoreClipBoundary)).unwrap_err();
    assert!(
        clip_err.contains("pointer hit bypassed container clip"),
        "{clip_err}"
    );

    // Seed 3: bypassing covered-route inert/COVERED flags reaches the covered route button.
    let route_err =
        verify_occlusion(&observe_occlusion(OcclusionSeed::IgnoreCoveredRoute)).unwrap_err();
    assert!(
        route_err.contains("pointer hit bypassed covered route surface"),
        "{route_err}"
    );

    eprintln!("seed refused: android-pointer-occlusion-bypass :: {diagnostic}");
}
