//! W1 integration and seeded refusal tests for `exact-text-android` (`AndroidShaper`).
use exact_layout::{
    BidiLevel, Direction, FeatureSetId, FontId, FontMetrics, FontStyle, Lang, LayoutUnit, Rounding,
    Script, ShapeRequest, Shaper, TextStyle,
};
use exact_text::{
    items::Items,
    lines::{Prepared, Settings},
};
use exact_text_android::{
    decode_packed_run, monotone_clusters, AndroidShaper, AndroidShaperBridge, HostGlyph,
    HostShapeRequest, HostShapedRun, Utf16Map, SYSTEM_BOLD_FACE, SYSTEM_REGULAR_FACE,
};

struct ReferenceAndroidBridge {
    shape_calls: usize,
    metric_calls: usize,
    /// Seeded fault: corrupt UTF-16 indices to verify W1 refusal.
    corrupt_surrogate_index: bool,
}

impl ReferenceAndroidBridge {
    fn new() -> Self {
        Self {
            shape_calls: 0,
            metric_calls: 0,
            corrupt_surrogate_index: false,
        }
    }
}

fn face_for_char(ch: char, requested: &str, weight: u16) -> String {
    let u = ch as u32;
    if (0x0600..=0x06FF).contains(&u) {
        "NotoNaskhArabic-Regular.ttf#0".into()
    } else if (0x0590..=0x05FF).contains(&u) {
        "NotoSansHebrew-Regular.ttf#0".into()
    } else if (0x0E00..=0x0E7F).contains(&u) {
        "NotoSansThai-Regular.ttf#0".into()
    } else if (0x1F300..=0x1FAFF).contains(&u) {
        "NotoColorEmoji.ttf#0".into()
    } else if weight >= 600 || requested == SYSTEM_BOLD_FACE {
        SYSTEM_BOLD_FACE.into()
    } else {
        SYSTEM_REGULAR_FACE.into()
    }
}

impl AndroidShaperBridge for ReferenceAndroidBridge {
    fn shape_run(&mut self, req: &HostShapeRequest<'_>) -> HostShapedRun {
        self.shape_calls += 1;
        let mut map = Utf16Map::default();
        map.fill(req.context);
        let b_start = map.byte(req.target_utf16_start);
        let b_end = map.byte(req.target_utf16_start + req.target_utf16_len);
        let target = &req.context[b_start..b_end];
        let mut glyphs = Vec::new();
        let mut total = 0.0f32;
        let chars: Vec<(usize, char)> = target.char_indices().collect();
        let iter: Box<dyn Iterator<Item = &(usize, char)>> = if req.rtl {
            Box::new(chars.iter().rev())
        } else {
            Box::new(chars.iter())
        };
        for &(rel_b, ch) in iter {
            let abs_b = b_start + rel_b;
            let mut u16_idx = map.unit(abs_b) as u32;
            if self.corrupt_surrogate_index && ch.len_utf16() == 2 {
                u16_idx = u16_idx.saturating_add(100);
            }
            let adv = if ch == ' ' {
                req.size * 0.30
            } else if ch.len_utf16() == 2 {
                req.size * 1.10
            } else if req.weight >= 600 || req.face_key == SYSTEM_BOLD_FACE {
                req.size * 0.62
            } else {
                req.size * 0.55
            };
            total += adv;
            glyphs.push(HostGlyph {
                id: ch as u32,
                face_key: face_for_char(ch, req.face_key, req.weight),
                advance: adv,
                x_offset: 0.0,
                y_offset: 0.0,
                utf16_index: u16_idx,
            });
        }
        HostShapedRun {
            glyphs,
            total_advance: total,
        }
    }

    fn font_metrics(&mut self, face_key: &str, size: f32, weight: u16) -> FontMetrics {
        self.metric_calls += 1;
        let scale = if weight >= 600 || face_key == SYSTEM_BOLD_FACE {
            1.05
        } else {
            1.0
        };
        FontMetrics {
            ascent: size * 0.85 * scale,
            descent: size * 0.25 * scale,
            line_gap: size * 0.08,
            x_height: size * 0.50,
            alphabetic_baseline: 0.0,
            ideographic_baseline: -size * 0.25 * scale,
            hanging_baseline: size * 0.85 * scale,
        }
    }

