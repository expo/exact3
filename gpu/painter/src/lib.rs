//! Canvas draw lists and sparse analytic coverage (LLP 1187 D5).
#![forbid(unsafe_code)]
mod clip;
mod gpu;
mod path;
mod raster;
mod resources;
mod shaders;
mod stroke;
pub use {
    clip::*,
    gpu::*,
    path::*,
    raster::*,
    shaders::{PAINTER_WGSL, vertex_layout},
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompositeOp {
    SourceOver,
    DestinationOut,
    Copy,
}
#[derive(Clone, Debug)]
pub enum PainterCommand {
    Save,
    Restore,
    Clip {
        path: Path,
        rule: FillRule,
        transform: Transform,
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
    pub fn fill(
        &mut self,
        path: Path,
        rule: FillRule,
        transform: Transform,
        color: Color,
        alpha: f32,
        op: CompositeOp,
    ) {
        self.0.push(PainterCommand::Fill {
            path,
            rule,
            transform,
            color,
            alpha,
            op,
        })
    }
    pub fn stroke(
        &mut self,
        path: Path,
        style: StrokeStyle,
        transform: Transform,
        color: Color,
        alpha: f32,
        op: CompositeOp,
    ) {
        self.0.push(PainterCommand::Stroke {
            path,
            style,
            transform,
            color,
            alpha,
            op,
        })
    }
    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        self.fill(
            Path::rect(x, y, w, h),
            FillRule::NonZero,
            Transform::identity(),
            color,
            1.,
            CompositeOp::SourceOver,
        )
    }
    pub fn stroke_rect(&mut self, rect: [f32; 4], style: StrokeStyle, color: Color) {
        self.stroke_shape(Path::rect(rect[0], rect[1], rect[2], rect[3]), style, color)
    }
    pub fn fill_round_rect(&mut self, [x, y, w, h]: [f32; 4], radii: [f32; 4], color: Color) {
        self.fill(
            Path::round_rect(x, y, w, h, radii),
            FillRule::NonZero,
            Transform::identity(),
            color,
            1.,
            CompositeOp::SourceOver,
        )
    }
    pub fn stroke_round_rect(
        &mut self,
        [x, y, w, h]: [f32; 4],
        radii: [f32; 4],
        style: StrokeStyle,
        color: Color,
    ) {
        self.stroke_shape(Path::round_rect(x, y, w, h, radii), style, color)
    }
    fn stroke_shape(&mut self, path: Path, style: StrokeStyle, color: Color) {
        self.stroke(
            path,
            style,
            Transform::identity(),
            color,
            1.,
            CompositeOp::SourceOver,
        )
    }
    pub fn clip_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.clip(
            Path::rect(x, y, w, h),
            FillRule::NonZero,
            Transform::identity(),
        )
    }
}
