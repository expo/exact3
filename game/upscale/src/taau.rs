//! Portable WGSL compute TAAU pass over `exact-gpu-device` (LLP 1183.028, LLP 1187.002).

use crate::config::{UpscaleError, MAX_DIMENSION};
use crate::motion::{MotionBackend, UpscaleDispatch, UpscalerBackend};
use exact_gpu_device::{
    BindGroup, BindGroupLayout, Binding, BindingKind, BindingLayout, BindingResource, Buffer,
    BufferDesc, BufferUsage, Capabilities, Command, ComputePassDesc, ComputePipeline,
    ComputePipelineDesc, Handle, Kind, PipelineLayout, ShaderModule, Stages, TextureView,
};

/// Compute shader entry point name for [`TAAU_SHADER`].
pub const TAAU_ENTRY: &str = "taau_main";

/// 2D compute workgroup dimensions (`8x8`).
pub const TAAU_WORKGROUP_SIZE: [u32; 2] = [8, 8];

/// Portable WGSL compute TAAU shader:
/// - Reverse-Z 3x3 `max(d)` closest-depth dilation for sharp moving silhouettes.
/// - Sub-pixel Blackman-Harris 3x3 reconstruction at `display_uv * render_size + jitter_px`.
/// - `pre_exposure`-scaled Karis luma tone-compression before 5-tap Catmull-Rom history
///   resampling and YCoCg variance/AABB neighborhood clamping.
/// - Explicit NaN-safe `if (params.reset != 0u || out_of_bounds)` branch.
/// - `ReactiveMask` (`R8Unorm`) alpha blend override.
/// - Finite `[0.0, 60000.0]` HDR output sanitization for `Rgba16Float`.
pub const TAAU_SHADER: &str = r#"
struct TaauParams {
    render_size: vec2<u32>,
    display_size: vec2<u32>,
    jitter_px: vec2<f32>,
    pre_exposure: f32,
    alpha_min: f32,
    alpha_max: f32,
    gamma: f32,
    reset: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> params: TaauParams;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
@group(0) @binding(2) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var motion_tex: texture_2d<f32>;
@group(0) @binding(4) var reactive_tex: texture_2d<f32>;
@group(0) @binding(5) var history_in: texture_2d<f32>;
@group(0) @binding(6) var history_out: texture_storage_2d<rgba16float, write>;

fn sanitize_hdr(c: vec3<f32>) -> vec3<f32> {
    let finite = vec3<f32>(
        select(0.0, c.x, c.x == c.x && abs(c.x) < 1e20),
        select(0.0, c.y, c.y == c.y && abs(c.y) < 1e20),
        select(0.0, c.z, c.z == c.z && abs(c.z) < 1e20),
    );
    return clamp(finite, vec3<f32>(0.0), vec3<f32>(60000.0));
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn karis_compress(c: vec3<f32>, pre_exp: f32) -> vec3<f32> {
    let e = max(c * pre_exp, vec3<f32>(0.0));
    return e / (1.0 + luma(e));
}

fn karis_invert(c: vec3<f32>, pre_exp: f32) -> vec3<f32> {
    let denom = max(1.0 - luma(c), 1e-4);
    return (c / denom) / max(pre_exp, 1e-6);
}

fn rgb_to_ycocg(c: vec3<f32>) -> vec3<f32> {
    let y  =  0.25 * c.r + 0.5 * c.g + 0.25 * c.b;
    let co =  0.5  * c.r             - 0.5  * c.b;
    let cg = -0.25 * c.r + 0.5 * c.g - 0.25 * c.b;
    return vec3<f32>(y, co, cg);
}

fn ycocg_to_rgb(c: vec3<f32>) -> vec3<f32> {
    let y = c.x;
    let co = c.y;
    let cg = c.z;
    return vec3<f32>(y + co - cg, y + cg, y - co - cg);
}

fn blackman_harris_weight(d2: f32) -> f32 {
    return exp(-2.29 * d2);
}

fn load_render_color(coord: vec2<i32>, rsize: vec2<i32>) -> vec3<f32> {
    let p = clamp(coord, vec2<i32>(0), rsize - vec2<i32>(1));
    return sanitize_hdr(textureLoad(color_tex, p, 0).rgb);
}

fn load_history_compressed(coord: vec2<i32>, dsize: vec2<i32>) -> vec3<f32> {
    let p = clamp(coord, vec2<i32>(0), dsize - vec2<i32>(1));
    let raw = sanitize_hdr(textureLoad(history_in, p, 0).rgb);
    return karis_compress(raw, params.pre_exposure);
}

fn sample_history_bilinear_compressed(uv: vec2<f32>, dsize: vec2<i32>) -> vec3<f32> {
    let fsize = vec2<f32>(dsize);
    let pos = uv * fsize - vec2<f32>(0.5);
    let base = vec2<i32>(floor(pos));
    let f = fract(pos);
    let c00 = load_history_compressed(base + vec2<i32>(0, 0), dsize);
    let c10 = load_history_compressed(base + vec2<i32>(1, 0), dsize);
    let c01 = load_history_compressed(base + vec2<i32>(0, 1), dsize);
    let c11 = load_history_compressed(base + vec2<i32>(1, 1), dsize);
    return mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
}

// 5-tap Catmull-Rom bicubic resampling in compressed HDR space (Jimenez / Filmic SMAA).
fn sample_history_catmull_rom_compressed(uv: vec2<f32>, dsize: vec2<i32>) -> vec3<f32> {
    let fsize = vec2<f32>(dsize);
    let inv_size = vec2<f32>(1.0) / fsize;
    let sample_pos = uv * fsize;
    let tc1 = floor(sample_pos - 0.5) + 0.5;
    let f = sample_pos - tc1;
    let f2 = f * f;
    let f3 = f2 * f;

    let w0 = f2 - 0.5 * (f3 + f);
    let w1 = 1.5 * f3 - 2.5 * f2 + 1.0;
    let w3 = 0.5 * (f3 - f2);
    let w2 = 1.0 - w0 - w1 - w3;

    let w12 = w1 + w2;
    let offset12 = w2 / max(w12, vec2<f32>(1e-5));

    let tc0 = (tc1 - 1.0) * inv_size;
    let tc3 = (tc1 + 2.0) * inv_size;
    let tc12 = (tc1 + offset12) * inv_size;

    var sum = vec3<f32>(0.0);
    var wsum = 0.0;
    let s0 = sample_history_bilinear_compressed(vec2<f32>(tc12.x, tc0.y), dsize);
    let wt0 = w12.x * w0.y;
    sum += s0 * wt0; wsum += wt0;

    let s1 = sample_history_bilinear_compressed(vec2<f32>(tc0.x, tc12.y), dsize);
    let wt1 = w0.x * w12.y;
    sum += s1 * wt1; wsum += wt1;

    let s2 = sample_history_bilinear_compressed(vec2<f32>(tc12.x, tc12.y), dsize);
    let wt2 = w12.x * w12.y;
    sum += s2 * wt2; wsum += wt2;

    let s3 = sample_history_bilinear_compressed(vec2<f32>(tc3.x, tc12.y), dsize);
    let wt3 = w3.x * w12.y;
    sum += s3 * wt3; wsum += wt3;

    let s4 = sample_history_bilinear_compressed(vec2<f32>(tc12.x, tc3.y), dsize);
    let wt4 = w12.x * w3.y;
    sum += s4 * wt4; wsum += wt4;

    return max(sum / max(wsum, 1e-5), vec3<f32>(0.0));
}

@compute @workgroup_size(8, 8, 1)
fn taau_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.display_size.x || gid.y >= params.display_size.y) {
        return;
    }

