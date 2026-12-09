//! Optional per-view pixel-art rules, projection and shader hooks.

use crate::{refusal, shader, Fault2d, Kind2d, SyncState};
use exact_game_core::math::Vec3;
use exact_game_render_core::{Changes, Placed, Records, Registrar, Reported, ViewMath};

/// View-wide pixel-art rules. Every rule is off until its builder is called.
#[derive(Clone, Debug, PartialEq)]
pub struct PixelArt {
    pub(crate) virtual_size: [u32; 2],
    pub(crate) integer_scale: Option<[u8; 4]>,
    pub(crate) snapping: bool,
    pub(crate) parallax: Vec<(i16, f32)>,
}

impl PixelArt {
    pub fn new(virtual_size: [u32; 2]) -> Self {
        Self {
            virtual_size,
            integer_scale: None,
            snapping: false,
            parallax: Vec::new(),
        }
    }

    pub fn integer_scale(mut self, bars: [u8; 4]) -> Self {
        self.integer_scale = Some(bars);
        self
    }

    pub fn snapping(mut self) -> Self {
        self.snapping = true;
        self
    }

    pub fn parallax(mut self, layer: i16, factor: f32) -> Self {
        if !factor.is_finite() {
            refusal::parallax(layer.into(), factor);
        }
        if self.parallax.iter().any(|(held, _)| *held == layer) {
            refusal::parallax_twice(layer.into());
        }
        self.parallax.push((layer, factor));
        self
    }

    /// Attaches this grid, integer scale, bars and snapping rule to one view.
    pub fn attach(
        &self,
        renderer: &mut exact_game_render_core::Renderer,
        view: exact_game_core::ViewId,
    ) {
        renderer.pixel_view(
            view,
            self.virtual_size,
            self.integer_scale.is_some(),
            self.integer_scale.unwrap_or([0, 0, 0, 255]),
            self.snapping,
        );
    }
}
pub(crate) struct PixelState {
    options: PixelArt,
}

impl PixelState {
    pub(crate) fn new(options: PixelArt) -> Self {
        Self { options }
    }
    fn write_view(view: &ViewMath, out: &mut [u8]) {
        let camera = view.camera_translation();
        for (at, value) in [camera.x, camera.y, 0.0].into_iter().enumerate() {
            out[at * 4..at * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        out[12..16].copy_from_slice(&u32::from(view.snapping()).to_le_bytes());
    }

    #[cfg(debug_assertions)]
    fn write_view_z(view: &ViewMath, out: &mut [u8]) {
        Self::write_view(view, out);
        out[8..12].copy_from_slice(&view.camera_translation().z.to_le_bytes());
    }
}

impl Kind2d for PixelState {
    fn register(
        &mut self,
        r: &mut Registrar<'_>,
        _: &mut shader::Parts,
        faults: u32,
        _: bool,
    ) -> bool {
        let allow_integer = !crate::has_fault(faults, Fault2d::FractionalScale);
        let allow_snapping = !crate::has_fault(faults, Fault2d::BilinearPlacement);
        let write = Self::write_view;
        #[cfg(debug_assertions)]
        let write = if crate::has_fault(faults, Fault2d::ParallaxZ) {
            Self::write_view_z
        } else {
            write
        };
        r.shader_part(5, &[]);
        r.pixel_view(
            self.options.virtual_size,
            allow_integer,
            allow_snapping,
            Some((5, 16, write)),
        );
        false
    }

    #[cfg(not(exact_baked_shaders))]
    fn patch_shader(&self, wgsl: String, faults: u32) -> String {
        shader::patch_pixel(wgsl, !crate::has_fault(faults, Fault2d::BilinearPlacement))
    }

    fn sync(
        &mut self,
        _: &mut SyncState<'_>,
        _: Option<&dyn Kind2d>,
        _: &Changes<'_>,
        _: &mut Records<'_>,
    ) {
    }

    fn parallax(&self, layer: i16, faults: u32) -> f32 {
        if crate::has_fault(faults, Fault2d::NoParallax) {
            return 1.0;
        }
        self.options
            .parallax
            .iter()
            .find(|(held, _)| *held == layer)
            .map_or(1.0, |(_, factor)| *factor)
    }

    fn report(
        &self,
        view: &ViewMath,
        out: &mut Reported<'_>,
        layers: Option<&dyn crate::layers::Pictures>,
    ) -> bool {
        match layers {
            Some(layers) => layers.report(view, out, true),
            None => report(view, out, &()),
        }
        true
    }
}

pub(crate) fn report<S: crate::report::Sample>(
    view: &ViewMath,
    out: &mut Reported<'_>,
    source: &S,
) {
    out.each(|posed| place_one(view, posed, source));
}

pub(crate) fn place_one<S: crate::report::Sample + ?Sized>(
    view: &ViewMath,
    posed: &exact_game_render_core::Posed<'_>,
    source: &S,
) -> Option<Placed> {
    let ([x0, y0, x1, y1], layer, tint, factor) = source.bounds(posed)?;
    let anchor = posed.pose.transform(Vec3::ZERO);
    let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for [lx, ly] in [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] {
        let world = posed.pose.transform(Vec3::new(lx, ly, 0.0));
        let [x, y, _] = view.project_2d(world, anchor, factor, true, false)?;
        rect = [
            rect[0].min(x),
            rect[1].min(y),
            rect[2].max(x),
            rect[3].max(y),
        ];
    }
    let center = Vec3::new((x0 + x1) * 0.5, (y0 + y1) * 0.5, 0.0);
    let depth = view.project_2d(posed.pose.transform(center), anchor, factor, true, false)?[2];
    Some(Placed::new(rect, depth).layer(layer).tint(tint))
}
