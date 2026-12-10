//! W1 & end-to-end tests for `exact-game-os-text`:
//! 1. macOS/Apple CoreText + CoreGraphics real OS text + AppleColorEmoji shaping,
//!    rasterization, memo caching, and Metal/wgpu Painter readback.
//! 2. Cross-platform mock `OsTextBridge` ("AndroidCanvas") EXSL/EXOG wire round-trip
//!    through `encode_exgl_v3` -> `decode_exgl` -> `GlyphRasterizer`.
//! 3. W1 seeded fail-closed decoder tests for malformed EXSL/EXOG packets.
//! 4. Deterministic 5×7 + RGBA8 emoji-badge fallback verification.
#![forbid(unsafe_code)]

use exact_game_host::OsTextBridge;
use exact_game_os_text::decode::{
    decode_rasterized_glyph, decode_shaped_line, encode_rasterized_glyph, encode_shaped_line,
    DecodedShapedGlyph, DecodedShapedLine, GLYPH_FLAG_COLOR, MAX_GLYPH_DIM,
};
use exact_game_os_text::OsGlyphEngine;
use exact_gpu_painter::{
    decode_exgl, encode_exgl_v3, GlyphBitmap, GlyphFormat, GlyphRasterizer, EXGL_DECO_UNDERLINE,
};
#[cfg(target_vendor = "apple")]
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

struct MockAndroidBridge {
    shape_calls: AtomicUsize,
    raster_calls: AtomicUsize,
}

impl MockAndroidBridge {
    fn new() -> Self {
        Self {
            shape_calls: AtomicUsize::new(0),
            raster_calls: AtomicUsize::new(0),
        }
    }
}

impl OsTextBridge for MockAndroidBridge {
    fn shape_line(&self, _text: &str, size_px: f32, _bold: bool) -> Option<Vec<u8>> {
        self.shape_calls.fetch_add(1, Ordering::SeqCst);
        let line = DecodedShapedLine {
            ascent: size_px * 0.85,
            descent: size_px * 0.2,
            leading: 1.0,
            total_advance: 44.0,
            glyphs: vec![
                DecodedShapedGlyph {
                    face_index: 0,
                    gid: 65,
                    flags: 0,
                    x: 0.0,
                    y: 0.0,
                    advance: 12.0,
                },
                DecodedShapedGlyph {
                    face_index: 1,
                    gid: 900,
                    flags: GLYPH_FLAG_COLOR,
                    x: 14.0,
                    y: 0.0,
                    advance: 18.0,
                },
                DecodedShapedGlyph {
                    face_index: 0,
                    gid: 66,
                    flags: 0,
                    x: 34.0,
                    y: 0.0,
                    advance: 10.0,
                },
            ],
        };
        Some(encode_shaped_line(&line))
    }

    fn rasterize_glyph(&self, face_index: u32, gid: u16, _size_px: f32) -> Option<Vec<u8>> {
        self.raster_calls.fetch_add(1, Ordering::SeqCst);
        match (face_index, gid) {
            (0, 65) | (0, 66) => Some(encode_rasterized_glyph(&GlyphBitmap {
                width: 8,
                height: 10,
                bearing_x: 1,
                bearing_y: 9,
                format: GlyphFormat::Alpha8,
                pixels: vec![220u8; 8 * 10],
            })),
            (1, 900) => {
                // Chromatic premultiplied RGBA8 emoji bitmap (gold + cyan).
                let mut pixels = vec![0u8; 12 * 12 * 4];
                for px in pixels.chunks_exact_mut(4) {
                    px.copy_from_slice(&[255, 190, 40, 255]);
                }
                Some(encode_rasterized_glyph(&GlyphBitmap {
                    width: 12,
                    height: 12,
                    bearing_x: 0,
                    bearing_y: 11,
                    format: GlyphFormat::Rgba8,
                    pixels,
                }))
            }
            _ => None,
        }
    }
}

