//! Session-local Apple Tier-2 text integration (`LLP 1186.003` D4, `P9`, `P12`).
//!
//! Compiled only when an Apple core product opts into `--features tier2-text` and
//! `--cfg exact_tier2_text`. Owns one `CoreTextShaper` per session inside `CoreEngine`'s
//! opaque host handle so `GlyphTextView.swift` draws with the exact `CTFont` that
//! `exact-text` shaped with (including private system UI fallback faces) and zero
//! process-wide mutable state exists.
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
use core::{cell::RefCell, ffi::c_void, ptr};
use exact_layout::{Direction, FontId, FontStyle, LayoutUnit, Rounding, Shaper, TextStyle};
use exact_text::{items::Items, lines::Settings};
use exact_text_coretext::{CoreTextShaper, CoreTextTypesetter};
use exact_text_typeset::{rest, EngineTypesetter, ParagraphLines, Typesetter};
use std::time::Instant;

pub(crate) type SharedCoreTextShaper = Rc<RefCell<CoreTextShaper>>;

/// Attach a fresh session-local `CoreTextShaper` and `driver_all_with_inline` to `engine`.
pub(crate) fn install(engine: &mut crate::CoreEngine) {
    let shaper: SharedCoreTextShaper = Rc::new(RefCell::new(CoreTextShaper::default()));
    let for_driver = shaper.clone();
    engine.set_tier2_layout_factory(
        Box::new(move || {
            let s: Rc<RefCell<dyn Shaper>> = for_driver.clone();
            exact_core_layout::driver_all_with_inline(s)
        }),
        Box::new(shaper),
    );
}

unsafe fn session_shaper<'a>(raw: *mut c_void) -> Option<&'a SharedCoreTextShaper> {
    if raw.is_null() {
        return None;
    }
    #[cfg(not(feature = "captured-archive"))]
    let handle = (*raw.cast::<crate::Session>())
        .engine
        .as_ref()?
        .engine
        .tier2_host_handle()?;
    #[cfg(feature = "captured-archive")]
    let handle = (*raw.cast::<crate::captured_session::Session<crate::CoreEngine>>())
        .engine_ref()?
        .engine
        .tier2_host_handle()?;
    handle.downcast_ref::<SharedCoreTextShaper>()
}

/// Borrow the live `CTFontRef` owned by this session's `CoreTextShaper` for `(face_index, size_bits)`.
///
/// # Safety
/// `raw` must be a live session handle created by this archive and accessed on the main thread.
/// The returned `CTFontRef` stays valid while the session lives.
#[no_mangle]
pub unsafe extern "C" fn exact_session_font_ref(
    raw: *mut c_void,
    face_index: u32,
    size_bits: u32,
) -> *const c_void {
    let Some(shaper) = session_shaper(raw) else {
        return ptr::null();
    };
    let mut shaper = shaper.borrow_mut();
    let id = FontId(face_index).at_size(f32::from_bits(size_bits));
    shaper.fonts.font(id).as_ptr()
}

/// Run an on-device multilingual shaping + reflow benchmark comparing `exact-text` +
/// `CoreTextShaper` against Apple `CoreTextTypesetter` across 8 widths, returning a JSON
/// summary stored in the session's output buffer (`P12`).
///
/// # Safety
/// `raw` is a live exclusive session handle and `out_len` is writable.
#[no_mangle]
pub unsafe extern "C" fn exact_session_tier2_benchmark(
    raw: *mut c_void,
    out_len: *mut usize,
) -> *const u8 {
    if raw.is_null() || out_len.is_null() {
        return ptr::null();
    }
    let json = run_device_benchmark();
    #[cfg(not(feature = "captured-archive"))]
    let bytes = (*raw.cast::<crate::Session>()).output(json);
    #[cfg(feature = "captured-archive")]
    let bytes = (*raw.cast::<crate::captured_session::Session<crate::CoreEngine>>()).output(json);
    *out_len = bytes.len();
    bytes.as_ptr()
}

#[repr(C)]
#[derive(Default)]
struct MallocStats {
    blocks_in_use: u32,
    size_in_use: usize,
    max_size_in_use: usize,
    size_allocated: usize,
}

extern "C" {
    fn malloc_zone_statistics(zone: *mut c_void, statistics: *mut MallocStats);
}

fn heap_in_use() -> usize {
    let mut stats = MallocStats::default();
    // SAFETY: null zone sums all malloc zones into a valid `MallocStats`.
    unsafe { malloc_zone_statistics(ptr::null_mut(), &mut stats) };
    stats.size_in_use
}

fn bench_settings(width: f64, direction: Direction) -> Settings {
    Settings {
        width: LayoutUnit::from_f64(width, Rounding::Trunc).unwrap(),
        direction,
        ..Default::default()
    }
}

struct BenchReading {
    first_ns: u128,
    sweep_ns: u128,
    kept_bytes: usize,
    lines: usize,
}

fn measure_typesetter(
    typesetter: &mut dyn Typesetter,
    paragraphs: &[(Items, Direction)],
    count: usize,
    sweep: &[f64],
) -> BenchReading {
    let styles = [TextStyle {
        font: FontStyle {
            size: 16.0,
            ..Default::default()
        },
        ..Default::default()
    }];
    let mut lines = 0usize;
    let before = heap_in_use();
    let t0 = Instant::now();
    let mut kept: Vec<Box<dyn ParagraphLines>> = Vec::with_capacity(count);
    for i in 0..count {
        let (items, dir) = &paragraphs[i % paragraphs.len()];
        let s = bench_settings(320.0, *dir);
        let mut p = typesetter.paragraph(items, &styles, &s).unwrap();
        lines += rest(p.as_mut(), None).unwrap().len();
        kept.push(p);
    }
    let first_ns = t0.elapsed().as_nanos();
    let kept_bytes = heap_in_use().saturating_sub(before);
    let t1 = Instant::now();
    for &w in sweep {
        for (i, p) in kept.iter_mut().enumerate() {
            p.rewind(&bench_settings(w, paragraphs[i % paragraphs.len()].1));
            lines += rest(p.as_mut(), None).unwrap().len();
        }
    }
    let sweep_ns = t1.elapsed().as_nanos();
    BenchReading {
        first_ns,
        sweep_ns,
        kept_bytes,
        lines,
    }
}

