//! Optional per-view pixel-art runtime, linked only when a producer registers it.

use crate::frame::ScheduledPass;
use crate::gpu::whole;
use crate::gpu::{Gpu, Writer};
use crate::poses::ViewKey;
use crate::producer::{PixelView, Role};
use crate::view::ViewMath;
use crate::{RenderFault, Renderer};
use exact_game_core::data::refusal::Fragment;
use exact_game_core::{Camera, ViewId};
use exact_gpu_device::{
    BindGroup, BindGroupLayout, Binding, BindingKind, BindingLayout, Buffer, BufferUsage,
    ColorTarget, Command, Compare, Cull, DepthState, Format, FrontFace, Handle, PassDesc,
    PipelineDesc, Rect, RenderPipeline, SampleCount, Scalar, ShaderModule, Span, Stages,
    StencilState, Topology, Viewport,
};

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
#[cfg(debug_assertions)]
use std::{cell::Cell, rc::Rc};

pub(crate) type UniformWrite = fn(&ViewMath, &mut [u8]);
pub(crate) type PixelInit = fn(usize, PixelConfig, &mut Option<Box<dyn PixelHook>>);

impl PixelView {
    fn check_extent(self, [width, height]: [u32; 2]) -> Result<(), Fragment> {
        let [cols, rows] = self.virtual_size;
        if self.integer_scale && (width < cols || height < rows) {
            return Err(crate::refusal::pixel_fit(cols, rows, width, height));
        }
        Ok(())
    }

    pub(crate) fn viewport(self, [width, height]: [u32; 2]) -> [u32; 4] {
        if !self.integer_scale {
            return [0, 0, width, height];
        }
        let [cols, rows] = self.virtual_size;
        if let Err(refusal) = self.check_extent([width, height]) {
            crate::refusal::raise_pixel_fit(refusal);
        }
        let scale = (width / cols).min(height / rows);
        let (w, h) = (cols * scale, rows * scale);
        [(width - w) / 2, (height - h) / 2, w, h]
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PixelConfig {
    pub allow_integer_scale: bool,
    pub allow_snapping: bool,
    pub uniform: Option<(u32, usize, UniformWrite)>,
}

pub(crate) fn install_pixel(
    producer: usize,
    cfg: PixelConfig,
    slot: &mut Option<Box<dyn PixelHook>>,
) {
    if slot.is_some() {
        crate::refusal::pixel_twice();
    }
    *slot = Some(Box::new(PixelRuntime::new(
        producer,
        cfg.allow_integer_scale,
        cfg.allow_snapping,
        cfg.uniform,
    )));
}

/// The pixel clear's module, outside the producer list.
#[cfg(exact_baked_shaders)]
pub(crate) const CLEAR: &str = "";
#[cfg(not(exact_baked_shaders))]
pub(crate) const CLEAR: &str = r#"struct Clear { colour: vec4f }
@group(0) @binding(0) var<uniform> clear: Clear;
@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(p[i], 0.0, 1.0);
}
@fragment fn fragment() -> @location(0) vec4f { return clear.colour; }
"#;

pub(crate) trait PixelHook: 'static {
    /// Replaces the view's grid; refuses, keeping the grid it had, one the
    /// view's known `extent` cannot fit.
    fn attach(
        &mut self,
        view: ViewId,
        grid: ([u32; 2], bool, [u8; 4], bool),
        extent: Option<[u32; 2]>,
    ) -> bool;
    fn config(&self, view: ViewId) -> PixelView;
    /// Whether pass `n` draws on the grid's viewport.
    fn raster(&self, passes: &[ScheduledPass], n: usize, view_matrix: &[f32; 16]) -> bool;
    fn check_extent(&self, view: ViewId, pixels: [u32; 2]) -> Result<(), Fragment>;
    fn forget(&mut self, view: ViewId);
    #[cfg(debug_assertions)]
    fn comparisons(&self) -> usize;
    #[cfg(debug_assertions)]
    fn probes(&self) -> usize;
    fn rebuild(&mut self);
    fn make_uniform(
        &mut self,
        gpu: &mut Gpu,
        w: &mut Writer,
        producer: usize,
        entries: &mut Vec<BindingLayout>,
    );
    fn bind_uniform(&self, producer: usize, entries: &mut Vec<Binding>);
    fn view_math(
        &self,
        pixel: PixelView,
        now: &Camera,
        before: Option<&Camera>,
        pixels: [u32; 2],
        phase: f32,
    ) -> ViewMath;
    fn prepare_frame(&mut self, w: &mut Writer, math: &ViewMath);
    fn check_viewports(
        &self,
        pixel: PixelView,
        passes: &[ScheduledPass],
        pixels: [u32; 2],
        view_matrix: &[f32; 16],
    );
    fn adjust_clear(
        &self,
        pixel: PixelView,
        passes: &[ScheduledPass],
        n: usize,
        clear: &mut Option<[f32; 4]>,
    );
    fn begin_pass(
        &mut self,
        pixel: PixelView,
        gpu: &mut Gpu,
        w: &mut Writer,
        extent: [u32; 2],
        schedule: (&[ScheduledPass], usize, &[f32; 16]),
        attachment: (PassDesc, SampleCount),
    );
}