#[test]
fn mock_android_bridge_roundtrips_exsl_exog_and_exgl_v3_with_memo_cache() {
    let bridge = Arc::new(MockAndroidBridge::new());
    let mut engine = OsGlyphEngine::new_fallback();
    assert_eq!(engine.backend_name(), "Fallback");

    engine.set_android_bridge(Arc::clone(&bridge) as Arc<dyn OsTextBridge>);
    assert_eq!(engine.backend_name(), "AndroidCanvas");

    let doc = engine.shape_banner_doc(
        &[("A ⚡ B", 20.0, true, 0xEAF8_FFFF, EXGL_DECO_UNDERLINE)],
        4.0,
    );
    assert_eq!(bridge.shape_calls.load(Ordering::SeqCst), 1);

    let wire = encode_exgl_v3(&doc);
    let decoded = decode_exgl(&wire).expect("EXGL v3 wire decode succeeds");
    assert_eq!(decoded.lines.len(), 1);
    assert_eq!(
        decoded.lines[0].runs.len(),
        3,
        "alpha -> color -> alpha runs"
    );

    // Color run gets white tint and no underline decoration.
    assert_eq!(decoded.lines[0].runs[1].face_index, 1);
    assert_eq!(decoded.lines[0].runs[1].color_rgba, 0xFFFF_FFFF);
    assert_eq!(decoded.lines[0].runs[1].decorations, 0);

    // Rasterize ASCII alpha glyph and color emoji glyph.
    let size_bits = 20.0f32.to_bits();
    let alpha_bmp = engine
        .rasterize(0, 65, size_bits)
        .expect("alpha glyph rasterizes");
    assert_eq!(alpha_bmp.format, GlyphFormat::Alpha8);
    assert_eq!((alpha_bmp.width, alpha_bmp.height), (8, 10));
    assert_eq!(alpha_bmp.bearing_y, 9);

    let color_bmp = engine
        .rasterize(1, 900, size_bits)
        .expect("color glyph rasterizes");
    assert_eq!(color_bmp.format, GlyphFormat::Rgba8);
    assert_eq!((color_bmp.width, color_bmp.height), (12, 12));

    // Unknown face_index fails closed (`None`).
    assert!(engine.rasterize(99, 1, size_bits).is_none());

    let calls_after_cold = bridge.raster_calls.load(Ordering::SeqCst);
    let cache_after_cold = engine.cache_len();
    assert_eq!(calls_after_cold, 3);
    assert_eq!(cache_after_cold, 3);

    // Second rasterize hits memo cache with zero additional JNI/bridge calls.
    let _ = engine.rasterize(0, 65, size_bits).expect("cached alpha");
    let _ = engine.rasterize(1, 900, size_bits).expect("cached color");
    assert_eq!(bridge.raster_calls.load(Ordering::SeqCst), calls_after_cold);
    assert_eq!(engine.cache_len(), cache_after_cold);
}