    let rsize = vec2<i32>(params.render_size);
    let dsize = vec2<i32>(params.display_size);
    let display_uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(params.display_size);

    // Map display pixel to jittered render-space coordinate.
    let render_pos = display_uv * vec2<f32>(params.render_size) + params.jitter_px;
    let center = clamp(vec2<i32>(floor(render_pos)), vec2<i32>(0), rsize - vec2<i32>(1));

    // 1. Reverse-Z 3x3 closest-depth dilation (largest depth = nearest surface).
    var best_depth = -1.0;
    var best_coord = center;
    var current_accum = vec3<f32>(0.0);
    var current_wsum = 0.0;
    var m1 = vec3<f32>(0.0);
    var m2 = vec3<f32>(0.0);
    var n_min = vec3<f32>(1e20);
    var n_max = vec3<f32>(-1e20);

    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            let coord = clamp(center + vec2<i32>(dx, dy), vec2<i32>(0), rsize - vec2<i32>(1));
            let d = textureLoad(depth_tex, coord, 0);
            if (d > best_depth) {
                best_depth = d;
                best_coord = coord;
            }

            let c_hdr = load_render_color(coord, rsize);
            let c_comp = karis_compress(c_hdr, params.pre_exposure);
            let delta = (vec2<f32>(coord) + vec2<f32>(0.5)) - render_pos;
            let w = blackman_harris_weight(dot(delta, delta));
            current_accum += c_comp * w;
            current_wsum += w;