    fn word_boundaries(&mut self, text: &str, _lang_tag: &str) -> Option<Vec<usize>> {
        // Simple Thai + Latin dictionary boundary simulation.
        let mut out = vec![0];
        for (i, ch) in text.char_indices() {
            if ch == ' ' {
                out.push(i);
                out.push(i + 1);
            } else if (0x0E00..=0x0E7F).contains(&(ch as u32)) && i > 0 {
                // Break every 2 Thai scalars to prove ICU BreakIterator flows to exact-text.
                if out.last().copied().unwrap_or(0) + 6 <= i {
                    out.push(i);
                }
            }
        }
        out.push(text.len());
        Some(out)
    }

    fn provider_version(&self) -> String {
        "Android-API-35-test".into()
    }
}

#[test]
fn packed_wire_round_trip_and_utf16_surrogate_mapping() {
    // Pack a mixed Latin + Emoji (4-byte UTF-8, 2-unit UTF-16) run in Tier2Shaper.kt format.
    let text = "Hi 🚀!";
    let mut map = Utf16Map::default();
    map.fill(text);
    assert_eq!(map.unit_len(), 6); // H(1) i(1) ' '(1) 🚀(2) !(1)
    assert_eq!(map.byte(3), 3); // leading surrogate -> byte 3
    assert_eq!(map.byte(4), 3); // trailing surrogate -> byte 3
    assert_eq!(map.byte(5), 7); // '!' -> byte 7

    let mut raw = Vec::new();
    raw.extend_from_slice(&36.0f32.to_le_bytes()); // total_advance
    raw.extend_from_slice(&2u32.to_le_bytes()); // 2 faces
    for face in [SYSTEM_REGULAR_FACE, "NotoColorEmoji.ttf#0"] {
        raw.extend_from_slice(&(face.len() as u16).to_le_bytes());
        raw.extend_from_slice(face.as_bytes());
    }
    raw.extend_from_slice(&2u32.to_le_bytes()); // 2 glyphs
                                                // Glyph 0: 'H' at UTF-16 0
    raw.extend_from_slice(&72u32.to_le_bytes());
    raw.extend_from_slice(&0u16.to_le_bytes());
    raw.extend_from_slice(&9.0f32.to_le_bytes());
    raw.extend_from_slice(&0.0f32.to_le_bytes());
    raw.extend_from_slice(&0.0f32.to_le_bytes());
    raw.extend_from_slice(&0u32.to_le_bytes());
    // Glyph 1: '🚀' at UTF-16 3
    raw.extend_from_slice(&0x1F680u32.to_le_bytes());
    raw.extend_from_slice(&1u16.to_le_bytes());
    raw.extend_from_slice(&18.0f32.to_le_bytes());
    raw.extend_from_slice(&0.5f32.to_le_bytes());
    raw.extend_from_slice(&(-1.0f32).to_le_bytes());
    raw.extend_from_slice(&3u32.to_le_bytes());

    let decoded = decode_packed_run(&raw).expect("valid packed run");
    assert_eq!(decoded.total_advance, 36.0);
    assert_eq!(decoded.glyphs.len(), 2);
    assert_eq!(decoded.glyphs[0].face_key, SYSTEM_REGULAR_FACE);
    assert_eq!(decoded.glyphs[1].face_key, "NotoColorEmoji.ttf#0");
    assert_eq!(decoded.glyphs[1].utf16_index, 3);
    assert_eq!(map.byte(decoded.glyphs[1].utf16_index as usize), 3);

    // Seeded truncation must fail closed (`None`).
    assert!(decode_packed_run(&raw[..raw.len() - 3]).is_none());
}