#[test]
fn seeded_malformed_exsl_and_exog_packets_fail_closed() {
    let valid_line = encode_shaped_line(&DecodedShapedLine {
        ascent: 16.0,
        descent: 4.0,
        leading: 1.0,
        total_advance: 12.0,
        glyphs: vec![DecodedShapedGlyph {
            face_index: 0,
            gid: 42,
            flags: 0,
            x: 0.0,
            y: 0.0,
            advance: 12.0,
        }],
    });
    assert!(decode_shaped_line(&valid_line).is_some());

    // 1. Bad magic.
    let mut bad_magic = valid_line.clone();
    bad_magic[0] = b'X';
    assert!(decode_shaped_line(&bad_magic).is_none());

    // 2. Every strict prefix (truncation) rejected.
    for cut in 0..valid_line.len() {
        assert!(
            decode_shaped_line(&valid_line[..cut]).is_none(),
            "EXSL prefix of len {cut} accepted"
        );
    }

    // 3. Trailing byte rejected.
    let mut trailing = valid_line.clone();
    trailing.push(0);
    assert!(decode_shaped_line(&trailing).is_none());

    // 4. Non-finite float (NaN / Inf) in ascent and glyph x rejected.
    let mut nan_ascent = valid_line.clone();
    nan_ascent[4..8].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(decode_shaped_line(&nan_ascent).is_none());

    let mut inf_x = valid_line.clone();
    inf_x[32..36].copy_from_slice(&f32::INFINITY.to_le_bytes());
    assert!(decode_shaped_line(&inf_x).is_none());

    // 5. Negative advance rejected.
    let mut neg_adv = valid_line;
    neg_adv[40..44].copy_from_slice(&(-1.0f32).to_le_bytes());
    assert!(decode_shaped_line(&neg_adv).is_none());

    // EXOG tests:
    let valid_glyph = encode_rasterized_glyph(&GlyphBitmap {
        width: 4,
        height: 4,
        bearing_x: -1,
        bearing_y: 4,
        format: GlyphFormat::Alpha8,
        pixels: vec![128u8; 16],
    });
    assert!(decode_rasterized_glyph(&valid_glyph).is_some());

    // Bad magic.
    let mut bad_og_magic = valid_glyph.clone();
    bad_og_magic[3] = b'Z';
    assert!(decode_rasterized_glyph(&bad_og_magic).is_none());

    // Every strict prefix rejected.
    for cut in 0..valid_glyph.len() {
        assert!(
            decode_rasterized_glyph(&valid_glyph[..cut]).is_none(),
            "EXOG prefix of len {cut} accepted"
        );
    }

    // Trailing byte rejected.
    let mut og_trailing = valid_glyph.clone();
    og_trailing.push(0);
    assert!(decode_rasterized_glyph(&og_trailing).is_none());

    // Oversized width (> MAX_GLYPH_DIM = 254) rejected.
    let mut oversized = valid_glyph.clone();
    oversized[4..8].copy_from_slice(&(MAX_GLYPH_DIM + 1).to_le_bytes());
    assert!(decode_rasterized_glyph(&oversized).is_none());

    // Zero height rejected.
    let mut zero_h = valid_glyph.clone();
    zero_h[8..12].copy_from_slice(&0u32.to_le_bytes());
    assert!(decode_rasterized_glyph(&zero_h).is_none());

    // Invalid format byte (2) rejected.
    let mut bad_fmt = valid_glyph.clone();
    bad_fmt[16] = 2;
    assert!(decode_rasterized_glyph(&bad_fmt).is_none());

    // Wrong pixel byte length (switching Alpha8 -> Rgba8 without resizing payload) rejected.
    let mut wrong_len = valid_glyph;
    wrong_len[16] = 1;
    assert!(decode_rasterized_glyph(&wrong_len).is_none());
}

#[test]
fn fallback_shapes_and_rasterizes_both_alpha_text_and_rgba_emoji_badges() {
    let mut engine = OsGlyphEngine::new_fallback();
    assert_eq!(engine.backend_name(), "Fallback");
    let doc = engine.shape_banner_doc(
        &[
            (
                "⚡ VECTOR SWARM · W1",
                20.0,
                true,
                0xEAF8_FFFF,
                EXGL_DECO_UNDERLINE,
            ),
            (
                "🛡️ IND · 32 DRONES · 🔥 BLUR ON ★",
                16.0,
                false,
                0x78E6_FFFF,
                0,
            ),
        ],
        6.0,
    );
    let wire = encode_exgl_v3(&doc);
    let decoded = decode_exgl(&wire).expect("fallback EXGL v3 valid");
    assert_eq!(decoded.lines.len(), 2);

    let mut saw_alpha = false;
    let mut saw_color = false;
    for line in &decoded.lines {
        for run in &line.runs {
            for g in &run.glyphs {
                if let Some(bmp) = engine.rasterize(run.face_index, g.gid, run.size_bits) {
                    match bmp.format {
                        GlyphFormat::Alpha8 => {
                            assert!(bmp.pixels.iter().any(|&p| p > 0));
                            saw_alpha = true;
                        }
                        GlyphFormat::Rgba8 => {
                            assert!(bmp.pixels.chunks_exact(4).any(|p| p[3] > 0));
                            saw_color = true;
                        }
                    }
                }
            }
        }
    }
    assert!(saw_alpha, "fallback must produce Alpha8 glyphs");
    assert!(saw_color, "fallback must produce Rgba8 color emoji badges");
}