            let ycocg = rgb_to_ycocg(c_comp);
            m1 += ycocg;
            m2 += ycocg * ycocg;
            n_min = min(n_min, ycocg);
            n_max = max(n_max, ycocg);
        }
    }

    let current_comp = current_accum / max(current_wsum, 1e-5);
    let mv = textureLoad(motion_tex, best_coord, 0).xy;
    let reactive = clamp(textureLoad(reactive_tex, best_coord, 0).x, 0.0, 1.0);
    let prev_uv = display_uv + mv;
    let mv_invalid = (mv.x != mv.x) || (mv.y != mv.y);
    let out_of_bounds = mv_invalid
        || prev_uv.x < 0.0 || prev_uv.x > 1.0
        || prev_uv.y < 0.0 || prev_uv.y > 1.0;

    var final_comp = current_comp;
    if (params.reset == 0u && !out_of_bounds) {
        let hist_comp = sample_history_catmull_rom_compressed(prev_uv, dsize);
        let mean = m1 / 9.0;
        let variance = max(m2 / 9.0 - mean * mean, vec3<f32>(0.0));
        let stddev = sqrt(variance);
        let box_min = max(n_min, mean - params.gamma * stddev);
        let box_max = min(n_max, mean + params.gamma * stddev);
        let hist_ycocg = clamp(rgb_to_ycocg(hist_comp), box_min, box_max);
        let clamped_hist = max(ycocg_to_rgb(hist_ycocg), vec3<f32>(0.0));
        let alpha_base = clamp(params.alpha_min, 0.01, params.alpha_max);
        let alpha = mix(alpha_base, 1.0, reactive);
        final_comp = mix(clamped_hist, current_comp, alpha);
    }

    let final_hdr = sanitize_hdr(karis_invert(final_comp, params.pre_exposure));
    textureStore(history_out, vec2<i32>(gid.xy), vec4<f32>(final_hdr, 1.0));
}
"#;

/// Uniform parameter block for [`TaauPass`] (48 bytes, std140-aligned).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TaauParams {
    pub render_size: [u32; 2],
    pub display_size: [u32; 2],
    pub jitter_px: [f32; 2],
    pub pre_exposure: f32,
    pub alpha_min: f32,
    pub alpha_max: f32,
    pub gamma: f32,
    pub reset: bool,
}

impl TaauParams {
    /// Serialized byte size of the `TaauParams` uniform buffer.
    pub const BYTE_SIZE: u64 = 48;

    pub const fn new(
        render_size: [u32; 2],
        display_size: [u32; 2],
        jitter_px: [f32; 2],
        pre_exposure: f32,
        reset: bool,
    ) -> Self {
        Self {
            render_size,
            display_size,
            jitter_px,
            pre_exposure,
            alpha_min: 0.08,
            alpha_max: 0.25,
            gamma: 1.25,
            reset,
        }
    }