type ClearKey = (Format, SampleCount, bool);

struct PixelClear {
    pipelines: Vec<(ClearKey, Handle<RenderPipeline>)>,
    layout: exact_gpu_device::Handle<BindGroupLayout>,
    uniforms: Vec<(
        exact_gpu_device::Handle<Buffer>,
        exact_gpu_device::Handle<BindGroup>,
    )>,
}

fn pixel_scene(pass: &ScheduledPass) -> bool {
    matches!(pass.name, "post.scene" | "post.depth")
        || (pass.post.is_none()
            && pass.role == Role::Color
            && matches!(pass.target, crate::frame::PassTarget::View))
}

fn pixel_raster(passes: &[ScheduledPass], n: usize, view_matrix: &[f32; 16]) -> bool {
    let pass = &passes[n];
    if pixel_scene(pass) {
        return true;
    }
    if pass.color_only {
        return false;
    }
    // A pass that writes depth, colour or not, rasters as the pixel scene that
    // loads it: the passes that may are those before the next that clears it.
    let depth = pass.depth_from.unwrap_or(pass.target);
    let source = |other: &ScheduledPass| other.depth_from.unwrap_or(other.target);
    passes[n + 1..]
        .iter()
        .take_while(|other| other.color_only || !other.clear_depth || source(other) != depth)
        .any(|scene| {
            scene.camera.resolve(view_matrix) == pass.camera.resolve(view_matrix)
                && pixel_scene(scene)
                && !scene.color_only
                && !scene.clear_depth
                && source(scene) == depth
        })
}

#[derive(Eq)]
struct PixelKey {
    id: ViewId,
    #[cfg(debug_assertions)]
    comparisons: Option<Rc<Cell<usize>>>,
}

impl PixelKey {
    fn new(id: ViewId) -> Self {
        Self {
            id,
            #[cfg(debug_assertions)]
            comparisons: None,
        }
    }
}

impl Hash for PixelKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.0.hash(state);
    }
}

impl PartialEq for PixelKey {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(debug_assertions)]
        if let Some(count) = self.comparisons.as_ref().or(other.comparisons.as_ref()) {
            count.set(count.get() + 1);
        }
        self.id == other.id
    }
}

impl Renderer {
    /// Checks the proposed target extent against the view's configured pixel grid.
    #[doc(hidden)]
    pub fn check_view_pixels(&self, view: ViewId, pixels: [u32; 2]) -> Result<(), Fragment> {
        if let Some(pixel) = self.pixel.as_ref().filter(|_| {
            self.seats
                .get(ViewKey(view))
                .is_some_and(|seat| seat.has_pixel)
        }) {
            pixel.check_extent(view, pixels)?;
        }
        Ok(())
    }