#[cfg(target_vendor = "apple")]
#[test]
fn coretext_shapes_and_rasterizes_mixed_utf8_and_apple_color_emoji() {
    let mut engine = OsGlyphEngine::new();
    assert_eq!(engine.backend_name(), "CoreText");

    let text = "⚡ Vector Swarm · 🔥 Blur ON";
    let doc = engine.shape_banner_doc(&[(text, 24.0, true, 0xEAF8_FFFF, EXGL_DECO_UNDERLINE)], 4.0);
    let wire = encode_exgl_v3(&doc);
    let decoded = decode_exgl(&wire).expect("CoreText EXGL v3 decodes cleanly");
    assert_eq!(decoded.lines.len(), 1);
    assert!(
        decoded.lines[0].used > 100.0,
        "shaped width={}",
        decoded.lines[0].used
    );

    let distinct_faces: BTreeSet<u32> =
        decoded.lines[0].runs.iter().map(|r| r.face_index).collect();
    assert!(
        distinct_faces.len() >= 2,
        "expected >= 2 distinct CoreText faces (system UI + AppleColorEmoji), got {distinct_faces:?} (interned={})",
        engine.apple_face_count()
    );

    let mut saw_alpha = false;
    let mut saw_color_emoji = false;
    let mut sample_keys = Vec::new();
    for run in &decoded.lines[0].runs {
        for g in &run.glyphs {
            if let Some(bmp) = engine.rasterize(run.face_index, g.gid, run.size_bits) {
                sample_keys.push((run.face_index, g.gid, run.size_bits));
                match bmp.format {
                    GlyphFormat::Alpha8 => {
                        if bmp.pixels.iter().any(|&a| a > 32) && bmp.bearing_y > 0 {
                            saw_alpha = true;
                        }
                    }
                    GlyphFormat::Rgba8 => {
                        let mut chromatic = false;
                        for px in bmp.pixels.chunks_exact(4) {
                            let (r, g_ch, b, a) = (px[0], px[1], px[2], px[3]);
                            assert!(
                                r <= a && g_ch <= a && b <= a,
                                "CoreGraphics RGBA8 must be premultiplied: ({r},{g_ch},{b},{a})"
                            );
                            if a > 32 && (r != g_ch || g_ch != b) {
                                chromatic = true;
                            }
                        }
                        if chromatic {
                            saw_color_emoji = true;
                        }
                    }
                }
            }
        }
    }
    assert!(
        saw_alpha,
        "expected visible CoreText Alpha8 ASCII glyphs with bearing_y > 0"
    );
    assert!(
        saw_color_emoji,
        "expected visible premultiplied chromatic AppleColorEmoji Rgba8 glyph"
    );

    // Verify memo cache prevents any re-rasterization on warm calls.
    let calls_before = engine.rasterize_calls();
    let cache_before = engine.cache_len();
    assert!(cache_before > 0);
    for &(face, gid, size_bits) in &sample_keys {
        assert!(engine.rasterize(face, gid, size_bits).is_some());
    }
    assert_eq!(engine.rasterize_calls(), calls_before);
    assert_eq!(engine.cache_len(), cache_before);

    // Unknown face_index fails closed.
    assert!(engine.rasterize(999, 1, 24.0f32.to_bits()).is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn coretext_renders_mixed_text_and_emoji_end_to_end_on_metal_painter() {
    use exact_gpu_bake::bake_metal;
    use exact_gpu_device::{
        Capabilities, Command, Device, Format, Frame, Handle, ReplyBody, SampleCount, Size,
        SubmissionId, TextureDesc, TextureUsage,
    };
    use exact_gpu_manifest::MetalMathMode;
    use exact_gpu_metal::MetalDevice;
    use exact_gpu_painter::{
        vertex_layout, Color as PaintColor, PaintList, Painter, Progress, Replay, GLYPH_WGSL,
        PAINTER_WGSL,
    };

    let target = exact_gpu_metal::target();
    let painter_v = bake_metal(
        PAINTER_WGSL,
        &[vertex_layout()],
        target,
        MetalMathMode::Safe,
    )
    .expect("bake painter");
    let glyph_v = bake_metal(GLYPH_WGSL, &[vertex_layout()], target, MetalMathMode::Safe)
        .expect("bake glyph");
    let painter_key = painter_v.key;
    let glyph_key = glyph_v.key;

    let mut dev = MetalDevice::new(Capabilities::default()).expect("MetalDevice");
    dev.register_shaders(vec![painter_v, glyph_v])
        .expect("register shaders");

    let (w, h) = (360u32, 96u32);
    let tex = Handle::new(1, 1);
    let view = Handle::new(1, 1);
    let init = Frame {
        bytes: vec![],
        commands: vec![
            Command::CreateTexture(
                tex,
                TextureDesc {
                    size: Size {
                        width: w,
                        height: h,
                    },
                    layers: 0,
                    format: Format::Bgra8Unorm,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                },
            ),
            Command::CreateTextureView(view, tex),
        ],
    };
    dev.submit(SubmissionId(1), &init);
    loop {
        let replies = dev.poll();
        if replies
            .iter()
            .any(|r| r.submission == SubmissionId(1) && matches!(r.body, ReplyBody::Committed))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    let mut engine = OsGlyphEngine::new();
    let doc = engine.shape_banner_doc(
        &[(
            "⚡ Vector Swarm · 🔥 Blur ON",
            24.0,
            true,
            0xFFFF_FFFF,
            EXGL_DECO_UNDERLINE,
        )],
        4.0,
    );
    let wire = encode_exgl_v3(&doc);
    let decoded = decode_exgl(&wire).expect("EXGL decode");

    let mut list = PaintList::default();
    list.glyph_doc(
        [12.0, 16.0],
        decoded,
        PaintColor {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        },
    );

    let mut painter = Painter::new(painter_key, 100, SubmissionId(100))
        .with_target_format(Format::Bgra8Unorm)
        .with_glyph_shader(glyph_key);
    let mut replay = Replay::new_with_rasterizer(tex, view, w, h, &list, &mut engine);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match painter.step(&mut dev, &mut replay).expect("painter step") {
            Progress::Complete => break,
            Progress::Submitted | Progress::Pending => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "Metal painter timed out"
                );
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }

    let read = Frame {
        bytes: vec![],
        commands: vec![Command::ReadTexture {
            texture: tex,
            into: 777,
        }],
    };
    dev.submit(SubmissionId(999), &read);
    let bgra = loop {
        let replies = dev.poll();
        if let Some(bytes) = replies.into_iter().find_map(|r| match r.body {
            ReplyBody::Readback { id: 777, bytes, .. } => Some(bytes),
            _ => None,
        }) {
            break bytes;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };

    // BGRA8 canvas: count bright neutral/white alpha-glyph pixels AND chromatic emoji pixels.
    let mut white_text_px = 0usize;
    let mut chromatic_emoji_px = 0usize;
    for px in bgra.chunks_exact(4) {
        let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
        if a > 120 {
            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            if max_c.saturating_sub(min_c) > 40 {
                chromatic_emoji_px += 1;
            } else if r > 180 && g > 180 && b > 180 {
                white_text_px += 1;
            }
        }
    }
    assert!(
        white_text_px > 150,
        "expected crisp CoreText white glyph pixels on Metal canvas, got {white_text_px}"
    );
    assert!(
        chromatic_emoji_px > 40,
        "expected colorful AppleColorEmoji pixels on Metal canvas, got {chromatic_emoji_px}"
    );
}