    pub fn validate(&self) -> Result<(), UpscaleError> {
        let [rw, rh] = self.render_size;
        let [dw, dh] = self.display_size;
        if rw == 0 || rh == 0 {
            return Err(UpscaleError::ZeroDimension(self.render_size));
        }
        if dw == 0 || dh == 0 {
            return Err(UpscaleError::ZeroDimension(self.display_size));
        }
        if rw > MAX_DIMENSION || rh > MAX_DIMENSION {
            return Err(UpscaleError::DimensionExceedsMax {
                size: self.render_size,
                max: MAX_DIMENSION,
            });
        }
        if dw > MAX_DIMENSION || dh > MAX_DIMENSION {
            return Err(UpscaleError::DimensionExceedsMax {
                size: self.display_size,
                max: MAX_DIMENSION,
            });
        }
        if rw > dw || rh > dh {
            return Err(UpscaleError::RenderExceedsDisplay {
                render: self.render_size,
                display: self.display_size,
            });
        }
        if !self.jitter_px[0].is_finite() || !self.jitter_px[1].is_finite() {
            return Err(UpscaleError::NonFiniteInput);
        }
        if !self.pre_exposure.is_finite() || self.pre_exposure <= 0.0 {
            return Err(UpscaleError::InvalidPreExposure(self.pre_exposure));
        }
        if !self.alpha_min.is_finite()
            || !self.alpha_max.is_finite()
            || self.alpha_min <= 0.0
            || self.alpha_min > self.alpha_max
            || self.alpha_max > 1.0
        {
            return Err(UpscaleError::InvalidHistoryAlpha {
                min: self.alpha_min,
                max: self.alpha_max,
            });
        }
        if !self.gamma.is_finite() || self.gamma <= 0.0 {
            return Err(UpscaleError::InvalidGamma(self.gamma));
        }
        Ok(())
    }

    /// Encodes the 48-byte little-endian uniform buffer payload.
    pub fn to_bytes(&self) -> [u8; 48] {
        let mut out = [0u8; 48];
        out[0..4].copy_from_slice(&self.render_size[0].to_le_bytes());
        out[4..8].copy_from_slice(&self.render_size[1].to_le_bytes());
        out[8..12].copy_from_slice(&self.display_size[0].to_le_bytes());
        out[12..16].copy_from_slice(&self.display_size[1].to_le_bytes());
        out[16..20].copy_from_slice(&self.jitter_px[0].to_le_bytes());
        out[20..24].copy_from_slice(&self.jitter_px[1].to_le_bytes());
        out[24..28].copy_from_slice(&self.pre_exposure.to_le_bytes());
        out[28..32].copy_from_slice(&self.alpha_min.to_le_bytes());
        out[32..36].copy_from_slice(&self.alpha_max.to_le_bytes());
        out[36..40].copy_from_slice(&self.gamma.to_le_bytes());
        out[40..44].copy_from_slice(&u32::from(self.reset).to_le_bytes());
        out[44..48].copy_from_slice(&0u32.to_le_bytes());
        out
    }
}

/// Device handles required to initialize [`TaauPass`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaauPipelineHandles {
    pub shader: Handle<ShaderModule>,
    pub bind_group_layout: Handle<BindGroupLayout>,
    pub pipeline_layout: Handle<PipelineLayout>,
    pub pipeline: Handle<ComputePipeline>,
    pub params_buffer: Handle<Buffer>,
}

/// Bind group handle and views for one [`TaauPass`] frame dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaauFrameBindings {
    pub bind_group: Handle<BindGroup>,
    pub color: Handle<TextureView>,
    pub depth: Handle<TextureView>,
    pub motion: Handle<TextureView>,
    pub reactive: Handle<TextureView>,
    pub history_in: Handle<TextureView>,
    pub history_out: Handle<TextureView>,
}

/// Portable WGSL compute TAAU encoder over `exact-gpu-device`.
#[derive(Clone, Copy, Debug)]
pub struct TaauPass {
    handles: TaauPipelineHandles,
    bind_group: Handle<BindGroup>,
    alpha_min: f32,
    alpha_max: f32,
    gamma: f32,
}

impl TaauPass {
    pub const fn new(handles: TaauPipelineHandles, bind_group: Handle<BindGroup>) -> Self {
        Self {
            handles,
            bind_group,
            alpha_min: 0.08,
            alpha_max: 0.25,
            gamma: 1.25,
        }
    }

