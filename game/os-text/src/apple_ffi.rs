//! Apple CoreText + CoreGraphics FFI backend for `exact-game-os-text`.
//!
//! Strictly session-scoped (`P12`: zero process-wide mutable state). Every Core
//! Foundation / Core Text / Core Graphics object returned by a Create or Copy
//! function is immediately wrapped in an RAII [`OwnedCf`] handle that calls
//! `CFRelease` on drop.
#![allow(non_upper_case_globals)]

use crate::decode::MAX_GLYPH_DIM;
use exact_gpu_painter::{ExglGlyph, ExglLine, ExglRun, GlyphBitmap, GlyphFormat};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;

type CFIndex = isize;
type CFTypeRef = *const c_void;
type CGFloat = f64;
type CGGlyph = u16;
type CTFontOrientation = u32;
type CTFontSymbolicTraits = u32;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CFRange {
    location: CFIndex,
    length: CFIndex,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGPoint {
    x: CGFloat,
    y: CGFloat,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGSize {
    width: CGFloat,
    height: CGFloat,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

const kCFStringEncodingUTF8: u32 = 0x0800_0100;
const kCTFontUIFontSystem: u32 = 2;
const kCTFontUIFontEmphasizedSystem: u32 = 3;
const kCTFontOrientationDefault: CTFontOrientation = 0;
const kCTFontTraitColorGlyphs: CTFontSymbolicTraits = 1 << 13;
const kCGImageAlphaNone: u32 = 0;
const kCGImageAlphaPremultipliedLast: u32 = 1;
const MAX_INTERNED_FACES: usize = 256;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFStringCreateWithCharacters(
        alloc: CFTypeRef,
        chars: *const u16,
        num_chars: CFIndex,
    ) -> CFTypeRef;
    fn CFStringGetLength(string: CFTypeRef) -> CFIndex;
    fn CFStringGetCString(
        string: CFTypeRef,
        buffer: *mut u8,
        buffer_size: CFIndex,
        encoding: u32,
    ) -> u8;
    fn CFDictionaryCreate(
        alloc: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: CFIndex,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFDictionaryGetValue(dict: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFArrayGetCount(array: CFTypeRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, idx: CFIndex) -> CFTypeRef;
    fn CFAttributedStringCreate(
        alloc: CFTypeRef,
        string: CFTypeRef,
        attributes: CFTypeRef,
    ) -> CFTypeRef;
}

#[link(name = "CoreText", kind = "framework")]
extern "C" {
    static kCTFontAttributeName: CFTypeRef;

    fn CTFontCreateUIFontForLanguage(ui_type: u32, size: CGFloat, language: CFTypeRef)
        -> CFTypeRef;
    fn CTFontCreateCopyWithAttributes(
        font: CFTypeRef,
        size: CGFloat,
        matrix: *const c_void,
        attributes: CFTypeRef,
    ) -> CFTypeRef;
    fn CTFontCopyPostScriptName(font: CFTypeRef) -> CFTypeRef;
    fn CTFontGetSize(font: CFTypeRef) -> CGFloat;
    fn CTFontGetSymbolicTraits(font: CFTypeRef) -> CTFontSymbolicTraits;
    fn CTFontGetBoundingRectsForGlyphs(
        font: CFTypeRef,
        orientation: CTFontOrientation,
        glyphs: *const CGGlyph,
        bounding_rects: *mut CGRect,
        count: CFIndex,
    ) -> CGRect;
    fn CTFontDrawGlyphs(
        font: CFTypeRef,
        glyphs: *const CGGlyph,
        positions: *const CGPoint,
        count: usize,
        context: CFTypeRef,
    );
    fn CTLineCreateWithAttributedString(attr_string: CFTypeRef) -> CFTypeRef;
    fn CTLineGetTypographicBounds(
        line: CFTypeRef,
        ascent: *mut CGFloat,
        descent: *mut CGFloat,
        leading: *mut CGFloat,
    ) -> f64;
    fn CTLineGetGlyphRuns(line: CFTypeRef) -> CFTypeRef;
    fn CTRunGetGlyphCount(run: CFTypeRef) -> CFIndex;
    fn CTRunGetAttributes(run: CFTypeRef) -> CFTypeRef;
    fn CTRunGetGlyphs(run: CFTypeRef, range: CFRange, buffer: *mut CGGlyph);
    fn CTRunGetPositions(run: CFTypeRef, range: CFRange, buffer: *mut CGPoint);
    fn CTRunGetAdvances(run: CFTypeRef, range: CFRange, buffer: *mut CGSize);
    fn CTRunGetStringIndices(run: CFTypeRef, range: CFRange, buffer: *mut CFIndex);
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGColorSpaceCreateDeviceGray() -> CFTypeRef;
    fn CGColorSpaceCreateDeviceRGB() -> CFTypeRef;
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CFTypeRef,
        bitmap_info: u32,
    ) -> CFTypeRef;
    fn CGContextSetAllowsAntialiasing(c: CFTypeRef, allows: bool);
    fn CGContextSetShouldAntialias(c: CFTypeRef, should: bool);
    fn CGContextSetAllowsFontSmoothing(c: CFTypeRef, allows: bool);
    fn CGContextSetShouldSmoothFonts(c: CFTypeRef, should: bool);
    fn CGContextSetGrayFillColor(c: CFTypeRef, gray: CGFloat, alpha: CGFloat);
    fn CGContextSetRGBFillColor(
        c: CFTypeRef,
        red: CGFloat,
        green: CGFloat,
        blue: CGFloat,
        alpha: CGFloat,
    );
}

/// RAII wrapper for any owned Core Foundation / Core Text / Core Graphics object.
struct OwnedCf(NonNull<c_void>);

impl OwnedCf {
    fn own(ptr: CFTypeRef) -> Option<Self> {
        NonNull::new(ptr.cast_mut()).map(Self)
    }

    #[allow(unsafe_code)]
    fn retain(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() {
            return None;
        }
        // SAFETY: `ptr` is a non-null live CF object borrowed from a parent CF container;
        // `CFRetain` increments its retain count and transfers ownership of that +1 ref to `OwnedCf`.
        let retained = unsafe { CFRetain(ptr) };
        Self::own(retained)
    }

    fn as_ptr(&self) -> CFTypeRef {
        self.0.as_ptr().cast_const()
    }
}

impl Drop for OwnedCf {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: `OwnedCf` holds exactly one owned retain count on a live CF object and releases it once.
        unsafe { CFRelease(self.0.as_ptr().cast_const()) };
    }
}

struct InternedFace {
    font: OwnedCf,
    is_color: bool,
    ps_name: String,
}

/// Session-owned Apple CoreText + CoreGraphics text shaper and glyph rasterizer (`P12`).
pub struct AppleCoreText {
    faces: Vec<InternedFace>,
    face_by_name: HashMap<String, u32>,
    gray_space: OwnedCf,
    rgb_space: OwnedCf,
}

impl AppleCoreText {
    #[allow(unsafe_code)]
    pub fn new() -> Self {
        // SAFETY: `CGColorSpaceCreateDeviceGray` and `CGColorSpaceCreateDeviceRGB` take no
        // arguments and return owned `CGColorSpaceRef` objects wrapped in `OwnedCf`.
        let gray_space =
            OwnedCf::own(unsafe { CGColorSpaceCreateDeviceGray() }).expect("CGColorSpaceGray");
        // SAFETY: see above.
        let rgb_space =
            OwnedCf::own(unsafe { CGColorSpaceCreateDeviceRGB() }).expect("CGColorSpaceRGB");
        Self {
            faces: Vec::new(),
            face_by_name: HashMap::new(),
            gray_space,
            rgb_space,
        }
    }

    /// Returns the number of interned font faces in this session.
    pub fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// Returns the PostScript name of an interned face, if present.
    pub fn face_name(&self, face_index: u32) -> Option<&str> {
        self.faces
            .get(face_index as usize)
            .map(|f| f.ps_name.as_str())
    }

    /// Shapes one UTF-8 line using CoreText (`CTLine`) with automatic font fallback
    /// (including `AppleColorEmoji`), returning an `ExglLine` in Y-down pixel coordinates.
    #[allow(unsafe_code)]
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
        let ui_kind = if bold {
            kCTFontUIFontEmphasizedSystem
        } else {
            kCTFontUIFontSystem
        };
        // SAFETY: `ui_kind` is a valid CoreText UI font constant; null language requests the
        // system UI font; returned `CTFontRef` is owned and wrapped in `OwnedCf`.
        let Some(base_font) = OwnedCf::own(unsafe {
            CTFontCreateUIFontForLanguage(ui_kind, f64::from(size), std::ptr::null())
        }) else {
            return ExglLine::default();
        };

        let utf16: Vec<u16> = text.encode_utf16().collect();
        let u16_to_utf8 = utf16_to_utf8_table(text, utf16.len());

        // SAFETY: `utf16` is a live slice of `utf16.len()` UTF-16 code units; `CFStringCreateWithCharacters`
        // copies the buffer and returns an owned `CFStringRef`.
        let Some(cf_str) = OwnedCf::own(unsafe {
            CFStringCreateWithCharacters(std::ptr::null(), utf16.as_ptr(), utf16.len() as CFIndex)
        }) else {
            return ExglLine::default();
        };

        // SAFETY: `kCTFontAttributeName` is a process-lifetime CoreText constant; `base_font` is
        // live for the duration of the `CFDictionaryCreate` call, which retains both key and value.
        let Some(attrs) = OwnedCf::own(unsafe {
            let keys = [kCTFontAttributeName];
            let values = [base_font.as_ptr()];
            CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        }) else {
            return ExglLine::default();
        };

        // SAFETY: `cf_str` and `attrs` are live CF objects; `CFAttributedStringCreate` returns an owned handle.
        let Some(attr_str) = OwnedCf::own(unsafe {
            CFAttributedStringCreate(std::ptr::null(), cf_str.as_ptr(), attrs.as_ptr())
        }) else {
            return ExglLine::default();
        };

        // SAFETY: `attr_str` is a live `CFAttributedStringRef`; `CTLineCreateWithAttributedString` returns an owned `CTLineRef`.
        let Some(line) =
            OwnedCf::own(unsafe { CTLineCreateWithAttributedString(attr_str.as_ptr()) })
        else {
            return ExglLine::default();
        };

        let mut ascent: CGFloat = 0.0;
        let mut descent: CGFloat = 0.0;
        let mut leading: CGFloat = 0.0;
        // SAFETY: `line` is a live `CTLineRef` and the three metric pointers are valid stack locals.
        let width = unsafe {
            CTLineGetTypographicBounds(line.as_ptr(), &mut ascent, &mut descent, &mut leading)
        };
        let ascent_f32 = (ascent as f32).max(size * 0.8);
        let descent_f32 = (descent as f32).max(0.0);
        let leading_f32 = (leading as f32).max(0.0);
        let line_h = (ascent_f32 + descent_f32 + leading_f32).max(size * 1.15);

        let mut runs = Vec::new();
        // SAFETY: `line` is live; `CTLineGetGlyphRuns` returns a borrowed `CFArrayRef` valid while `line` lives.
        let runs_arr = unsafe { CTLineGetGlyphRuns(line.as_ptr()) };
        if !runs_arr.is_null() {
            // SAFETY: `runs_arr` is a non-null `CFArrayRef` owned by `line`.
            let run_count = unsafe { CFArrayGetCount(runs_arr) }.max(0);
            for r_idx in 0..run_count {
                // SAFETY: `r_idx` is within `0..run_count` of `runs_arr`.
                let run_ptr = unsafe { CFArrayGetValueAtIndex(runs_arr, r_idx) };
                if run_ptr.is_null() {
                    continue;
                }
                // SAFETY: `run_ptr` is a live `CTRunRef` owned by `line`.
                let glyph_count = unsafe { CTRunGetGlyphCount(run_ptr) };
                if glyph_count <= 0 {
                    continue;
                }
                let n = glyph_count as usize;
                // SAFETY: `run_ptr` is live; `CTRunGetAttributes` returns a borrowed `CFDictionaryRef`.
                let run_attrs = unsafe { CTRunGetAttributes(run_ptr) };
                // SAFETY: `run_attrs` is checked non-null before `CFDictionaryGetValue` with `kCTFontAttributeName`.
                let font_ptr = if !run_attrs.is_null() {
                    unsafe { CFDictionaryGetValue(run_attrs, kCTFontAttributeName) }
                } else {
                    std::ptr::null()
                };
                let effective_font = if !font_ptr.is_null() {
                    font_ptr
                } else {
                    base_font.as_ptr()
                };
                let (face_index, is_color, run_size) = self.intern_font(effective_font, size);

                let all = CFRange {
                    location: 0,
                    length: 0,
                };
                let mut gids = vec![0u16; n];
                let mut positions = vec![CGPoint::default(); n];
                let mut advances = vec![CGSize::default(); n];
                let mut indices = vec![0isize; n];
                // SAFETY: `run_ptr` is a live `CTRunRef` with `n` glyphs and each destination buffer
                // has exact length `n`. Passing `CFRange { location: 0, length: 0 }` copies all `n` items.
                unsafe {
                    CTRunGetGlyphs(run_ptr, all, gids.as_mut_ptr());
                    CTRunGetPositions(run_ptr, all, positions.as_mut_ptr());
                    CTRunGetAdvances(run_ptr, all, advances.as_mut_ptr());
                    CTRunGetStringIndices(run_ptr, all, indices.as_mut_ptr());
                }

                let mut exgl_glyphs = Vec::with_capacity(n);
                let text_len_u32 = text.len() as u32;
                for i in 0..n {
                    let u16_idx = indices[i].clamp(0, utf16.len() as CFIndex) as usize;
                    let s0 = u16_to_utf8[u16_idx];
                    let s1 = if i + 1 < n {
                        let next_u16 = indices[i + 1].clamp(0, utf16.len() as CFIndex) as usize;
                        u16_to_utf8[next_u16].max(s0)
                    } else {
                        text_len_u32
                    }
                    .min(text_len_u32);
                    // CTLine positions are in CoreGraphics Y-up coordinates; negate Y for painter's Y-down canvas.
                    let gx = finite_or_zero(positions[i].x as f32);
                    let gy = finite_or_zero(-(positions[i].y as f32));
                    let adv = finite_or_zero(advances[i].width as f32).max(0.0);
                    exgl_glyphs.push(ExglGlyph {
                        gid: gids[i],
                        x: gx,
                        y: gy,
                        advance: adv,
                        source_start: s0,
                        source_end: s1,
                    });
                }

                runs.push(ExglRun {
                    face_index,
                    size_bits: run_size.to_bits(),
                    color_rgba: if is_color { 0xFFFF_FFFF } else { color_rgba },
                    decorations: if is_color { 0 } else { decorations },
                    glyphs: exgl_glyphs,
                });
            }
        }

        ExglLine {
            origin_x: 0.0,
            origin_y: 0.0,
            baseline: ascent_f32,
            used: finite_or_zero(width as f32).max(0.0),
            height: line_h,
            runs,
        }
    }

    /// Rasterizes one interned `(face_index, gid, size_bits)` glyph via CoreGraphics + CoreText
    /// into an `Alpha8` coverage bitmap or premultiplied `Rgba8` color bitmap.
    #[allow(unsafe_code)]
    pub fn rasterize(&mut self, face_index: u32, gid: u16, size_bits: u32) -> Option<GlyphBitmap> {
        let size_px = f32::from_bits(size_bits);
        if !size_px.is_finite() || size_px <= 0.0 {
            return None;
        }
        let face = self.faces.get(face_index as usize)?;
        let is_color = face.is_color;

        // Resize font copy only if requested size differs from the interned CTFont's point size.
        // SAFETY: `face.font` is a live `CTFontRef`.
        let current_size = unsafe { CTFontGetSize(face.font.as_ptr()) } as f32;
        let sized_copy: Option<OwnedCf> = if (current_size - size_px).abs() > 0.05 {
            // SAFETY: `face.font` is live; null matrix and null attributes create a sized copy owned by `OwnedCf`.
            OwnedCf::own(unsafe {
                CTFontCreateCopyWithAttributes(
                    face.font.as_ptr(),
                    f64::from(size_px),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            })
        } else {
            None
        };
        let font_ptr = sized_copy
            .as_ref()
            .map(OwnedCf::as_ptr)
            .unwrap_or_else(|| face.font.as_ptr());

        let glyph = [gid];
        let mut rect = CGRect::default();
        // SAFETY: `font_ptr` is a live `CTFontRef`; `glyph` and `rect` have length 1.
        unsafe {
            CTFontGetBoundingRectsForGlyphs(
                font_ptr,
                kCTFontOrientationDefault,
                glyph.as_ptr(),
                &mut rect,
                1,
            );
        }
        if !rect.origin.x.is_finite()
            || !rect.origin.y.is_finite()
            || !rect.size.width.is_finite()
            || !rect.size.height.is_finite()
            || rect.size.width <= 0.0
            || rect.size.height <= 0.0
        {
            return None;
        }

        // CoreGraphics bounding rect is Y-up (origin.y is bottom relative to baseline).
        // Add 1 px padding around the bounding box to avoid clipping antialiased edges.
        let x0 = rect.origin.x.floor() as i32 - 1;
        let y0 = rect.origin.y.floor() as i32 - 1;
        let x1 = (rect.origin.x + rect.size.width).ceil() as i32 + 1;
        let y1 = (rect.origin.y + rect.size.height).ceil() as i32 + 1;
        let w = (x1 - x0).clamp(1, MAX_GLYPH_DIM as i32) as usize;
        let h = (y1 - y0).clamp(1, MAX_GLYPH_DIM as i32) as usize;

        let bpp = if is_color { 4usize } else { 1usize };
        let bytes_per_row = w * bpp;
        let mut pixels = vec![0u8; bytes_per_row * h];

        let (space, bitmap_info) = if is_color {
            (self.rgb_space.as_ptr(), kCGImageAlphaPremultipliedLast)
        } else {
            (self.gray_space.as_ptr(), kCGImageAlphaNone)
        };

        // SAFETY: `pixels` is a zero-initialized mutable buffer of `bytes_per_row * h` bytes,
        // kept alive and unmoved until `ctx` is dropped at the end of this scope; `space` is a live `CGColorSpaceRef`.
        let ctx = OwnedCf::own(unsafe {
            CGBitmapContextCreate(
                pixels.as_mut_ptr().cast::<c_void>(),
                w,
                h,
                8,
                bytes_per_row,
                space,
                bitmap_info,
            )
        })?;

        let draw_pos = [CGPoint {
            x: f64::from(-x0),
            y: f64::from(-y0),
        }];
        // SAFETY: `ctx` is a live `CGContextRef` backed by `pixels`, `font_ptr` is a live `CTFontRef`,
        // and `glyph`/`draw_pos` each have length 1.
        unsafe {
            CGContextSetAllowsAntialiasing(ctx.as_ptr(), true);
            CGContextSetShouldAntialias(ctx.as_ptr(), true);
            CGContextSetAllowsFontSmoothing(ctx.as_ptr(), false);
            CGContextSetShouldSmoothFonts(ctx.as_ptr(), false);
            if is_color {
                CGContextSetRGBFillColor(ctx.as_ptr(), 1.0, 1.0, 1.0, 1.0);
            } else {
                CGContextSetGrayFillColor(ctx.as_ptr(), 1.0, 1.0);
            }
            CTFontDrawGlyphs(font_ptr, glyph.as_ptr(), draw_pos.as_ptr(), 1, ctx.as_ptr());
        }
        drop(ctx);

        // In CGBitmapContext, row 0 in memory is the TOP edge (`y = y1` in CG Y-up coords)
        // and row `h - 1` is the BOTTOM edge (`y = y0`). Thus the top of the bitmap is
        // `y1` pixels above the baseline -> `bearing_y = y1`, matching painter's
        // `sy = base_y + g.y - bearing_y`!
        let bearing_x = x0.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let bearing_y = y1.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;

        Some(GlyphBitmap {
            width: w as u32,
            height: h as u32,
            bearing_x,
            bearing_y,
            format: if is_color {
                GlyphFormat::Rgba8
            } else {
                GlyphFormat::Alpha8
            },
            pixels,
        })
    }

    #[allow(unsafe_code)]
    fn intern_font(&mut self, font_ptr: CFTypeRef, fallback_size: f32) -> (u32, bool, f32) {
        let ps_name = postscript_name(font_ptr);
        // SAFETY: `font_ptr` is a live `CTFontRef`.
        let actual_size = unsafe { CTFontGetSize(font_ptr) } as f32;
        let run_size = if actual_size.is_finite() && actual_size > 0.0 {
            actual_size
        } else {
            fallback_size
        };
        if let Some(&idx) = self.face_by_name.get(&ps_name) {
            let is_color = self.faces[idx as usize].is_color;
            return (idx, is_color, run_size);
        }
        // SAFETY: `font_ptr` is a live `CTFontRef`.
        let traits = unsafe { CTFontGetSymbolicTraits(font_ptr) };
        let is_color = (traits & kCTFontTraitColorGlyphs) != 0
            || ps_name.to_ascii_lowercase().contains("emoji");
        if self.faces.len() >= MAX_INTERNED_FACES {
            return (0, self.faces[0].is_color, run_size);
        }
        let Some(owned) = OwnedCf::retain(font_ptr) else {
            return (0, is_color, run_size);
        };
        let idx = self.faces.len() as u32;
        self.face_by_name.insert(ps_name.clone(), idx);
        self.faces.push(InternedFace {
            font: owned,
            is_color,
            ps_name,
        });
        (idx, is_color, run_size)
    }
}

#[allow(unsafe_code)]
fn postscript_name(font_ptr: CFTypeRef) -> String {
    // SAFETY: `font_ptr` is a live `CTFontRef`; `CTFontCopyPostScriptName` returns an owned `CFStringRef` or null.
    let Some(cf_name) = OwnedCf::own(unsafe { CTFontCopyPostScriptName(font_ptr) }) else {
        return String::from("system");
    };
    // SAFETY: `cf_name` is a live `CFStringRef`.
    let units = unsafe { CFStringGetLength(cf_name.as_ptr()) }.max(0) as usize;
    let mut buf = vec![0u8; units * 4 + 1];
    // SAFETY: `cf_name` is a live `CFStringRef` and `buf` has capacity `buf.len()`.
    let ok = unsafe {
        CFStringGetCString(
            cf_name.as_ptr(),
            buf.as_mut_ptr(),
            buf.len() as CFIndex,
            kCFStringEncodingUTF8,
        )
    };
    if ok == 0 {
        return String::from("system");
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(0);
    String::from_utf8_lossy(&buf[..nul]).into_owned()
}

fn utf16_to_utf8_table(text: &str, utf16_len: usize) -> Vec<u32> {
    let mut table = vec![text.len() as u32; utf16_len + 1];
    let mut u16_pos = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        let units = ch.len_utf16();
        for k in 0..units {
            if u16_pos + k <= utf16_len {
                table[u16_pos + k] = byte_idx as u32;
            }
        }
        u16_pos += units;
    }
    table[utf16_len] = text.len() as u32;
    table
}

fn finite_or_zero(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}
