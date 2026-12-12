use super::*;
#[cfg(all(exact_native, exact_scene_admission))]
use crate::delta::{
    MASK_CHILDREN, MASK_CLIP, MASK_GEOM, MASK_META_STR, MASK_PAINT, MASK_SCROLL, MASK_TEXT_STR,
    MASK_TEXT_STYLE,
};
use exact_scene::flag;
#[cfg(all(exact_native, exact_scene_admission))]
use exact_scene::Material;

fn find_scroll(snap: &Snapshot, id: u32) -> Option<u32> {
    let item = snap.item(id)?;
    if item.node.flags & flag::SCROLLS != 0 {
        return Some(id);
    }
    for &c in &item.children {
        if let Some(found) = find_scroll(snap, c) {
            return Some(found);
        }
    }
    None
}

#[test]
fn seeded_dropped_quiet_interval_is_detected() {
    let src = r##"
type Row = {
  id: string,
  title: string,
}

source fetchRows() -> Row[200]:
  url "http://127.0.0.1:8787/rows"

component App:
  resource rows = fetchRows() as shape Row[200] else empty()
  view:
    column width="100%" height="100%":
      list virtualized=true flex=1 min-height=0 width="100%" estimated-item-height=48:
        for row in rows key=row.id:
          column width="100%" height=48:
            text row.title
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let _ = session.take_and_acknowledge_delta();
    let reqs = session.take_http_requests();
    let rows: Vec<String> = (1..=100)
        .map(|i| format!(r#"{{"id":"r-{i}","title":"Item #{i}"}}"#))
        .collect();
    let body = format!("[{}]", rows.join(",")).into_bytes();
    assert!(session.complete_http(
        reqs[0].id,
        200,
        vec![("content-type".into(), "application/json".into())],
        body,
        10,
    ));
    let _ = session.take_and_acknowledge_delta();
    let list_id = session
        .roots()
        .iter()
        .copied()
        .find_map(|root| find_scroll(session.snapshot(), root))
        .expect("list node");
    assert!(session.scroll(list_id, 1.0, 15));
    let _ = session.take_and_acknowledge_delta();
    assert!(session.quiet_interval(list_id).is_some());
    session.seed_drop_quiet_interval = true;
    assert!(session.quiet_interval(list_id).is_none());
}

#[test]
fn dark_mode_switches_light_dark_paint_and_refuses_seeded_ignore() {
    let src = r##"
component App
  view
    column width="100%" height="100%" background-color="Canvas"
      text "Theme" color="CanvasText"
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let light_delta = session
        .take_and_acknowledge_delta()
        .expect("initial light delta")
        .to_vec();
    assert_eq!(light_delta[12], 1);
    assert!(session.set_dark(true), "dark toggle registers change");
    let dark_delta = session
        .take_and_acknowledge_delta()
        .expect("dark theme refresh delta")
        .to_vec();
    assert_eq!(dark_delta[12], 1, "theme flip emits whole refresh delta");
    assert_ne!(
        light_delta, dark_delta,
        "dark theme encodes distinct palette colors"
    );
    assert!(!session.set_dark(true), "same scheme is a no-op");
    assert!(session.take_and_acknowledge_delta().is_none());

    session.seed_ignore_dark = true;
    assert!(
        !session.set_dark(false),
        "seeded dark ignore suppresses theme toggle"
    );
}

#[cfg(all(exact_native, exact_scene_admission))]
#[test]
fn colour_scope_overrides_host_scheme_for_material_paint_and_text_and_refuses_seed() {
    let src = r##"
component App
  state scheme = "dark"
  action toggle
    scheme = scheme == "dark" ? "normal" : "dark"
  view
    column width="100%" height="100%" color-scheme=scheme
      box backgroundMaterial="glass" width=120 height=44
        text "GlassLabel" color="CanvasText"
      button press=toggle width=120 height=44
        text "Toggle"
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let scoped_delta = session
        .take_and_acknowledge_delta()
        .expect("initial dark-scoped delta on light host")
        .to_vec();

    // Find glass box and text node.
    let glass_id = session
        .snapshot()
        .all_reading_order()
        .into_iter()
        .find(|&id| session.snapshot().row::<Material>(id).is_some())
        .expect("material node");
    assert!(
        material::effective_dark(session.snapshot(), glass_id, false, false),
        "color-scheme=\"dark\" ancestor resolves effective_dark=true on light host"
    );
    assert!(
        !material::effective_dark(session.snapshot(), glass_id, false, true),
        "seeded ignore falls back to host_dark=false"
    );

    // Re-encoding with seed_ignore_colour_scope produces distinct light-mode bytes.
    session.seed_ignore_colour_scope = true;
    session.encode_whole_from_snapshot(
        session.snapshot().header.revision,
        session.snapshot().header.generation,
    );
    assert_ne!(
        scoped_delta, session.delta_buf,
        "ignoring ColourScope changes encoded material/text colours"
    );
    session.seed_ignore_colour_scope = false;

    // Removing the ColourScope row dynamically (`color-scheme="normal"`) reverts descendants to host Light.
    let btn_id = session
        .snapshot()
        .all_reading_order()
        .into_iter()
        .find(|&id| {
            session
                .snapshot()
                .item(id)
                .is_some_and(|i| i.node.flags & flag::PRESSABLE != 0)
        })
        .expect("button node");
    let btn_gen = session.snapshot().item(btn_id).unwrap().node.generation;
    assert!(session.press(session.snapshot().header.revision, btn_id, btn_gen, 10));
    let removed_delta = session
        .take_and_acknowledge_delta()
        .expect("delta after removing ColourScope")
        .to_vec();
    assert!(
        !material::effective_dark(session.snapshot(), glass_id, false, false),
        "removing ColourScope reverts effective_dark to host Light"
    );
    assert_eq!(removed_delta[12], 0, "removal emits incremental delta");
    // Decode node entries from removed_delta and assert glass_id carries light fallback paint.
    let mut at = 8 + 4 + 1;
    let u32_at = |b: &[u8], i: &mut usize| -> u32 {
        let v = u32::from_le_bytes(b[*i..*i + 4].try_into().unwrap());
        *i += 4;
        v
    };
    let skip_ids = |b: &[u8], i: &mut usize| {
        let n = u32_at(b, i) as usize;
        *i += n * 4;
    };
    let skip_str = |b: &[u8], i: &mut usize| {
        let n = u32_at(b, i) as usize;
        *i += n;
    };
    skip_ids(&removed_delta, &mut at); // roots
    skip_ids(&removed_delta, &mut at); // removed
    skip_ids(&removed_delta, &mut at); // renewed
    let count = u32_at(&removed_delta, &mut at) as usize;
    let mut glass_bg_after = None;
    for _ in 0..count {
        let id = u32_at(&removed_delta, &mut at);
        let mask = removed_delta[at];
        at += 1;
        if mask & MASK_GEOM != 0 {
            at += 4 + 1 + 1 + 4 + 4 + 16 + 1;
        }
        if mask & MASK_PAINT != 0 {
            let bg = u32_at(&removed_delta, &mut at);
            if id == glass_id {
                glass_bg_after = Some(bg);
            }
            at += 16 + 16 + 16;
        }
        if mask & MASK_TEXT_STYLE != 0 {
            at += 4 + 4 + 2 + 4 + 1 + 1 + 4 + 1 + 2;
        }
        if mask & MASK_CLIP != 0 {
            at += 1 + 16;
        }
        if mask & MASK_SCROLL != 0 {
            at += 16;
        }
        if mask & MASK_CHILDREN != 0 {
            skip_ids(&removed_delta, &mut at);
        }
        if mask & MASK_TEXT_STR != 0 {
            skip_str(&removed_delta, &mut at);
        }
        if mask & MASK_META_STR != 0 {
            skip_str(&removed_delta, &mut at);
            skip_str(&removed_delta, &mut at);
            skip_str(&removed_delta, &mut at);
            skip_str(&removed_delta, &mut at);
            let has_hints = removed_delta[at];
            at += 1;
            if has_hints != 0 {
                at += 8;
            }
        }
    }
    let glass = exact_core_plan::vocab::material("glass").expect("glass vocab");
    let glass_light_argb = crate::delta::rgba_to_argb(u32::from_be_bytes(glass.light));
    assert_eq!(
        glass_bg_after,
        Some(glass_light_argb),
        "removing ColourScope must repaint descendant glass node with light fallback paint"
    );
}

#[test]
fn incremental_delta_omits_unchanged_fields_and_seeded_full_is_larger() {
    let src = r##"
component App
  state count = 0
  action inc
    count = count + 1
  view
    column width="100%" height="100%" background-color="Canvas"
      button press=inc testId="inc-btn"
        text `Count: ${count}` color="CanvasText" testId="count-label"
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let _ = session.take_and_acknowledge_delta().expect("initial whole");
    fn find_pressable(snap: &Snapshot, id: u32) -> Option<(u32, u32)> {
        let item = snap.item(id)?;
        if item.node.flags & flag::PRESSABLE != 0 {
            return Some((id, item.node.generation));
        }
        item.children.iter().find_map(|&c| find_pressable(snap, c))
    }
    let btn = session
        .roots()
        .iter()
        .copied()
        .find_map(|root| find_pressable(session.snapshot(), root))
        .expect("pressable button");
    let rev = session.snapshot().header.revision;
    let identifiers = session.test_id_cursor;
    assert!(session.press(rev, btn.0, btn.1, 10));
    let compact = session
        .take_and_acknowledge_delta()
        .expect("compact delta")
        .to_vec();
    assert_eq!(compact[12], 0, "incremental delta");
    assert_eq!(
        session.test_id_cursor, identifiers,
        "a delta that writes no identifier reads none"
    );

    session.seed_force_full_delta = true;
    let rev2 = session.snapshot().header.revision;
    assert!(session.press(rev2, btn.0, btn.1, 20));
    let full = session
        .take_and_acknowledge_delta()
        .expect("seeded full delta")
        .to_vec();
    assert_ne!(session.test_id_cursor, identifiers);
    assert!(
        compact.len() < full.len(),
        "compact bitmask delta ({}) must be smaller than seeded full delta ({})",
        compact.len(),
        full.len()
    );
}

#[cfg(exact_native)]
#[test]
fn gesture_table_projects_into_hybrid_delta() {
    let src = r##"
component App
  view
    column width="100%" height="100%"
      column width=200 height=80 gesture="swipe(both, knee=64, commit=110)"
        text "Swipe me"
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let delta = session
        .take_and_acknowledge_delta()
        .expect("initial delta")
        .to_vec();
    let needle = b"swipe(both, knee=64, commit=110)";
    assert!(
        delta.windows(needle.len()).any(|w| w == needle),
        "expected encoded delta to carry Table::Gesture spec"
    );
}

#[cfg(all(exact_native, exact_canvas_images))]
#[test]
fn plant_life_contract_hud_surface_record_and_post_message_round_trip() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let plan = contract::compile_path(&manifest_dir.join("../../apps/plant-life/app.contract"))
        .expect("compile plant-life")
        .encode();
    let viewport = Viewport {
        width: 412.0,
        height: 915.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let _ = session
        .take_and_acknowledge_delta()
        .expect("initial plant-life delta");

    // Seeded check: an unknown surface target must not emit HUD state changes.
    let _ = session.set_surface_record("other", r#"{"coins":999}"#);
    assert!(
        session.take_and_acknowledge_delta().is_none(),
        "unknown surface target must emit no HUD delta"
    );
    assert!(session.take_surface_message().is_none());

    // Push a live HUD JSON snapshot for exactSurface("world") and confirm coins text updates.
    let hud_json = r#"{"coins":77,"heldName":"Tulip","heldCount":3,"water":2,"waterMax":3,"food":1,"foodMax":3,"bag":0,"bagValue":0,"timeLabel":"04:15","sky":"Clear","lookName":"Art pass","overview":false,"closeup":false,"note":"","promptTitle":"Plant Tulip","promptHint":"Tap Act","actLabel":"Act (E)","actReady":true,"waterLabel":"Water (R)","feedLabel":"Feed (F)","harvestLabel":"Harvest All","harvestReady":false,"shop":[],"bagItems":[],"market":[],"garden":[],"restockS":45}"#;
    assert!(session.set_surface_record("world", hud_json));
    let delta = session
        .take_and_acknowledge_delta()
        .expect("delta after surface record")
        .to_vec();
    assert!(
        delta.windows(b"77c".len()).any(|w| w == b"77c"),
        "expected updated HUD delta to carry 77c from surface record"
    );

    // Press the Overview button (testId="btn-overview") and confirm postMessage("overview", "world").
    let overview_id = session
        .test_ids
        .iter()
        .find_map(|(&id, name)| (name == "btn-overview").then_some(id))
        .expect("btn-overview testId");
    let gen = session
        .snapshot()
        .item(overview_id)
        .unwrap()
        .node
        .generation;
    let rev = session.snapshot().header.revision;
    assert!(session.press(rev, overview_id, gen, 50));
    let msg = session
        .take_surface_message()
        .expect("surface message emitted by btn-overview");
    assert_eq!(msg, ("world".to_string(), "overview".to_string()));
    assert!(session.take_surface_message().is_none());
}

#[cfg(all(feature = "tier2-text", exact_tier2_text))]
#[test]
fn tier2_android_session_emits_exgl_v3_tail_and_invalidates_env() {
    use exact_text_android::{AndroidShaperBridge, HostGlyph, HostShapeRequest, HostShapedRun};

    struct MockBridge;
    impl AndroidShaperBridge for MockBridge {
        fn shape_run(&mut self, req: &HostShapeRequest<'_>) -> HostShapedRun {
            let utf16: Vec<u16> = req.context.encode_utf16().collect();
            let end = (req.target_utf16_start + req.target_utf16_len).min(utf16.len());
            let mut glyphs = Vec::with_capacity(end.saturating_sub(req.target_utf16_start));
            let mut total = 0.0f32;
            let scale = if req.weight >= 600 { 0.62 } else { 0.55 };
            for (i, &u) in utf16[req.target_utf16_start..end].iter().enumerate() {
                let adv = if u == b' ' as u16 {
                    req.size * 0.3
                } else {
                    req.size * scale
                };
                glyphs.push(HostGlyph {
                    id: u32::from(u),
                    face_key: req.face_key.to_owned(),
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
            "mock-android-test".to_owned()
        }
    }

    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/tier2-text/app.contract");
    let plan = contract::compile_path(&path)
        .expect("compile tier2-text")
        .encode();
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
        MockBridge,
    )
    .expect("boot tier2 android session");
    let delta = session
        .take_and_acknowledge_delta()
        .expect("initial tier2 delta")
        .to_vec();
    let magic = crate::tier2_text::GLYPH_TAIL_MAGIC.to_le_bytes();
    let pos = delta
        .windows(4)
        .rposition(|w| w == magic)
        .expect("delta must carry EXGL glyph-lines tail");
    let face_count = u32::from_le_bytes(delta[pos + 4..pos + 8].try_into().unwrap());
    assert!(
        face_count >= 2,
        "expected system + bold/serif/mono faces, got {face_count}"
    );
    assert!(
        delta[pos..].windows(4).any(|w| w == b"RVhH"),
        "expected base64 EXGL payload in Android Tier-2 delta tail"
    );
    // Decode every EXGL v3 payload from the tail and verify the multi-run paragraph.
    let mut at = pos + 8;
    for _ in 0..face_count {
        at += 4;
        let len = u32::from_le_bytes(delta[at..at + 4].try_into().unwrap()) as usize;
        at += 4 + len;
    }
    let glyph_count = u32::from_le_bytes(delta[at..at + 4].try_into().unwrap());
    at += 4;
    let mut found_multirun = None;
    let decode_b64 = |input: &[u8]| -> Vec<u8> {
        let val = |b: u8| -> u8 {
            match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => 0,
            }
        };
        let mut out = Vec::new();
        for c in input.chunks(4) {
            let a = val(c[0]);
            let b = val(c[1]);
            out.push((a << 2) | (b >> 4));
            if c.len() > 2 && c[2] != b'=' {
                let d = val(c[2]);
                out.push((b << 4) | (d >> 2));
                if c.len() > 3 && c[3] != b'=' {
                    let e = val(c[3]);
                    out.push((d << 6) | e);
                }
            }
        }
        out
    };
    for _ in 0..glyph_count {
        let _node = u32::from_le_bytes(delta[at..at + 4].try_into().unwrap());
        let len = u32::from_le_bytes(delta[at + 4..at + 8].try_into().unwrap()) as usize;
        at += 8;
        let raw = decode_b64(&delta[at..at + len]);
        at += len;
        if raw.len() >= 16 && &raw[0..4] == b"EXGL" {
            let tlen = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
            let src = std::str::from_utf8(&raw[16..16 + tlen]).unwrap_or("");
            if src.contains("Inline runs:") {
                let mut cur = 16 + tlen;
                let lcount = u32::from_le_bytes(raw[8..12].try_into().unwrap());
                let mut runs_info = Vec::new();
                for li in 0..lcount {
                    cur += 20;
                    let rcount = u32::from_le_bytes(raw[cur..cur + 4].try_into().unwrap());
                    cur += 4;
                    for _ in 0..rcount {
                        let face = u32::from_le_bytes(raw[cur..cur + 4].try_into().unwrap());
                        let color = u32::from_le_bytes(raw[cur + 8..cur + 12].try_into().unwrap());
                        let deco = raw[cur + 12];
                        let gc = u32::from_le_bytes(raw[cur + 13..cur + 17].try_into().unwrap());
                        cur += 17;
                        let mut first_src = u32::MAX;
                        let mut last_src = 0u32;
                        for _ in 0..gc {
                            let s0 =
                                u32::from_le_bytes(raw[cur + 14..cur + 18].try_into().unwrap());
                            let s1 =
                                u32::from_le_bytes(raw[cur + 18..cur + 22].try_into().unwrap());
                            first_src = first_src.min(s0);
                            last_src = last_src.max(s1);
                            cur += 22;
                        }
                        let snippet = src
                            .get(first_src as usize..last_src as usize)
                            .unwrap_or("?");
                        runs_info.push((li, face, color, deco, gc, snippet.to_owned()));
                    }
                }
                found_multirun = Some((src.to_owned(), lcount, runs_info));
            }
        }
    }
    let (src, _lcount, runs_info) = found_multirun.expect("multi-run paragraph EXGL must exist");
    assert_eq!(
        src,
        "Inline runs: bold, serif italic, monospace, underlined, and struck in one paragraph."
    );
    assert!(
        runs_info
            .iter()
            .any(|(_, face, _, _, _, s)| *face != 0 && s == "bold"),
        "expected distinct bold face on strong 'bold' run, got {runs_info:?}"
    );
    assert!(
        runs_info
            .iter()
            .any(|(_, face, _, _, _, s)| *face != 0 && s == "serif italic"),
        "expected serif-italic face on em 'serif italic' run, got {runs_info:?}"
    );
    assert!(
        runs_info
            .iter()
            .any(|(_, face, color, _, _, s)| *face != 0 && *color != 0 && s == "monospace"),
        "expected monospace face + color on 'monospace' run, got {runs_info:?}"
    );
    assert!(
        runs_info
            .iter()
            .any(|(_, _, color, deco, _, s)| *color != 0 && *deco == 1 && s == "underlined"),
        "expected blue underline on 'underlined' run, got {runs_info:?}"
    );
    assert!(
        runs_info
            .iter()
            .any(|(_, _, color, deco, _, s)| *color != 0 && *deco == 2 && s == "struck"),
        "expected gray line-through on 'struck' run, got {runs_info:?}"
    );
    assert!(
        runs_info
            .iter()
            .any(|(_, _, _, _, _, s)| s.contains("paragraph")),
        "expected trailing 'in one paragraph.' glyphs, got {runs_info:?}"
    );
    assert_eq!(session.invalidate_tier2_env(), 1);
    assert_eq!(session.invalidate_tier2_env(), 2);
}