fn run_device_benchmark() -> String {
    const SAMPLES: &[(Direction, &str)] = &[
        (Direction::Ltr, "Exact shapes every paragraph once through Core Text and reflows across widths in pure Rust with deterministic line breaking."),
        (Direction::Ltr, "日本語の段落も禁則処理と約物の詰めを含めて、幅が変わるたびに再シェイプせず高速に折り返されます。"),
        (Direction::Ltr, "中文排版在改变容器宽度时无需重新塑形，只需在缓存的字形与断点表上执行线性折行。"),
        (Direction::Ltr, "한국어 문단도 음절 경계와 단어 간격을 유지하면서 다양한 화면 너비에 맞춰 즉시 재배치됩니다."),
        (Direction::Rtl, "يدعم المحرك تشكيل النصوص العربية من اليمين إلى اليسار مع الحركات والروابط بدقة كاملة عند تغيير العرض."),
        (Direction::Rtl, "טקסט בעברית מוצג מימין לשמאל עם סידור דו-כיווני מדויק גם כאשר משלבים מספרים ומילים באנגלית 2026."),
        (Direction::Ltr, "देवनागरी लिपि में संयुक्त अक्षर और मात्राएँ सही स्थान पर बैठती हैं और चौड़ाई बदलने पर तुरंत पुनः व्यवस्थित होती हैं।"),
        (Direction::Ltr, "ภาษาไทยไม่มีช่องว่างระหว่างคำแต่ระบบแบ่งคำตามพจนานุกรมและจัดบรรทัดได้อย่างถูกต้องในทุกความกว้าง"),
        (Direction::Ltr, "Mixed bidirectional prose: Hello مرحبا שלום 世界 12345 — Emoji 🚀🎨📱 measured at 16pt across eight widths."),
    ];
    const SWEEP: [f64; 8] = [304.0, 288.0, 272.0, 256.0, 240.0, 224.0, 208.0, 192.0];
    const COUNT: usize = 90;

    let paragraphs: Vec<(Items, Direction)> = SAMPLES
        .iter()
        .map(|&(dir, text)| (Items::plain(text), dir))
        .collect();

    // Warm up system fonts and tokenizer dictionaries once before timing.
    let _ = measure_typesetter(
        &mut EngineTypesetter::new(CoreTextShaper::default()),
        &paragraphs,
        paragraphs.len(),
        &SWEEP[..1],
    );
    let _ = measure_typesetter(
        &mut CoreTextTypesetter::default(),
        &paragraphs,
        paragraphs.len(),
        &SWEEP[..1],
    );

    let mut exact_runs = Vec::new();
    let mut apple_runs = Vec::new();
    for round in 0..3 {
        if round % 2 == 0 {
            exact_runs.push(measure_typesetter(
                &mut EngineTypesetter::new(CoreTextShaper::default()),
                &paragraphs,
                COUNT,
                &SWEEP,
            ));
            apple_runs.push(measure_typesetter(
                &mut CoreTextTypesetter::default(),
                &paragraphs,
                COUNT,
                &SWEEP,
            ));
        } else {
            apple_runs.push(measure_typesetter(
                &mut CoreTextTypesetter::default(),
                &paragraphs,
                COUNT,
                &SWEEP,
            ));
            exact_runs.push(measure_typesetter(
                &mut EngineTypesetter::new(CoreTextShaper::default()),
                &paragraphs,
                COUNT,
                &SWEEP,
            ));
        }
    }

    let best_exact = exact_runs
        .iter()
        .min_by_key(|r| r.first_ns + r.sweep_ns)
        .unwrap();
    let best_apple = apple_runs
        .iter()
        .min_by_key(|r| r.first_ns + r.sweep_ns)
        .unwrap();
    let exact_first_us = best_exact.first_ns as f64 / COUNT as f64 / 1000.0;
    let exact_resize_us = best_exact.sweep_ns as f64 / (COUNT * SWEEP.len()) as f64 / 1000.0;
    let apple_first_us = best_apple.first_ns as f64 / COUNT as f64 / 1000.0;
    let apple_resize_us = best_apple.sweep_ns as f64 / (COUNT * SWEEP.len()) as f64 / 1000.0;
    let exact_total_us = exact_first_us + exact_resize_us * SWEEP.len() as f64;
    let apple_total_us = apple_first_us + apple_resize_us * SWEEP.len() as f64;

    alloc::format!(
        "{{\"paras\":{},\"widths\":{},\"exactFirstUs\":{:.1},\"exactResizeUs\":{:.1},\"exactTotalUs\":{:.1},\"exactKeptBytes\":{},\"appleFirstUs\":{:.1},\"appleResizeUs\":{:.1},\"appleTotalUs\":{:.1},\"appleKeptBytes\":{},\"linesExact\":{},\"linesApple\":{}}}",
        COUNT,
        SWEEP.len(),
        exact_first_us,
        exact_resize_us,
        exact_total_us,
        best_exact.kept_bytes / COUNT,
        apple_first_us,
        apple_resize_us,
        apple_total_us,
        best_apple.kept_bytes / COUNT,
        best_exact.lines,
        best_apple.lines,
    )
}