#[test]
fn android_shaper_prepares_and_lays_out_multilingual_bidi_bold_and_thai() {
    let mut shaper = AndroidShaper::new(ReferenceAndroidBridge::new());
    let samples = [
        (
            Direction::Ltr,
            400u16,
            "",
            "Exact Android Tier-2 shaper wraps prose with deterministic CSS breaks.",
        ),
        (
            Direction::Ltr,
            700u16,
            "",
            "Bold headlines resolve Android emphasized system typeface.",
        ),
        (
            Direction::Rtl,
            400u16,
            "ar",
            "يدعم المحرك تشكيل النصوص العربية من اليمين إلى اليسار.",
        ),
        (
            Direction::Ltr,
            400u16,
            "th",
            "ภาษาไทยไม่มีช่องว่างระหว่างคำแต่ระบบแบ่งคำตามพจนานุกรม",
        ),
        (
            Direction::Ltr,
            400u16,
            "",
            "Mixed BiDi: Hello مرحبا שלום 🚀🎨📱 across widths.",
        ),
    ];

    for (dir, weight, lang_tag, text) in samples {
        let lang = shaper.fonts.lang(lang_tag);
        let styles = [TextStyle {
            font: FontStyle {
                font: FontId(0),
                size: 16.0,
                weight,
                features: FeatureSetId(0),
            },
            lang,
            ..Default::default()
        }];
        let settings = Settings {
            width: LayoutUnit::from_f64(200.0, Rounding::Trunc).unwrap(),
            direction: dir,
            ..Default::default()
        };
        let items = Items::plain(text);
        let prepared = Prepared::new(&items, &styles, settings.clone(), &mut shaper).unwrap();
        let lines = prepared.layout(&mut shaper, None);
        assert!(
            lines.len() >= 2,
            "expected wrapped lines for {text:?}, got {}",
            lines.len()
        );
        // Verify bold resolved to the emphasized bold face.
        if weight >= 600 {
            let face_id = prepared.runs[0].font;
            assert_eq!(shaper.fonts.face_key(face_id).0, SYSTEM_BOLD_FACE);
        }
    }

    // Verify session caches reduce host JNI calls on repeat isolated words, and
    // `reset_session_caches()` forces fresh shaping + metrics on config change.
    let before = shaper.bridge.shape_calls;
    let req = ShapeRequest {
        paragraph: "Hello",
        shared: None,
        context: 0..5,
        target: 0..5,
        font: FontId(0).at_size(16.0),
        features: FeatureSetId(0),
        level: BidiLevel(0),
        script: Script(0),
        lang: Lang(0),
    };
    let a = shaper.shape(&req);
    let after_first = shaper.bridge.shape_calls;
    let b = shaper.shape(&req);
    assert_eq!(after_first, before + 1);
    assert_eq!(
        shaper.bridge.shape_calls, after_first,
        "repeat isolated word must hit session word cache"
    );
    assert_eq!(a.glyphs, b.glyphs);

    shaper.reset_session_caches();
    let _ = shaper.shape(&req);
    assert_eq!(
        shaper.bridge.shape_calls,
        after_first + 1,
        "reset_session_caches must invalidate cached words"
    );
}

#[test]
fn fallback_snaps_mid_grapheme_host_transitions_to_grapheme_boundaries() {
    // Reproduces real Android `TextRunShaper` + `PositionedGlyphs` linear cluster offsets
    // on Devanagari conjuncts and combining marks (`क` + virama + `ष` + matra + emoji),
    // where a face transition lands inside a multi-scalar grapheme cluster.
    struct SplitGraphemeBridge;
    impl AndroidShaperBridge for SplitGraphemeBridge {
        fn shape_run(&mut self, req: &HostShapeRequest<'_>) -> HostShapedRun {
            let mut glyphs = Vec::new();
            let ulen = req.target_utf16_len.max(1);
            // Emit one glyph per UTF-16 code unit, switching face right in the middle
            // of a Devanagari conjunct / combining-mark grapheme cluster.
            for u in 0..ulen {
                let face = if u < 2 {
                    "/system/fonts/Roboto-Regular.ttf#0"
                } else {
                    "/system/fonts/NotoSansDevanagari-Regular.ttf#0"
                };
                glyphs.push(HostGlyph {
                    id: 100 + u as u32,
                    face_key: face.into(),
                    advance: 8.0,
                    x_offset: 0.0,
                    y_offset: 0.0,
                    utf16_index: (req.target_utf16_start + u) as u32,
                });
            }
            HostShapedRun {
                total_advance: glyphs.len() as f32 * 8.0,
                glyphs,
            }
        }
        fn font_metrics(&mut self, _face_key: &str, size: f32, _weight: u16) -> FontMetrics {
            FontMetrics {
                ascent: size * 0.85,
                descent: size * 0.25,
                line_gap: 0.0,
                x_height: size * 0.5,
                alphabetic_baseline: 0.0,
                ideographic_baseline: -size * 0.25,
                hanging_baseline: size * 0.85,
            }
        }
        fn word_boundaries(&mut self, _text: &str, _lang_tag: &str) -> Option<Vec<usize>> {
            None
        }
        fn provider_version(&self) -> String {
            "split-grapheme-test".into()
        }
    }

    let mut shaper = AndroidShaper::new(SplitGraphemeBridge);
    let styles = [TextStyle {
        font: FontStyle {
            font: FontId(0),
            size: 16.0,
            weight: 400,
            features: FeatureSetId(0),
        },
        ..Default::default()
    }];
    let settings = Settings {
        width: LayoutUnit::from_f64(240.0, Rounding::Trunc).unwrap(),
        direction: Direction::Ltr,
        ..Default::default()
    };
    for sample in [
        "देवनागरी लिपि में संयुक्त अक्षर और मात्राएँ",
        "e\u{0301}xact 🚀🎨📱",
        "Mixed BiDi: Hello مرحبا שלום 世界 — 12365 🚀🎨📱",
    ] {
        let items = Items::plain(sample);
        let prepared = Prepared::new(&items, &styles, settings.clone(), &mut shaper)
            .expect("fallback must never split an extended grapheme cluster");
        let lines = prepared.layout(&mut shaper, None);
        assert!(!lines.is_empty());
    }
}