    pub const fn with_tuning(mut self, alpha_min: f32, alpha_max: f32, gamma: f32) -> Self {
        self.alpha_min = alpha_min;
        self.alpha_max = alpha_max;
        self.gamma = gamma;
        self
    }

    /// Updates the fresh per-frame `BindGroup` handle before calling [`UpscalerBackend::encode`]
    /// or [`UpscalerBackend::encode_frame`]. Each dispatch destroys its transient bind group,
    /// so callers must supply an unused handle on subsequent frames.
    pub fn set_frame_bind_group(&mut self, bind_group: Handle<BindGroup>) {
        self.bind_group = bind_group;
    }

    /// Validates and uploads uniform parameters to `params_buffer`.
    /// Call before [`UpscalerBackend::encode`] when not using [`UpscalerBackend::encode_frame`].
    pub fn write_params(
        &self,
        params: &TaauParams,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        params.validate()?;
        let param_range = push_bytes(bytes, &params.to_bytes());
        commands.push(Command::WriteBuffer {
            buffer: self.handles.params_buffer,
            offset: 0,
            bytes: param_range,
        });
        Ok(())
    }

    /// Emits shader, bind-group layout, pipeline layout, compute pipeline, and uniform buffer commands.
    pub fn emit_setup(
        handles: TaauPipelineHandles,
        shader_source: &str,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) {
        let shader_range = push_bytes(bytes, shader_source.as_bytes());
        let entry_range = push_bytes(bytes, TAAU_ENTRY.as_bytes());
        commands.push(Command::CreateShaderModule(
            handles.shader,
            shader_range,
            Capabilities::default(),
        ));
        commands.push(Command::CreateBindGroupLayout(
            handles.bind_group_layout,
            vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::Compute,
                    kind: BindingKind::Uniform,
                },
                BindingLayout {
                    binding: 1,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 2,
                    visibility: Stages::Compute,
                    kind: BindingKind::DepthTexture,
                },
                BindingLayout {
                    binding: 3,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 4,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 5,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 6,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageTextureWriteRgba16Float,
                },
            ],
        ));
        commands.push(Command::CreatePipelineLayout(
            handles.pipeline_layout,
            vec![handles.bind_group_layout],
        ));
        commands.push(Command::CreateComputePipeline(
            handles.pipeline,
            ComputePipelineDesc {
                layout: handles.pipeline_layout,
                shader: handles.shader,
                entry: entry_range,
            },
        ));
        commands.push(Command::CreateBuffer(
            handles.params_buffer,
            BufferDesc {
                size: TaauParams::BYTE_SIZE,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ));
    }

    /// Creates a persistent bind group for [`Self::emit_dispatch_bound`].
    pub fn emit_create_bind_group(
        &self,
        bindings: &TaauFrameBindings,
        commands: &mut Vec<Command>,
    ) {
        commands.push(Command::CreateBindGroup(
            bindings.bind_group,
            self.handles.bind_group_layout,
            vec![
                Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(
                        self.handles.params_buffer,
                        0,
                        TaauParams::BYTE_SIZE,
                    ),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Texture(bindings.color),
                },
                Binding {
                    binding: 2,
                    resource: BindingResource::Texture(bindings.depth),
                },
                Binding {
                    binding: 3,
                    resource: BindingResource::Texture(bindings.motion),
                },
                Binding {
                    binding: 4,
                    resource: BindingResource::Texture(bindings.reactive),
                },
                Binding {
                    binding: 5,
                    resource: BindingResource::Texture(bindings.history_in),
                },
                Binding {
                    binding: 6,
                    resource: BindingResource::Texture(bindings.history_out),
                },
            ],
        ));
    }

    /// Emits uniform upload and compute pass dispatch using a persistent bind
    /// group previously created via [`Self::emit_create_bind_group`].
    pub fn emit_dispatch_bound(
        &self,
        params: &TaauParams,
        bindings: &TaauFrameBindings,
        pass_id: u32,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        self.write_params(params, commands, bytes)?;
        self.emit_compute_pass_bound(params.display_size, bindings, pass_id, commands);
        Ok(())
    }

    /// Emits uniform upload, bind group creation, compute pass dispatch, and bind group drop.
    ///
    /// **Handle retirement**: `bindings.bind_group` is destroyed and permanently
    /// retired after this call (never reuse or modulo-wrap it). For steady-state
    /// rendering with zero per-frame handle churn, prefer
    /// [`Self::emit_create_bind_group`] + [`Self::emit_dispatch_bound`].
    pub fn emit_dispatch(
        &self,
        params: &TaauParams,
        bindings: &TaauFrameBindings,
        pass_id: u32,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        self.write_params(params, commands, bytes)?;
        self.emit_compute_pass(params.display_size, bindings, pass_id, commands);
        Ok(())
    }

    fn dispatch_parts(&self, dispatch: &UpscaleDispatch) -> (TaauParams, TaauFrameBindings) {
        (
            TaauParams {
                render_size: dispatch.render_size,
                display_size: dispatch.display_size,
                jitter_px: dispatch.jitter_px,
                pre_exposure: dispatch.pre_exposure,
                alpha_min: self.alpha_min,
                alpha_max: self.alpha_max,
                gamma: self.gamma,
                reset: dispatch.reset,
            },
            TaauFrameBindings {
                bind_group: self.bind_group,
                color: dispatch.color,
                depth: dispatch.depth,
                motion: dispatch.motion,
                reactive: dispatch.reactive,
                history_in: dispatch.history_in,
                history_out: dispatch.output,
            },
        )
    }

    fn emit_compute_pass_bound(
        &self,
        display_size: [u32; 2],
        bindings: &TaauFrameBindings,
        pass_id: u32,
        commands: &mut Vec<Command>,
    ) {
        let groups_x = display_size[0].div_ceil(TAAU_WORKGROUP_SIZE[0]);
        let groups_y = display_size[1].div_ceil(TAAU_WORKGROUP_SIZE[1]);
        commands.push(Command::BeginComputePass(ComputePassDesc {
            reads: vec![
                bindings.color,
                bindings.depth,
                bindings.motion,
                bindings.reactive,
                bindings.history_in,
            ],
            writes: vec![bindings.history_out],
            pass: pass_id,
        }));
        commands.push(Command::SetComputePipeline(self.handles.pipeline));
        commands.push(Command::SetComputeBindGroup(0, bindings.bind_group));
        commands.push(Command::DispatchWorkgroups(groups_x, groups_y, 1));
        commands.push(Command::EndComputePass);
    }

    fn emit_compute_pass(
        &self,
        display_size: [u32; 2],
        bindings: &TaauFrameBindings,
        pass_id: u32,
        commands: &mut Vec<Command>,
    ) {
        self.emit_create_bind_group(bindings, commands);
        self.emit_compute_pass_bound(display_size, bindings, pass_id, commands);
        commands.push(Command::Destroy(
            Kind::BindGroup,
            Handle::new(bindings.bind_group.index, bindings.bind_group.generation),
        ));
    }
}

impl UpscalerBackend for TaauPass {
    fn kind(&self) -> MotionBackend {
        MotionBackend::ExactPortable
    }

    fn encode(
        &mut self,
        dispatch: &UpscaleDispatch,
        commands: &mut Vec<Command>,
    ) -> Result<(), UpscaleError> {
        let (params, bindings) = self.dispatch_parts(dispatch);
        params.validate()?;
        self.emit_compute_pass(params.display_size, &bindings, dispatch.pass_id, commands);
        Ok(())
    }

    fn encode_frame(
        &mut self,
        dispatch: &UpscaleDispatch,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        let (params, bindings) = self.dispatch_parts(dispatch);
        self.emit_dispatch(&params, &bindings, dispatch.pass_id, commands, bytes)
    }
}

fn push_bytes(arena: &mut Vec<u8>, data: &[u8]) -> exact_gpu_device::ByteRange {
    let offset = arena.len() as u32;
    arena.extend_from_slice(data);
    exact_gpu_device::ByteRange {
        offset,
        length: data.len() as u32,
    }
}
