//! Session-scoped OS text shaping & glyph rasterization bridge for `exact-gpu-painter`.
//!
//! Backends:
//! - Apple (`target_vendor = "apple"`): CoreText + CoreGraphics (`"CoreText"`), zero external deps.
//! - Host bridge (via `set_host_bridge` / `set_android_bridge`): Android API 31+
//!   `TextRunShaper` + `Canvas.drawGlyphs` over JNI (`"AndroidCanvas"`), or Browser Worker
//!   `OffscreenCanvas` 2D over raw `wasm32` FFI (`"WebCanvas2D"`).
//! - Linux / headless / fallback: deterministic 5×7 ASCII + procedural RGBA8 color-emoji badges
//!   (`"Fallback"`), exercising both `Alpha8` and `Rgba8` atlases with zero OS font dependencies.
//!
//! Strictly `P12`-clean: zero process-wide mutable state; every font table, host bridge handle,
//! and bounded glyph bitmap memo cache lives inside [`OsGlyphEngine`].
#![deny(unsafe_code)]

#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
mod apple_ffi;
pub mod decode;
pub mod fallback;
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
pub mod wasm_ffi;

use decode::{decode_rasterized_glyph, decode_shaped_line, GLYPH_FLAG_COLOR};
use exact_game_host::OsTextBridge;
use exact_gpu_painter::{
    ExglDoc, ExglGlyph, ExglLine, ExglRun, GlyphBitmap, GlyphKey, GlyphRasterizer, EXGL_MAX_VERSION,
};
use std::collections::HashMap;
use std::sync::Arc;

/// Maximum number of memoized glyph bitmaps kept per [`OsGlyphEngine`] instance so warm
/// frames perform zero CoreGraphics / zero JNI rasterization calls without unbounded growth.
pub const MAX_MEMO_GLYPHS: usize = 512;

enum Backend {
    #[cfg(target_vendor = "apple")]
    AppleCoreText(apple_ffi::AppleCoreText),
    HostBridge {
        name: &'static str,
        bridge: Arc<dyn OsTextBridge>,
    },
    Fallback5x7,
}

/// Session-owned OS text shaper + `GlyphRasterizer` for `exact-gpu-painter` (`P12`).
pub struct OsGlyphEngine {
    backend: Backend,
    memo: HashMap<GlyphKey, Option<GlyphBitmap>>,
    rasterize_calls: u64,
}

impl Default for OsGlyphEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl OsGlyphEngine {
    /// Creates a new session-scoped glyph engine using the native platform backend
    /// (`CoreText` on macOS/iOS, `Fallback` elsewhere until an Android bridge is installed).
    pub fn new() -> Self {
        #[cfg(target_vendor = "apple")]
        let backend = Backend::AppleCoreText(apple_ffi::AppleCoreText::new());
        #[cfg(not(target_vendor = "apple"))]
        let backend = Backend::Fallback5x7;
        Self {
            backend,
            memo: HashMap::new(),
            rasterize_calls: 0,
        }
    }

    /// Creates an engine explicitly bound to the deterministic 5×7 + badge fallback
    /// (useful for deterministic headless tests on any OS).
    pub fn new_fallback() -> Self {
        Self {
            backend: Backend::Fallback5x7,
            memo: HashMap::new(),
            rasterize_calls: 0,
        }
    }

    /// Installs a named host OS text bridge (e.g. `"AndroidCanvas"` over JNI or `"WebCanvas2D"`
    /// over `wasm32` FFI), clearing any previously memoized glyphs.
    pub fn set_host_bridge(&mut self, name: &'static str, bridge: Arc<dyn OsTextBridge>) {
        self.backend = Backend::HostBridge { name, bridge };
        self.memo.clear();
        self.rasterize_calls = 0;
    }

    /// Installs an Android OS text bridge (`ExactWorldSurface` JNI bridge), activating
    /// the `"AndroidCanvas"` backend and clearing any previously memoized glyphs.
    pub fn set_android_bridge(&mut self, bridge: Arc<dyn OsTextBridge>) {
        self.set_host_bridge("AndroidCanvas", bridge);
    }