    /// Attaches one virtual pixel grid to one view.
    #[doc(hidden)]
    pub fn pixel_view(
        &mut self,
        view: ViewId,
        virtual_size: [u32; 2],
        integer_scale: bool,
        bars: [u8; 4],
        snapping: bool,
    ) {
        let asleep = self.fault(RenderFault::PixelOptionsAsleep);
        let Some(pixel) = &mut self.pixel else {
            crate::refusal::pixel_missing();
        };
        let key = ViewKey(view);
        let extent = self
            .seats
            .get(key)
            .map(|seat| seat.pixels)
            .filter(|pixels| !pixels.contains(&0));
        let grid = (virtual_size, integer_scale, bars, snapping);
        let changed = pixel.attach(view, grid, extent);
        if let Some(seat) = self.seats.get_mut(key) {
            seat.has_pixel = true;
            if changed && !asleep {
                seat.epoch = seat.epoch.wrapping_add(1);
            }
        } else {
            let mut seat = crate::renderer::Seat::default();
            seat.has_pixel = true;
            self.seats.set(key, seat);
        }
    }
}

#[cfg(debug_assertions)]
impl Renderer {
    /// Key comparisons made when looking up pixel settings.
    #[doc(hidden)]
    pub fn pixel_view_comparisons(&self) -> usize {
        self.pixel.as_ref().map_or(0, |pixel| pixel.comparisons())
    }

    /// Lookups in the optional pixel map, including misses.
    #[doc(hidden)]
    pub fn pixel_view_probes(&self) -> usize {
        self.pixel.as_ref().map_or(0, |pixel| pixel.probes())
    }
}

pub(crate) struct PixelRuntime {
    producer: usize,
    allow_integer_scale: bool,
    allow_snapping: bool,
    views: HashMap<PixelKey, PixelView>,
    #[cfg(debug_assertions)]
    comparisons: Rc<Cell<usize>>,
    #[cfg(debug_assertions)]
    probes: Cell<usize>,
    uniform: Option<(u32, usize, UniformWrite)>,
    uniform_buffer: Option<exact_gpu_device::Handle<Buffer>>,
    clear: Option<PixelClear>,
}

impl PixelRuntime {
    pub(crate) fn new(
        producer: usize,
        allow_integer_scale: bool,
        allow_snapping: bool,
        uniform: Option<(u32, usize, UniformWrite)>,
    ) -> Self {
        Self {
            producer,
            allow_integer_scale,
            allow_snapping,
            views: HashMap::new(),
            #[cfg(debug_assertions)]
            comparisons: Rc::default(),
            #[cfg(debug_assertions)]
            probes: Cell::default(),
            uniform,
            uniform_buffer: None,
            clear: None,
        }
    }

