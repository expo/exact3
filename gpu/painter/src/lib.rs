//! Canvas draw lists and sparse analytic coverage (LLP 1187 D5).
#![forbid(unsafe_code)]
mod blur;
mod clip;
mod destination;
mod encode;
mod glyph;
mod gpu;
mod gpu_blur;
mod path;
mod raster;
mod resources;
mod shaders;
mod stroke;
#[cfg(not(exact_baked_shaders))]
pub use shaders::{BLUR_WGSL, DESTINATION_WGSL, GLYPH_WGSL, PAINTER_WGSL};
pub use {
    blur::{BLUR_SAMPLES, blur_samples},
    clip::*,
    destination::{Budget, COPY_BUDGET, SCRATCH},
    glyph::{
        CachedGlyph, EXGL_DECO_LINE_THROUGH, EXGL_DECO_UNDERLINE, EXGL_FLAG_RTL, EXGL_MAGIC,
        EXGL_MAX_VERSION, EXGL_MIN_VERSION, ExglDoc, ExglGlyph, ExglLine, ExglRun, GLYPH_ATLAS_DIM,
        GlyphAtlasCache, GlyphBitmap, GlyphFormat, GlyphKey, GlyphRasterizer, GlyphUpload,
        decode_exgl, encode_exgl_v3,
    },
    gpu::*,
    gpu_blur::{BLUR_MAX_RADIUS, BLUR_TILE_DIM, BLUR_UNIFORM_STRIDE, gaussian_weights},
    path::*,
    raster::*,
    shaders::vertex_layout,
    stroke::stroke_within,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillRule {
    NonZero,
    EvenOdd,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineCap {
    Butt,
    Round,
    Square,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineJoin {
    Miter,
    Round,
    Bevel,
}
#[derive(Clone, Copy, Debug)]
pub struct StrokeStyle {
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter_limit: f32,
}
impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            width: 1.,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 10.,
        }
    }
}
/// Canvas 2D's operators. Those to `DestinationAtop` are fixed-function
/// blends; `Copy` and the four from `SourceIn` are unbounded: they replace
/// what the clip admits outside the shape with the transparent source. The
/// others change only pixels the shape covers; those from `Multiply` read
/// the destination's colour in the shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompositeOp {
    SourceOver,
    DestinationOut,
    Copy,
    SourceAtop,
    DestinationOver,
    Lighter,
    Xor,
    Screen,
    SourceIn,
    SourceOut,
    DestinationIn,
    DestinationAtop,
    Multiply,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}
impl CompositeOp {
    /// Operators whose transparent source clears the destination.
    pub fn unbounded(self) -> bool {
        self == Self::Copy
            || (Self::SourceIn as u32..=Self::DestinationAtop as u32).contains(&(self as u32))
    }
}
#[derive(Clone, Debug)]
pub enum PainterCommand {
    Save,
    Restore,
    /// A device-space path, shared between draws, with its colour.
    Draw {
        path: std::sync::Arc<Path>,
        rule: FillRule,
        ink: Ink,
        op: CompositeOp,
    },
    Clip {
        path: Path,
        rule: FillRule,
        transform: Transform,
    },
    /// A device-space path's coverage blurred by a Gaussian of deviation
    /// `sigma` pixels, drawn `source-over`: a shadow.
    Blurred {
        path: std::sync::Arc<Path>,
        rule: FillRule,
        ink: Ink,
        sigma: f32,
    },
    Fill {
        path: Path,
        rule: FillRule,
        transform: Transform,
        color: Color,
        alpha: f32,
        op: CompositeOp,
    },
    Stroke {
        path: Path,
        style: StrokeStyle,
        transform: Transform,
        color: Color,
        alpha: f32,
        op: CompositeOp,
    },
    /// Positioned glyph runs decoded from EXGL v1-v3, rendered through the dual-atlas glyph cache.
    GlyphRuns {
        origin: [f32; 2],
        doc: ExglDoc,
        default_color: Color,
    },
    /// Tiled GPU two-pass separable Gaussian blur over a canvas rectangle, with optional tint overlay.
    BlurRect {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        sigma: f32,
        tint: Option<Color>,
    },
}
#[derive(Clone, Debug, Default)]
pub struct PaintList(pub Vec<PainterCommand>);
impl PaintList {
    pub fn save(&mut self) {
        self.0.push(PainterCommand::Save)
    }
    pub fn restore(&mut self) {
        self.0.push(PainterCommand::Restore)
    }
    pub fn clip(&mut self, path: Path, rule: FillRule, transform: Transform) {
        self.0.push(PainterCommand::Clip {
            path,
            rule,
            transform,
        })
    }
    pub fn glyph_doc(&mut self, origin: [f32; 2], doc: ExglDoc, default_color: Color) {
        self.0.push(PainterCommand::GlyphRuns {
            origin,
            doc,
            default_color,
        })
    }
    pub fn blur_rect(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        sigma: f32,
        tint: Option<Color>,
    ) {
        self.0.push(PainterCommand::BlurRect {
            x,
            y,
            width,
            height,
            sigma,
            tint,
        })
    }
}
