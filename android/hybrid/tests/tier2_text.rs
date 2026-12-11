//! Hostless W1 verification for Android Tier-2 text lifecycle, incremental face-table
//! deltas, newly mounted `MASK_ALL` coverage, unmount cleanup, `createInApp` multi-window
//! boot, `invalidate_tier2_env`, and Tier-1 zero-EXGL guarantees (`LLP 1236.000` D4).

use exact_android::{FixedMeasure, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};

const EXGL_TAIL_MAGIC: [u8; 4] = 0x4C47_5845u32.to_le_bytes();

fn find_glyph_tail(delta: &[u8]) -> Option<usize> {
    delta.windows(4).rposition(|w| w == EXGL_TAIL_MAGIC)
}

#[cfg(all(feature = "tier2-text", exact_tier2_text))]
#[derive(Debug, Default)]
struct ParsedGlyphTail {
    faces: Vec<(u32, String)>,
    updates: Vec<(u32, String)>,
    removed: Vec<u32>,
}

#[cfg(all(feature = "tier2-text", exact_tier2_text))]
fn parse_glyph_tail(delta: &[u8]) -> Option<ParsedGlyphTail> {
    let pos = find_glyph_tail(delta)?;
    let mut at = pos + 4;
    let read_u32 = |at: &mut usize| -> u32 {
        let v = u32::from_le_bytes(delta[*at..*at + 4].try_into().unwrap());
        *at += 4;
        v
    };
    let read_str = |at: &mut usize| -> String {
        let len = read_u32(at) as usize;
        let s = std::str::from_utf8(&delta[*at..*at + len])
            .unwrap()
            .to_owned();
        *at += len;
        s
    };
    let mut out = ParsedGlyphTail::default();
    let face_count = read_u32(&mut at);
    for _ in 0..face_count {
        let idx = read_u32(&mut at);
        let key = read_str(&mut at);
        out.faces.push((idx, key));
    }
    let update_count = read_u32(&mut at);
    for _ in 0..update_count {
        let id = read_u32(&mut at);
        let wire = read_str(&mut at);
        out.updates.push((id, wire));
    }
    let removed_count = read_u32(&mut at);
    for _ in 0..removed_count {
        out.removed.push(read_u32(&mut at));
    }
    assert_eq!(at, delta.len(), "EXGL tail must end cleanly at buffer EOF");
    Some(out)
}