    /// Canonical name of the active OS text backend (`"CoreText"`, `"AndroidCanvas"`,
    /// `"WebCanvas2D"`, or `"Fallback"`).
    pub fn backend_name(&self) -> &'static str {
        match self.backend {
            #[cfg(target_vendor = "apple")]
            Backend::AppleCoreText(_) => "CoreText",
            Backend::HostBridge { name, .. } => name,
            Backend::Fallback5x7 => "Fallback",
        }
    }

    /// Number of glyph bitmaps currently held in the session memo cache (`<= MAX_MEMO_GLYPHS`).
    pub fn cache_len(&self) -> usize {
        self.memo.len()
    }

    /// Total number of uncached backend rasterizations performed since creation or backend switch.
    pub fn rasterize_calls(&self) -> u64 {
        self.rasterize_calls
    }

    /// Number of interned Apple CoreText faces (for tests/diagnostics on Apple platforms).
    #[cfg(target_vendor = "apple")]
    pub fn apple_face_count(&self) -> usize {
        match &self.backend {
            Backend::AppleCoreText(ct) => ct.face_count(),
            _ => 0,
        }
    }

    /// PostScript name of an interned Apple CoreText face, if present.
    #[cfg(target_vendor = "apple")]
    pub fn apple_face_name(&self, face_index: u32) -> Option<&str> {
        match &self.backend {
            Backend::AppleCoreText(ct) => ct.face_name(face_index),
            _ => None,
        }
    }

    /// Shapes one UTF-8 line at `size_px` (`bold`, `color_rgba`, `decorations`) into an `ExglLine`.
    pub fn shape_line(
        &mut self,
        text: &str,
        size_px: f32,
        bold: bool,
        color_rgba: u32,
        decorations: u8,
    ) -> ExglLine {
        let size = if size_px.is_finite() && size_px > 0.0 {
            size_px
        } else {
            16.0
        };
        match &mut self.backend {
            #[cfg(target_vendor = "apple")]
            Backend::AppleCoreText(ct) => ct.shape_line(text, size, bold, color_rgba, decorations),
            Backend::HostBridge { bridge, .. } => {
                if let Some(raw) = bridge.shape_line(text, size, bold) {
                    if let Some(decoded) = decode_shaped_line(&raw) {
                        return exgl_line_from_decoded(
                            &decoded,
                            size,
                            color_rgba,
                            decorations,
                            text.len(),
                        );
                    }
                }
                // Fail-closed: if the bridge returned malformed bytes or None, fall back cleanly.
                fallback::shape_line(text, size, color_rgba, decorations)
            }
            Backend::Fallback5x7 => fallback::shape_line(text, size, color_rgba, decorations),
        }
    }

    /// Shapes a multi-line banner document `(text, size_px, bold, color_rgba, decorations)`
    /// separated vertically by `line_gap` pixels, ready for `encode_exgl_v3` / `PaintList::glyph_doc`.
    pub fn shape_banner_doc(
        &mut self,
        lines: &[(&str, f32, bool, u32, u8)],
        line_gap: f32,
    ) -> ExglDoc {
        let gap = if line_gap.is_finite() && line_gap >= 0.0 {
            line_gap
        } else {
            4.0
        };
        let mut source_text = String::new();
        let mut out_lines = Vec::with_capacity(lines.len());
        let mut cursor_y = 0.0f32;
        for (idx, &(text, size_px, bold, color_rgba, decorations)) in lines.iter().enumerate() {
            if idx > 0 {
                source_text.push('\n');
            }
            let base_offset = source_text.len() as u32;
            source_text.push_str(text);
            let mut line = self.shape_line(text, size_px, bold, color_rgba, decorations);
            line.origin_x = 0.0;
            line.origin_y = cursor_y;
            let text_end = source_text.len() as u32;
            for run in &mut line.runs {
                for g in &mut run.glyphs {
                    let s0 = base_offset.saturating_add(g.source_start).min(text_end);
                    let s1 = base_offset
                        .saturating_add(g.source_end)
                        .min(text_end)
                        .max(s0);
                    g.source_start = s0;
                    g.source_end = s1;
                }
            }
            cursor_y += line.height + gap;
            out_lines.push(line);
        }
        ExglDoc {
            version: EXGL_MAX_VERSION,
            flags: 0,
            rtl: false,
            source_text,
            lines: out_lines,
        }
    }

    fn rasterize_uncached(
        &mut self,
        face_index: u32,
        gid: u16,
        size_bits: u32,
    ) -> Option<GlyphBitmap> {
        let size_px = f32::from_bits(size_bits);
        if !size_px.is_finite() || size_px <= 0.0 {
            return None;
        }
        match &mut self.backend {
            #[cfg(target_vendor = "apple")]
            Backend::AppleCoreText(ct) => ct.rasterize(face_index, gid, size_bits),
            Backend::HostBridge { bridge, .. } => {
                let raw = bridge.rasterize_glyph(face_index, gid, size_px)?;
                decode_rasterized_glyph(&raw)
            }
            Backend::Fallback5x7 => fallback::rasterize(face_index, gid, size_bits),
        }
    }
}