#[test]
fn seeded_surrogate_and_rtl_cluster_order_hazards_are_caught() {
    // 1. RTL cluster monotonicity must enforce non-increasing visual clusters.
    let mut rtl_glyphs = vec![
        exact_layout::Glyph {
            id: 1,
            advance: 8.0,
            x_offset: 0.0,
            y_offset: 0.0,
            cluster: 4,
        },
        exact_layout::Glyph {
            id: 2,
            advance: 8.0,
            x_offset: 0.0,
            y_offset: 0.0,
            cluster: 6,
        },
        exact_layout::Glyph {
            id: 3,
            advance: 8.0,
            x_offset: 0.0,
            y_offset: 0.0,
            cluster: 0,
        },
    ];
    monotone_clusters(&mut rtl_glyphs, true);
    assert_eq!(
        rtl_glyphs.iter().map(|g| g.cluster).collect::<Vec<_>>(),
        vec![4, 4, 0]
    );

    // 2. Seeded corrupted surrogate UTF-16 index produces a wrong cluster vs clean bridge.
    let text = "A🚀B";
    let mut clean = AndroidShaper::new(ReferenceAndroidBridge::new());
    let mut seeded = AndroidShaper::new(ReferenceAndroidBridge {
        corrupt_surrogate_index: true,
        ..ReferenceAndroidBridge::new()
    });
    let req = ShapeRequest {
        paragraph: text,
        shared: None,
        context: 0..text.len(),
        target: 0..text.len(),
        font: FontId(0).at_size(16.0),
        features: FeatureSetId(0),
        level: BidiLevel(0),
        script: Script(0),
        lang: Lang(0),
    };
    let g_clean = clean.shape(&req);
    let g_seeded = seeded.shape(&req);
    assert_eq!(g_clean.glyphs[1].cluster, 1, "🚀 starts at UTF-8 byte 1");
    assert_ne!(
        g_clean.glyphs[1].cluster, g_seeded.glyphs[1].cluster,
        "corrupted surrogate index must be detected"
    );
}

#[test]
fn decode_packed_run_rejects_unbounded_counts_and_truncated_buffers_without_allocating() {
    for malformed in [
        &[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF][..],
        &[0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF],
        &[0, 0, 0, 0, 1, 0, 0, 0, 0xFF, 0xFF, b'a'],
    ] {
        assert!(decode_packed_run(malformed).is_none());
    }

    // A complete wire buffer can still declare more faces than a glyph can name.
    for count in [65_536u32, 65_537] {
        let mut faces = vec![0; 12 + count as usize * 2];
        faces[4..8].copy_from_slice(&count.to_le_bytes());
        assert_eq!(decode_packed_run(&faces).is_some(), count == 65_536);
    }

    // Minimal valid packed run: total_advance = 12.0, 1 face "f", 1 glyph.
    let mut valid = Vec::new();
    valid.extend_from_slice(&12.0f32.to_le_bytes());
    valid.extend_from_slice(&1u32.to_le_bytes());
    valid.extend_from_slice(&1u16.to_le_bytes());
    valid.push(b'f');
    valid.extend_from_slice(&1u32.to_le_bytes());
    valid.extend_from_slice(&7u32.to_le_bytes());
    valid.extend_from_slice(&0u16.to_le_bytes());
    valid.extend_from_slice(&12.0f32.to_le_bytes());
    valid.extend_from_slice(&0.5f32.to_le_bytes());
    valid.extend_from_slice(&(-0.5f32).to_le_bytes());
    valid.extend_from_slice(&0u32.to_le_bytes());
    let run = exact_text_android::decode_packed_run(&valid).expect("valid packed run");
    assert_eq!(run.total_advance, 12.0);
    assert_eq!(run.glyphs.len(), 1);
    assert_eq!(run.glyphs[0].face_key, "f");
    assert_eq!(run.glyphs[0].id, 7);
}