/// Plain Tier-1 session emits ZERO EXGL bytes (verified both in plain Tier-1 builds and
/// when booting a plain session without Tier-2 installed).
#[test]
fn tier1_session_emits_zero_exgl_tail_bytes() {
    let plan = contract::compile("component App\n  view\n    text \"Hello Tier-1\"\n")
        .expect("compile")
        .encode();
    let mut session = Session::boot(
        &plan,
        1,
        Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .expect("boot tier1");
    let delta = session.take_and_acknowledge_delta().expect("initial delta");
    assert!(
        find_glyph_tail(&delta).is_none(),
        "plain Tier-1 build must emit 0 EXGL tail bytes"
    );
}

#[cfg(all(feature = "tier2-text", exact_tier2_text))]
mod tier2_tests {
    use super::*;
    use exact_android::window::AndroidApp;
    use exact_text_android::{AndroidShaperBridge, HostGlyph, HostShapeRequest, HostShapedRun};
    use std::path::Path;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    #[derive(Clone)]
    struct CountingBridge {
        shapes: Arc<AtomicUsize>,
        advance_scale_x100: Arc<AtomicUsize>,
    }

    impl Default for CountingBridge {
        fn default() -> Self {
            Self {
                shapes: Arc::new(AtomicUsize::new(0)),
                advance_scale_x100: Arc::new(AtomicUsize::new(100)),
            }
        }
    }

    impl AndroidShaperBridge for CountingBridge {
        fn shape_run(&mut self, req: &HostShapeRequest<'_>) -> HostShapedRun {
            self.shapes.fetch_add(1, Ordering::SeqCst);
            let env_scale = self.advance_scale_x100.load(Ordering::SeqCst) as f32 / 100.0;
            let utf16: Vec<u16> = req.context.encode_utf16().collect();
            let end = (req.target_utf16_start + req.target_utf16_len).min(utf16.len());
            let mut glyphs = Vec::with_capacity(end.saturating_sub(req.target_utf16_start));
            let mut total = 0.0f32;
            let scale = (if req.weight >= 600 { 0.62 } else { 0.55 }) * env_scale;
            let resolved_face = if req.weight >= 600 {
                "/system/fonts/Roboto-Regular.ttf#0?'wght' 700".to_owned()
            } else {
                req.face_key.to_owned()
            };
            for (i, &u) in utf16[req.target_utf16_start..end].iter().enumerate() {
                let adv = if u == b' ' as u16 {
                    req.size * 0.3
                } else {
                    req.size * scale
                };
                glyphs.push(HostGlyph {
                    id: u32::from(u),
                    face_key: resolved_face.clone(),
                    advance: adv,
                    x_offset: 0.0,
                    y_offset: 0.0,
                    utf16_index: (req.target_utf16_start + i) as u32,
                });
                total += adv;
            }
            HostShapedRun {
                total_advance: total,
                glyphs,
            }
        }

        fn font_metrics(
            &mut self,
            _face_key: &str,
            size: f32,
            _weight: u16,
        ) -> exact_layout::FontMetrics {
            exact_layout::FontMetrics {
                ascent: size * 0.82,
                descent: size * 0.22,
                line_gap: 0.0,
                x_height: size * 0.5,
                alphabetic_baseline: 0.0,
                ideographic_baseline: -(size * 0.22),
                hanging_baseline: size * 0.82,
            }
        }

        fn word_boundaries(&mut self, _text: &str, _lang_tag: &str) -> Option<Vec<usize>> {
            None
        }

        fn provider_version(&self) -> String {
            "mock-android-tier2".to_owned()
        }
    }

    #[test]
    fn tier2_apps_incremental_faces_whole_reset_and_env_invalidation() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/tier2-text/app.contract");
        let plan = contract::compile_path(&path)
            .expect("compile tier2-text")
            .encode();
        let bridge = CountingBridge::default();
        let shapes = bridge.shapes.clone();
        let advance_scale = bridge.advance_scale_x100.clone();
        let mut session = Session::boot_tier2_with_bridge(
            &plan,
            1,
            Viewport {
                width: 390.0,
                height: 844.0,
                font: 16.0,
            },
            SafeAreaInsets::default(),
            FixedMeasure,
            bridge,
        )
        .expect("boot tier2-text");

        // Frame 1 (whole): emits faces and EXGL v3 updates.
        let delta1 = session
            .take_and_acknowledge_delta()
            .expect("frame 1")
            .to_vec();
        let tail1 = parse_glyph_tail(&delta1).expect("frame 1 EXGL tail");
        assert!(
            tail1.faces.len() >= 2,
            "frame 1 must send interned faces, got {:?}",
            tail1.faces
        );
        assert!(
            tail1.faces.iter().any(|(_, k)| k.contains("?'wght' 700")),
            "variable font axis key must propagate into face table"
        );
        assert!(!tail1.updates.is_empty());

        // Frame 2 (incremental resize): faces already sent -> 0 face entries resent!
        // Steady resize reuses PreparedCore caches (zero full re-shaping across the ~200+
        // runs; only paragraphs whose width-dependent line-wrap triggers balance probes may
        // touch a handful of boundary shapes).
        let shapes_before_resize = shapes.load(Ordering::SeqCst);
        assert!(session.resize(
            Viewport {
                width: 320.0,
                height: 844.0,
                font: 16.0,
            },
            SafeAreaInsets::default(),
            10,
        ));
        let delta2 = session
            .take_and_acknowledge_delta()
            .expect("frame 2 resize")
            .to_vec();
        let tail2 = parse_glyph_tail(&delta2).expect("frame 2 EXGL tail");
        assert!(
            tail2.faces.is_empty(),
            "steady incremental resize must send 0 face entries, got {:?}",
            tail2.faces
        );
        assert!(
            !tail2.updates.is_empty(),
            "resize must emit updated glyph lines"
        );
        let resize_shapes = shapes.load(Ordering::SeqCst) - shapes_before_resize;
        assert!(
            resize_shapes * 10 < shapes_before_resize,
            "resize without env invalidation must reuse shaped caches (got {resize_shapes} vs initial {shapes_before_resize})"
        );

        // Theme toggle triggers `whole` delta -> face table resets and re-sends all faces.
        assert!(session.set_dark(true));
        let delta_whole = session
            .take_and_acknowledge_delta()
            .expect("whole dark refresh")
            .to_vec();
        let tail_whole = parse_glyph_tail(&delta_whole).expect("whole EXGL tail");
        assert_eq!(
            tail_whole.faces.len(),
            tail1.faces.len(),
            "whole delta must reset and re-send the full face table"
        );

        // Env invalidation clears caches, bumps EnvRevision, and immediately re-shapes &
        // publishes a delta even WITHOUT any viewport resize (e.g. pure locale/fontScale change)!
        advance_scale.store(120, Ordering::SeqCst);
        let shapes_before_env = shapes.load(Ordering::SeqCst);
        assert_eq!(session.invalidate_tier2_env(), 1);
        let env_shapes = shapes.load(Ordering::SeqCst) - shapes_before_env;
        assert!(
            env_shapes >= shapes_before_resize / 2,
            "invalidate_tier2_env must trigger immediate full re-shaping even at unchanged viewport (got {env_shapes} vs initial {shapes_before_resize})"
        );
        // Taking delta directly after invalidate_tier2_env with NO viewport resize MUST
        // publish updated EXGL glyph lines carrying the new glyph advances!
        let delta_env = session
            .take_and_acknowledge_delta()
            .expect("invalidate_tier2_env must publish updated delta at unchanged viewport")
            .to_vec();
        let tail_env = parse_glyph_tail(&delta_env).expect("post-invalidation EXGL tail");
        assert!(
            !tail_env.updates.is_empty(),
            "post-invalidation EXGL tail must carry updated glyph lines"
        );
        // Subsequent resize at a different width continues to work cleanly and reuse caches.
        let shapes_before_resize2 = shapes.load(Ordering::SeqCst);
        assert!(session.resize(
            Viewport {
                width: 340.0,
                height: 844.0,
                font: 16.0,
            },
            SafeAreaInsets::default(),
            20,
        ));
        let delta_resize2 = session
            .take_and_acknowledge_delta()
            .expect("post-invalidation resize delta")
            .to_vec();
        let tail_resize2 =
            parse_glyph_tail(&delta_resize2).expect("post-invalidation resize EXGL tail");
        assert!(!tail_resize2.updates.is_empty());
        let resize2_shapes = shapes.load(Ordering::SeqCst) - shapes_before_resize2;
        assert!(
            resize2_shapes * 10 < shapes_before_resize,
            "resize after env invalidation must reuse freshly shaped caches (got {resize2_shapes} vs initial {shapes_before_resize})"
        );
    }

    #[test]
    fn tier2_grid_calc_env_mount_unmount_and_multi_window_create_in_app() {
        let src = r#"
component App
  state showExtra = false
  action toggle
    showExtra = !showExtra
  view
    view display="grid" grid-template-columns="120px 1fr" padding-bottom="calc(12px + env(safe-area-inset-bottom))" width="100%"
      view width="min(100px, 50vw)" height=40
        button press=toggle testId="toggle-btn"
          text "Toggle"
      column
        text "Balanced grid headline that wraps cleanly across widths." text-wrap="balance" testId="headline"
        if showExtra
          text "Dynamically mounted Tier-2 paragraph" font-weight=700 testId="extra-text"
"#;
        let plan = contract::compile(src)
            .expect("compile grid+env+branch")
            .encode();

        // Boot through `Session::new_in_app_tier2_with_bridge` (the exact lifecycle path
        // `Native.createInApp` uses, installing Tier-2 BEFORE `engine.open`).
        let app = AndroidApp::from_bytes(&plan).expect("AndroidApp");
        let bridge = CountingBridge::default();
        let mut session = Session::new_in_app_tier2_with_bridge(
            &app,
            1,
            true,
            false,
            "/",
            None,
            Viewport {
                width: 360.0,
                height: 700.0,
                font: 16.0,
            },
            SafeAreaInsets {
                top: 0.0,
                right: 0.0,
                bottom: 24.0,
                left: 0.0,
            },
            FixedMeasure,
            || {},
            bridge,
        )
        .expect("new_in_app_tier2_with_bridge");

        let delta1 = session
            .take_and_acknowledge_delta()
            .expect("initial in-app delta")
            .to_vec();
        let tail1 = parse_glyph_tail(&delta1).expect("in-app initial EXGL tail");
        assert!(
            !tail1.updates.is_empty(),
            "new_in_app Tier-2 session must emit EXGL glyph lines on frame 1"
        );
        // Find the button node to toggle mounting/unmounting `extra-text`.
        let rev1 = session.snapshot().header.revision;
        let btn = session
            .snapshot()
            .all_reading_order()
            .into_iter()
            .find(|&id| {
                session
                    .snapshot()
                    .item(id)
                    .is_some_and(|i| i.node.flags & exact_scene::flag::PRESSABLE != 0)
            })
            .expect("toggle button");
        let gen = session.snapshot().item(btn).unwrap().node.generation;

        // Press to mount `extra-text` (incremental delta with newly mounted MASK_ALL node).
        assert!(session.press(rev1, btn, gen, 10));
        let delta_mount = session
            .take_and_acknowledge_delta()
            .expect("mount delta")
            .to_vec();
        let tail_mount = parse_glyph_tail(&delta_mount).expect("mount EXGL tail");
        assert!(
            tail_mount
                .updates
                .iter()
                .any(|(_, w)| w.starts_with("RVhH")),
            "newly mounted Tier-2 text node must receive EXGL glyph lines"
        );
        let extra_id = tail_mount
            .updates
            .iter()
            .find(|(id, _)| {
                session
                    .snapshot()
                    .row::<exact_scene::Text>(*id)
                    .is_some_and(|(_, s)| s == "Dynamically mounted Tier-2 paragraph")
            })
            .expect("extra-text node in mount updates")
            .0;

        // Press again to unmount `extra-text`: the node is removed in the delta's
        // `removedIds` list (which drives `SceneState` -> `tier2.removeNode(id)`),
        // snapshot drops its `GlyphLines` row, and when no faces/glyph-lines changed
        // the incremental delta emits 0 EXGL tail bytes (or an explicit removal entry
        // if a GlyphLines removal row was emitted).
        let rev2 = session.snapshot().header.revision;
        assert!(session.press(rev2, btn, gen, 20));
        let delta_unmount = session
            .take_and_acknowledge_delta()
            .expect("unmount delta")
            .to_vec();
        assert!(
            session.snapshot().item(extra_id).is_none()
                && session
                    .snapshot()
                    .row::<exact_scene::GlyphLines>(extra_id)
                    .is_none(),
            "unmounted Tier-2 node {extra_id} must be gone from snapshot"
        );
        // Verify `extra_id` is in the binary delta's `removedIds` header so Kotlin's
        // `SceneState` calls `tier2.removeNode(extra_id)`!
        let root_count = u32::from_le_bytes(delta_unmount[13..17].try_into().unwrap()) as usize;
        let rem_at = 17 + root_count * 4;
        let rem_count =
            u32::from_le_bytes(delta_unmount[rem_at..rem_at + 4].try_into().unwrap()) as usize;
        let removed_ids: Vec<u32> = (0..rem_count)
            .map(|i| {
                let off = rem_at + 4 + i * 4;
                u32::from_le_bytes(delta_unmount[off..off + 4].try_into().unwrap())
            })
            .collect();
        assert!(
            removed_ids.contains(&extra_id),
            "unmounted Tier-2 node {extra_id} must be in delta removedIds, got {removed_ids:?}"
        );
        if let Some(tail_unmount) = parse_glyph_tail(&delta_unmount) {
            assert!(
                tail_unmount.faces.is_empty(),
                "unmount must send 0 face entries"
            );
            assert!(
                !tail_unmount.updates.iter().any(|(id, _)| *id == extra_id),
                "unmounted node must not appear in EXGL updates"
            );
        }
    }

    #[test]
    fn empty_wire_glyph_lines_update_emits_removal_instead_of_leaving_stale_glyphs() {
        let src = r#"
component App
  state body = "Initial shaped text"
  action clearBody
    body = ""
  view
    column width=300
      button press=clearBody testId="clear-btn"
        text "Clear"
      text body text-wrap="balance" testId="dyn-text"
"#;
        let plan = contract::compile(src).expect("compile").encode();
        let bridge = CountingBridge::default();
        let mut session = Session::boot_tier2_with_bridge(
            &plan,
            9,
            Viewport {
                width: 300.0,
                height: 600.0,
                font: 16.0,
            },
            SafeAreaInsets::default(),
            FixedMeasure,
            bridge,
        )
        .expect("boot tier2");
        let delta1 = session
            .take_and_acknowledge_delta()
            .expect("frame 1")
            .to_vec();
        let tail1 = parse_glyph_tail(&delta1).expect("frame 1 EXGL tail");
        let text_id = tail1
            .updates
            .iter()
            .find(|(id, _)| {
                session
                    .snapshot()
                    .row::<exact_scene::Text>(*id)
                    .is_some_and(|(_, s)| s == "Initial shaped text")
            })
            .expect("initial shaped text row")
            .0;

        let rev1 = session.snapshot().header.revision;
        let btn = session
            .snapshot()
            .all_reading_order()
            .into_iter()
            .find(|&id| {
                session
                    .snapshot()
                    .item(id)
                    .is_some_and(|i| i.node.flags & exact_scene::flag::PRESSABLE != 0)
            })
            .expect("clear button");
        let gen = session.snapshot().item(btn).unwrap().node.generation;

        assert!(session.press(rev1, btn, gen, 10));
        let delta2 = session
            .take_and_acknowledge_delta()
            .expect("clear delta")
            .to_vec();
        let tail2 = parse_glyph_tail(&delta2).expect("clearing text must emit EXGL removal tail");
        assert!(
            tail2.removed.contains(&text_id),
            "empty-wire glyph_lines update must emit {text_id} in EXGL removed list, got {tail2:?}"
        );
        assert!(
            !tail2.updates.iter().any(|(id, _)| *id == text_id),
            "empty-wire glyph_lines update must not appear in EXGL updates"
        );
    }

    #[test]
    fn tier2_shaper_is_session_scoped_and_tails_fail_closed_contracts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let shaper_kt =
            std::fs::read_to_string(root.join("app/src/main/java/exact/android/Tier2Shaper.kt"))
                .unwrap();
        let host_kt = std::fs::read_to_string(
            root.join("app/src/main/java/exact/android/tier2/Tier2Host.kt"),
        )
        .unwrap();
        let scene_kt =
            std::fs::read_to_string(root.join("app/src/main/java/exact/android/Scene.kt")).unwrap();
        let fonts_kt = std::fs::read_to_string(
            root.join("app/src/main/java/exact/android/fonts/ExactFontRegistry.kt"),
        )
        .unwrap();
        let text_jni = std::fs::read_to_string(root.join("../../text/android/src/jni.rs")).unwrap();

        // P12: Tier2Shaper must be an instantiable session-scoped class, never a mutable global singleton.
        assert!(
            !shaper_kt.contains("object Tier2Shaper"),
            "Tier2Shaper must be a session-scoped class, not a process-wide singleton object (P12)"
        );
        assert!(shaper_kt
            .contains("class Tier2Shaper(private val fontRegistry: ExactFontRegistry? = null)"));
        assert!(host_kt.contains("fun createShaper(): Any = Tier2Shaper(fontRegistry)"));
        assert!(text_jni.contains("FN_CALL_OBJECT_METHOD_A"));

        // Fail-closed tail decoding in Scene.kt (ENTR) and Tier2Host.kt (EXGL).
        assert!(
            scene_kt.contains("truncated ENTR entries tail"),
            "Scene.kt must fail closed on truncated ENTR tails"
        );
        assert!(
            !scene_kt.contains("if (buf.remaining() < 36) break"),
            "Scene.kt must not silently break on truncated ENTR tails"
        );
        assert!(
            host_kt.contains("truncated EXGL"),
            "Tier2Host.kt must fail closed on truncated EXGL tails"
        );

        // Font stack priority alignment: resolveStackAssetPath stops at generics like resolveStackTypeface.
        assert!(
            fonts_kt.contains("internal fun resolveStackAssetPath("),
            "ExactFontRegistry.kt must align API 31 font stack resolution priority with resolveStackTypeface"
        );
    }
}