impl GlyphRasterizer for OsGlyphEngine {
    fn rasterize(&mut self, face_index: u32, gid: u16, size_bits: u32) -> Option<GlyphBitmap> {
        let key = GlyphKey {
            face_index,
            gid,
            size_bits,
        };
        if let Some(cached) = self.memo.get(&key) {
            return cached.clone();
        }
        self.rasterize_calls = self.rasterize_calls.saturating_add(1);
        let bmp = self.rasterize_uncached(face_index, gid, size_bits);
        if self.memo.len() >= MAX_MEMO_GLYPHS {
            self.memo.clear();
        }
        self.memo.insert(key, bmp.clone());
        bmp
    }
}

fn exgl_line_from_decoded(
    decoded: &decode::DecodedShapedLine,
    size_px: f32,
    color_rgba: u32,
    decorations: u8,
    text_len: usize,
) -> ExglLine {
    let size_bits = size_px.to_bits();
    let baseline = decoded.ascent.max(size_px * 0.8);
    let height = (decoded.ascent + decoded.descent + decoded.leading).max(size_px * 1.15);
    let count = decoded.glyphs.len();
    let text_len_u32 = text_len as u32;

    let mut runs: Vec<ExglRun> = Vec::new();
    for (i, g) in decoded.glyphs.iter().enumerate() {
        let is_color = (g.flags & GLYPH_FLAG_COLOR) != 0;
        let run_color = if is_color { 0xFFFF_FFFF } else { color_rgba };
        let run_deco = if is_color { 0 } else { decorations };
        let s0 = if count > 0 {
            ((i as u64 * u64::from(text_len_u32)) / count as u64) as u32
        } else {
            0
        };
        let s1 = if count > 0 {
            ((((i + 1) as u64) * u64::from(text_len_u32)) / count as u64) as u32
        } else {
            0
        }
        .max(s0)
        .min(text_len_u32);
        let glyph = ExglGlyph {
            gid: g.gid,
            x: g.x,
            y: g.y,
            advance: g.advance,
            source_start: s0,
            source_end: s1,
        };
        if let Some(last) = runs.last_mut() {
            if last.face_index == g.face_index
                && last.size_bits == size_bits
                && last.color_rgba == run_color
                && last.decorations == run_deco
            {
                last.glyphs.push(glyph);
                continue;
            }
        }
        runs.push(ExglRun {
            face_index: g.face_index,
            size_bits,
            color_rgba: run_color,
            decorations: run_deco,
            glyphs: vec![glyph],
        });
    }

    ExglLine {
        origin_x: 0.0,
        origin_y: 0.0,
        baseline,
        used: decoded.total_advance,
        height,
        runs,
    }
}