    fn make_clear(
        &mut self,
        gpu: &mut Gpu,
        w: &mut Writer,
        key: ClearKey,
    ) -> Handle<RenderPipeline> {
        let (format, samples, depth) = key;
        let layout = if let Some(clear) = &self.clear {
            clear.layout
        } else {
            let layout = gpu.handle();
            w.push(Command::CreateBindGroupLayout(
                layout,
                vec![BindingLayout {
                    binding: 0,
                    visibility: Stages::Fragment,
                    kind: BindingKind::Uniform,
                }],
            ));
            layout
        };
        let pipeline_layout = gpu.handle();
        w.push(Command::CreatePipelineLayout(pipeline_layout, vec![layout]));
        let shader: exact_gpu_device::Handle<ShaderModule> = gpu.handle();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let key = gpu.pixel_key;
            gpu.module(w, shader, CLEAR, key);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let source = w.arena(CLEAR.as_bytes());
            w.push(Command::CreateShaderModule(
                shader,
                source,
                exact_gpu_device::Capabilities::default(),
            ));
        }
        let pipeline = gpu.handle();
        let vertex_entry = w.arena(b"vertex");
        let fragment_entry = w.arena(b"fragment");
        w.push(Command::CreateRenderPipeline(
            pipeline,
            PipelineDesc {
                layout: pipeline_layout,
                shader,
                vertex_entry,
                fragment_entry: Some(fragment_entry),
                vertices: Vec::new(),
                targets: vec![ColorTarget {
                    format,
                    blend: None,
                    write_mask: 15,
                }],
                depth: depth.then_some(DepthState {
                    format: Format::Depth32Float,
                    write: false,
                    compare: Compare::Always,
                    stencil: StencilState::default(),
                    bias_constant: 0,
                    bias_slope: Scalar::new(0.0),
                }),
                topology: Topology::TriangleList,
                strip_index: None,
                samples,
                cull: Cull::None,
                front: FrontFace::Ccw,
            },
        ));
        let clear = self.clear.get_or_insert_with(|| PixelClear {
            pipelines: Vec::new(),
            layout,
            uniforms: Vec::new(),
        });
        clear.pipelines.push((key, pipeline));
        pipeline
    }

    fn prepare_clear(
        &mut self,
        gpu: &mut Gpu,
        w: &mut Writer,
        key: ClearKey,
        pass: usize,
        colour: [f32; 4],
    ) -> (Handle<RenderPipeline>, Handle<BindGroup>) {
        let pipeline = self
            .clear
            .as_ref()
            .and_then(|clear| clear.pipelines.iter().find(|p| p.0 == key).map(|p| p.1))
            .unwrap_or_else(|| self.make_clear(gpu, w, key));
        let clear = self.clear.as_mut().expect("pixel clear prepared");
        while clear.uniforms.len() <= pass {
            let uniform = gpu.buffer(w, 16, BufferUsage::UNIFORM);
            let group = gpu.handle();
            w.push(Command::CreateBindGroup(
                group,
                clear.layout,
                vec![whole(0, uniform, 16)],
            ));
            clear.uniforms.push((uniform, group));
        }
        let (uniform, group) = clear.uniforms[pass];
        let mut bytes = [0u8; 16];
        for (at, value) in colour.into_iter().enumerate() {
            bytes[at * 4..at * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        w.write(uniform, 0, &bytes);
        (pipeline, group)
    }
}

impl PixelHook for PixelRuntime {
    fn attach(
        &mut self,
        view: ViewId,
        (virtual_size, integer_scale, bars, snapping): ([u32; 2], bool, [u8; 4], bool),
        extent: Option<[u32; 2]>,
    ) -> bool {
        if virtual_size.contains(&0) {
            crate::refusal::pixel_virtual(virtual_size[0], virtual_size[1]);
        }
        let pixel = PixelView {
            virtual_size,
            integer_scale: integer_scale && self.allow_integer_scale,
            bars,
            snapping: snapping && self.allow_snapping,
        };
        if let Some(Err(refusal)) = extent.map(|extent| pixel.check_extent(extent)) {
            crate::refusal::raise_pixel_fit(refusal);
        }
        self.views.insert(PixelKey::new(view), pixel) != Some(pixel)
    }

    fn raster(&self, passes: &[ScheduledPass], n: usize, view_matrix: &[f32; 16]) -> bool {
        pixel_raster(passes, n, view_matrix)
    }

    fn config(&self, view: ViewId) -> PixelView {
        #[cfg(debug_assertions)]
        self.probes.set(self.probes.get() + 1);
        let key = PixelKey {
            id: view,
            #[cfg(debug_assertions)]
            comparisons: Some(Rc::clone(&self.comparisons)),
        };
        *self.views.get(&key).expect("a pixel view has a grid")
    }

    fn check_extent(&self, view: ViewId, pixels: [u32; 2]) -> Result<(), Fragment> {
        self.config(view).check_extent(pixels)
    }

    fn forget(&mut self, view: ViewId) {
        self.views.remove(&PixelKey::new(view));
    }

    #[cfg(debug_assertions)]
    fn comparisons(&self) -> usize {
        self.comparisons.get()
    }

    #[cfg(debug_assertions)]
    fn probes(&self) -> usize {
        self.probes.get()
    }

    fn rebuild(&mut self) {
        self.clear = None;
        self.uniform_buffer = None;
    }

    fn make_uniform(
        &mut self,
        gpu: &mut Gpu,
        w: &mut Writer,
        producer: usize,
        entries: &mut Vec<BindingLayout>,
    ) {
        let Some((binding, bytes, _)) = self.uniform.filter(|_| producer == self.producer) else {
            return;
        };
        entries.push(BindingLayout {
            binding,
            visibility: Stages::Vertex,
            kind: BindingKind::Uniform,
        });
        self.uniform_buffer = Some(gpu.buffer(w, bytes as u64, BufferUsage::UNIFORM));
    }

    fn bind_uniform(&self, producer: usize, entries: &mut Vec<Binding>) {
        let (Some((binding, bytes, _)), Some(buffer)) = (
            self.uniform.filter(|_| producer == self.producer),
            self.uniform_buffer,
        ) else {
            return;
        };
        entries.push(whole(binding, buffer, bytes as u64));
    }

    fn view_math(
        &self,
        pixel: PixelView,
        now: &Camera,
        before: Option<&Camera>,
        pixels: [u32; 2],
        phase: f32,
    ) -> ViewMath {
        ViewMath::new_pixel::<0>(now, before, pixels, phase, Some(pixel))
    }

    fn prepare_frame(&mut self, w: &mut Writer, math: &ViewMath) {
        if let (Some((_, size, write)), Some(buffer)) = (self.uniform, self.uniform_buffer) {
            let mut bytes = vec![0u8; size];
            write(math, &mut bytes);
            w.write(buffer, 0, &bytes);
        }
    }

    fn check_viewports(
        &self,
        pixel: PixelView,
        passes: &[ScheduledPass],
        pixels: [u32; 2],
        view_matrix: &[f32; 16],
    ) {
        for (n, pass) in passes.iter().enumerate() {
            if !matches!(pass.target, crate::PassTarget::View)
                && pixel_raster(passes, n, view_matrix)
            {
                pixel.viewport(pass.target.extent(pixels));
            }
        }
    }

    fn adjust_clear(
        &self,
        pixel: PixelView,
        passes: &[ScheduledPass],
        n: usize,
        clear: &mut Option<[f32; 4]>,
    ) {
        let pass = &passes[n];
        if !pixel_scene(pass) || pass.role != Role::Color {
            return;
        }
        let first_clear = pass.clear_color.is_some()
            && !passes[..n].iter().any(|earlier| {
                earlier.target == pass.target
                    && earlier.role == Role::Color
                    && earlier.clear_color.is_some()
                    && pixel_scene(earlier)
            });
        *clear = first_clear.then_some([
            pixel.bars[0] as f32 / 255.0,
            pixel.bars[1] as f32 / 255.0,
            pixel.bars[2] as f32 / 255.0,
            pixel.bars[3] as f32 / 255.0,
        ]);
    }

    fn begin_pass(
        &mut self,
        pixel: PixelView,
        gpu: &mut Gpu,
        w: &mut Writer,
        extent: [u32; 2],
        (passes, n, view_matrix): (&[ScheduledPass], usize, &[f32; 16]),
        (desc, samples): (PassDesc, SampleCount),
    ) {
        if !pixel_raster(passes, n, view_matrix) {
            w.push(Command::BeginRenderPass(desc));
            return;
        }
        let pass = &passes[n];
        let clear = pass
            .clear_color
            .filter(|_| pass.role == Role::Color)
            .map(|colour| {
                let key = (
                    pass.target.color_format(gpu.target_format),
                    samples,
                    desc.depth.is_some(),
                );
                self.prepare_clear(gpu, w, key, desc.pass as usize, colour)
            });
        w.push(Command::BeginRenderPass(desc));
        let [x, y, width, height] = pixel.viewport(extent);
        w.push(Command::SetViewport(Viewport {
            x: Scalar::new(x as f32),
            y: Scalar::new(y as f32),
            width: Scalar::new(width as f32),
            height: Scalar::new(height as f32),
            min_depth: Scalar::new(0.0),
            max_depth: Scalar::new(1.0),
        }));
        w.push(Command::SetScissor(Rect {
            x,
            y,
            width,
            height,
        }));
        if let Some((pipeline, group)) = clear {
            w.push(Command::SetPipeline(pipeline));
            w.push(Command::SetBindGroup(0, group));
            w.push(Command::Draw(
                Span { start: 0, end: 3 },
                Span { start: 0, end: 1 },
            ));
        }
    }
}
