//! Supporting compute passes for end-to-end upscaled frames over
//! `exact-gpu-device`:
//! - [`CameraMotionPass`]: reverse-Z depth-reprojection motion vectors (`Rgba16Float`, `.xy = prev_uv - curr_uv`),
//!   including exact sky reprojection at `depth == 0.0` and behind-camera sentinels.
//! - [`BilinearPass`]: spatial bilinear baseline in linear HDR for side-by-side comparison.
//! - [`FilmicToneMapPass`]: display-resolution exposure + filmic tone curve + sRGB encode
//!   (runs AFTER upscaling per `RENDER_GRAPH_ORDER`).
//! - [`EdrToneMapPass`]: display-resolution extended-dynamic-range linear tone mapper
//!   (`Rgba16Float` -> `Rgba16Float`) preserving highlights up to display headroom.

use crate::config::{UpscaleError, MAX_DIMENSION};
use exact_gpu_device::{
    BindGroup, BindGroupLayout, Binding, BindingKind, BindingLayout, BindingResource, Buffer,
    BufferDesc, BufferUsage, Capabilities, Command, ComputePassDesc, ComputePipeline,
    ComputePipelineDesc, Handle, Kind, PipelineLayout, ShaderModule, Stages, TextureView,
};

pub const CAMERA_MOTION_ENTRY: &str = "camera_motion_main";
pub const BILINEAR_ENTRY: &str = "bilinear_main";
pub const TONEMAP_ENTRY: &str = "tonemap_main";
pub const SUPPORT_WORKGROUP_SIZE: [u32; 2] = [8, 8];

/// Reconstructs frame-to-frame unjittered camera motion vectors `prev_uv - curr_uv`
/// from reverse-Z depth (`Depth32Float`), including exact sky reprojection at `depth == 0.0`.
pub const CAMERA_MOTION_SHADER: &str = r#"
struct CameraMotionParams {
    curr_inv_vp: mat4x4<f32>,
    prev_vp: mat4x4<f32>,
    render_size: vec2<u32>,
    jitter_ndc: vec2<f32>,
    reset: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

@group(0) @binding(0) var<uniform> params: CameraMotionParams;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var motion_out: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn camera_motion_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.render_size.x || gid.y >= params.render_size.y) {
        return;
    }
    let p = vec2<i32>(gid.xy);
    if (params.reset != 0u) {
        textureStore(motion_out, p, vec4<f32>(0.0, 0.0, 0.0, 0.0));
        return;
    }
    let uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(params.render_size);
    let ndc_jit = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    // Remove frame jitter so depth unprojection recovers the exact unjittered world ray.
    let ndc = ndc_jit - params.jitter_ndc;
    let curr_uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let depth = textureLoad(depth_tex, p, 0);
    let world_h = params.curr_inv_vp * vec4<f32>(ndc.x, ndc.y, depth, 1.0);
    if (abs(world_h.w) <= 1e-6 && depth > 0.0) {
        textureStore(motion_out, p, vec4<f32>(2.0, 2.0, 0.0, 0.0));
        return;
    }
    let prev_clip = params.prev_vp * world_h;
    if (!(prev_clip.w == prev_clip.w) || prev_clip.w <= 1e-5 || abs(prev_clip.w) >= 1e20) {
        textureStore(motion_out, p, vec4<f32>(2.0, 2.0, 0.0, 0.0));
        return;
    }
    let prev_ndc = prev_clip.xy / prev_clip.w;
    let prev_uv = vec2<f32>(prev_ndc.x * 0.5 + 0.5, 0.5 - prev_ndc.y * 0.5);
    let raw_mv = prev_uv - curr_uv;
    if (!(raw_mv.x == raw_mv.x) || !(raw_mv.y == raw_mv.y) || abs(raw_mv.x) >= 1e20 || abs(raw_mv.y) >= 1e20) {
        textureStore(motion_out, p, vec4<f32>(2.0, 2.0, 0.0, 0.0));
        return;
    }
    let mv = clamp(raw_mv, vec2<f32>(-2.0), vec2<f32>(2.0));
    textureStore(motion_out, p, vec4<f32>(mv.x, mv.y, 0.0, 0.0));
}
"#;

/// Bilinear spatial upscaler in linear HDR (`render_size` -> `display_size`).
pub const BILINEAR_SHADER: &str = r#"
struct BilinearParams {
    render_size: vec2<u32>,
    display_size: vec2<u32>,
};

@group(0) @binding(0) var<uniform> params: BilinearParams;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
@group(0) @binding(2) var output_tex: texture_storage_2d<rgba16float, write>;

fn load_hdr(coord: vec2<i32>, rsize: vec2<i32>) -> vec3<f32> {
    let p = clamp(coord, vec2<i32>(0), rsize - vec2<i32>(1));
    let c = textureLoad(color_tex, p, 0).rgb;
    let finite = vec3<f32>(
        select(0.0, c.x, c.x == c.x && abs(c.x) < 1e20),
        select(0.0, c.y, c.y == c.y && abs(c.y) < 1e20),
        select(0.0, c.z, c.z == c.z && abs(c.z) < 1e20),
    );
    return clamp(finite, vec3<f32>(0.0), vec3<f32>(60000.0));
}

@compute @workgroup_size(8, 8, 1)
fn bilinear_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.display_size.x || gid.y >= params.display_size.y) {
        return;
    }
    let rsize = vec2<i32>(params.render_size);
    let uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(params.display_size);
    let pos = uv * vec2<f32>(params.render_size) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(pos));
    let f = fract(pos);
    let c00 = load_hdr(base + vec2<i32>(0, 0), rsize);
    let c10 = load_hdr(base + vec2<i32>(1, 0), rsize);
    let c01 = load_hdr(base + vec2<i32>(0, 1), rsize);
    let c11 = load_hdr(base + vec2<i32>(1, 1), rsize);
    let rgb = mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
    textureStore(output_tex, vec2<i32>(gid.xy), vec4<f32>(rgb, 1.0));
}
"#;

/// Display-resolution exposure + Filmic tone curve + linear-to-sRGB encode (`Rgba16Float` -> `Rgba8Unorm`).
pub const TONEMAP_SHADER: &str = r#"
struct ToneMapParams {
    display_size: vec2<u32>,
    exposure_scale: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> params: ToneMapParams;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var ldr_out: texture_storage_2d<rgba8unorm, write>;

// Filmic curve with selective vibrance and smooth shadow-to-highlight separation.
fn filmic(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn grade_linear(exposed: vec3<f32>) -> vec3<f32> {
    let lum = dot(exposed, vec3<f32>(0.2126, 0.7152, 0.0722));
    let mx = max(exposed.r, max(exposed.g, exposed.b));
    let mn = min(exposed.r, min(exposed.g, exposed.b));
    let sat = (mx - mn) / max(mx, 1e-4);
    // Selective vibrance: boosts muted midtones while protecting already-saturated hues
    let vib = 1.24 + 0.18 * (1.0 - clamp(sat, 0.0, 1.0));
    let vivid = max(mix(vec3<f32>(lum), exposed, vib), vec3<f32>(0.0));
    // Gentle cool-shadow / warm-highlight split preserving shadow detail
    let hi_w = smoothstep(0.18, 1.20, lum);
    let split = mix(vec3<f32>(0.96, 1.00, 1.05), vec3<f32>(1.03, 1.01, 0.97), hi_w);
    return vivid * split;
}

fn linear_to_srgb_ch(v: f32) -> f32 {
    if (v <= 0.0031308) {
        return v * 12.92;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn sanitize_hdr(c: vec3<f32>) -> vec3<f32> {
    let finite = vec3<f32>(
        select(0.0, c.x, c.x == c.x && abs(c.x) < 1e20),
        select(0.0, c.y, c.y == c.y && abs(c.y) < 1e20),
        select(0.0, c.z, c.z == c.z && abs(c.z) < 1e20),
    );
    return max(finite, vec3<f32>(0.0));
}

@compute @workgroup_size(8, 8, 1)
fn tonemap_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.display_size.x || gid.y >= params.display_size.y) {
        return;
    }
    let p = vec2<i32>(gid.xy);
    let hdr = sanitize_hdr(textureLoad(hdr_tex, p, 0).rgb);
    let exposed = min(hdr * params.exposure_scale, vec3<f32>(1e9));
    let mapped = filmic(min(grade_linear(exposed), vec3<f32>(1e9)));
    let srgb = vec3<f32>(
        linear_to_srgb_ch(mapped.r),
        linear_to_srgb_ch(mapped.g),
        linear_to_srgb_ch(mapped.b),
    );
    textureStore(ldr_out, p, vec4<f32>(srgb, 1.0));
}
"#;

pub const EDR_TONEMAP_ENTRY: &str = "edr_tonemap_main";

/// Display-resolution extended-dynamic-range (EDR) linear tone mapper (`Rgba16Float` -> `Rgba16Float`).
/// Compresses midtones cleanly like Filmic SDR while preserving bright highlights
/// up to `headroom` (e.g., 2.0-3.0x SDR white on HDR displays).
pub const EDR_TONEMAP_SHADER: &str = r#"
struct EdrToneMapParams {
    display_size: vec2<u32>,
    exposure_scale: f32,
    headroom: f32,
};

@group(0) @binding(0) var<uniform> params: EdrToneMapParams;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var edr_out: texture_storage_2d<rgba16float, write>;

fn grade_linear(exposed: vec3<f32>) -> vec3<f32> {
    let lum = dot(exposed, vec3<f32>(0.2126, 0.7152, 0.0722));
    let mx = max(exposed.r, max(exposed.g, exposed.b));
    let mn = min(exposed.r, min(exposed.g, exposed.b));
    let sat = (mx - mn) / max(mx, 1e-4);
    let vib = 1.24 + 0.18 * (1.0 - clamp(sat, 0.0, 1.0));
    let vivid = max(mix(vec3<f32>(lum), exposed, vib), vec3<f32>(0.0));
    let hi_w = smoothstep(0.18, 1.20, lum);
    let split = mix(vec3<f32>(0.96, 1.00, 1.05), vec3<f32>(1.03, 1.01, 0.97), hi_w);
    return vivid * split;
}

fn sanitize_hdr(c: vec3<f32>) -> vec3<f32> {
    let finite = vec3<f32>(
        select(0.0, c.x, c.x == c.x && abs(c.x) < 1e20),
        select(0.0, c.y, c.y == c.y && abs(c.y) < 1e20),
        select(0.0, c.z, c.z == c.z && abs(c.z) < 1e20),
    );
    return max(finite, vec3<f32>(0.0));
}

@compute @workgroup_size(8, 8, 1)
fn edr_tonemap_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.display_size.x || gid.y >= params.display_size.y) {
        return;
    }
    let p = vec2<i32>(gid.xy);
    let hdr = sanitize_hdr(textureLoad(hdr_tex, p, 0).rgb);
    let exposed = min(hdr * params.exposure_scale, vec3<f32>(1e9));
    let graded = min(grade_linear(exposed), vec3<f32>(1e9));
    let peak = clamp(params.headroom, 1.0, 60000.0);
    // Smooth shoulder mapping [0..inf) -> [0..peak) preserving midtones & HDR highlights
    let mapped = (graded * (graded * 1.15 + 0.02)) / (graded * (graded * (1.15 / peak) + 0.65) + 0.14);
    textureStore(edr_out, p, vec4<f32>(clamp(mapped, vec3<f32>(0.0), vec3<f32>(peak)), 1.0));
}
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComputePassHandles {
    pub shader: Handle<ShaderModule>,
    pub bgl: Handle<BindGroupLayout>,
    pub pl: Handle<PipelineLayout>,
    pub pipeline: Handle<ComputePipeline>,
    pub params_buffer: Handle<Buffer>,
}

/// Reverse-Z depth reprojection camera motion vector compute pass (`render_size`).
#[derive(Clone, Copy, Debug)]
pub struct CameraMotionPass {
    handles: ComputePassHandles,
}

impl CameraMotionPass {
    pub const PARAMS_BYTES: u64 = 160; // 2 * 64 + 32

    pub const fn new(handles: ComputePassHandles) -> Self {
        Self { handles }
    }

    pub fn emit_setup(
        handles: ComputePassHandles,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) {
        let src = push_bytes(bytes, CAMERA_MOTION_SHADER.as_bytes());
        let entry = push_bytes(bytes, CAMERA_MOTION_ENTRY.as_bytes());
        commands.push(Command::CreateShaderModule(
            handles.shader,
            src,
            Capabilities::default(),
        ));
        commands.push(Command::CreateBindGroupLayout(
            handles.bgl,
            vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::Compute,
                    kind: BindingKind::Uniform,
                },
                BindingLayout {
                    binding: 1,
                    visibility: Stages::Compute,
                    kind: BindingKind::DepthTexture,
                },
                BindingLayout {
                    binding: 2,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageTextureWriteRgba16Float,
                },
            ],
        ));
        commands.push(Command::CreatePipelineLayout(handles.pl, vec![handles.bgl]));
        commands.push(Command::CreateComputePipeline(
            handles.pipeline,
            ComputePipelineDesc {
                layout: handles.pl,
                shader: handles.shader,
                entry,
            },
        ));
        commands.push(Command::CreateBuffer(
            handles.params_buffer,
            BufferDesc {
                size: Self::PARAMS_BYTES,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit_dispatch(
        &self,
        render_size: [u32; 2],
        jitter_ndc: [f32; 2],
        curr_inv_vp: &[f32; 16],
        prev_vp: &[f32; 16],
        reset: bool,
        bind_group: Handle<BindGroup>,
        depth: Handle<TextureView>,
        motion_out: Handle<TextureView>,
        pass_id: u32,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        validate_dim(render_size)?;
        if !jitter_ndc[0].is_finite()
            || !jitter_ndc[1].is_finite()
            || curr_inv_vp.iter().any(|v| !v.is_finite())
            || prev_vp.iter().any(|v| !v.is_finite())
        {
            return Err(UpscaleError::NonFiniteInput);
        }
        let mut payload = [0u8; 160];
        for (i, v) in curr_inv_vp.iter().enumerate() {
            payload[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        for (i, v) in prev_vp.iter().enumerate() {
            payload[64 + i * 4..64 + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        payload[128..132].copy_from_slice(&render_size[0].to_le_bytes());
        payload[132..136].copy_from_slice(&render_size[1].to_le_bytes());
        payload[136..140].copy_from_slice(&jitter_ndc[0].to_le_bytes());
        payload[140..144].copy_from_slice(&jitter_ndc[1].to_le_bytes());
        payload[144..148].copy_from_slice(&u32::from(reset).to_le_bytes());
        let range = push_bytes(bytes, &payload);
        commands.push(Command::WriteBuffer {
            buffer: self.handles.params_buffer,
            offset: 0,
            bytes: range,
        });
        commands.push(Command::CreateBindGroup(
            bind_group,
            self.handles.bgl,
            vec![
                Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(
                        self.handles.params_buffer,
                        0,
                        Self::PARAMS_BYTES,
                    ),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Texture(depth),
                },
                Binding {
                    binding: 2,
                    resource: BindingResource::Texture(motion_out),
                },
            ],
        ));
        commands.push(Command::BeginComputePass(ComputePassDesc {
            reads: vec![depth],
            writes: vec![motion_out],
            pass: pass_id,
        }));
        commands.push(Command::SetComputePipeline(self.handles.pipeline));
        commands.push(Command::SetComputeBindGroup(0, bind_group));
        commands.push(Command::DispatchWorkgroups(
            render_size[0].div_ceil(SUPPORT_WORKGROUP_SIZE[0]),
            render_size[1].div_ceil(SUPPORT_WORKGROUP_SIZE[1]),
            1,
        ));
        commands.push(Command::EndComputePass);
        commands.push(Command::Destroy(
            Kind::BindGroup,
            Handle::new(bind_group.index, bind_group.generation),
        ));
        Ok(())
    }
}

/// Bilinear spatial upscaler in linear HDR (`render_size` -> `display_size`).
#[derive(Clone, Copy, Debug)]
pub struct BilinearPass {
    handles: ComputePassHandles,
}

impl BilinearPass {
    pub const PARAMS_BYTES: u64 = 16;

    pub const fn new(handles: ComputePassHandles) -> Self {
        Self { handles }
    }

    pub fn emit_setup(
        handles: ComputePassHandles,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) {
        let src = push_bytes(bytes, BILINEAR_SHADER.as_bytes());
        let entry = push_bytes(bytes, BILINEAR_ENTRY.as_bytes());
        commands.push(Command::CreateShaderModule(
            handles.shader,
            src,
            Capabilities::default(),
        ));
        commands.push(Command::CreateBindGroupLayout(
            handles.bgl,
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
                    kind: BindingKind::StorageTextureWriteRgba16Float,
                },
            ],
        ));
        commands.push(Command::CreatePipelineLayout(handles.pl, vec![handles.bgl]));
        commands.push(Command::CreateComputePipeline(
            handles.pipeline,
            ComputePipelineDesc {
                layout: handles.pl,
                shader: handles.shader,
                entry,
            },
        ));
        commands.push(Command::CreateBuffer(
            handles.params_buffer,
            BufferDesc {
                size: Self::PARAMS_BYTES,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit_dispatch(
        &self,
        render_size: [u32; 2],
        display_size: [u32; 2],
        bind_group: Handle<BindGroup>,
        color: Handle<TextureView>,
        output: Handle<TextureView>,
        pass_id: u32,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        validate_dim(render_size)?;
        validate_dim(display_size)?;
        let mut payload = [0u8; 16];
        payload[0..4].copy_from_slice(&render_size[0].to_le_bytes());
        payload[4..8].copy_from_slice(&render_size[1].to_le_bytes());
        payload[8..12].copy_from_slice(&display_size[0].to_le_bytes());
        payload[12..16].copy_from_slice(&display_size[1].to_le_bytes());
        let range = push_bytes(bytes, &payload);
        commands.push(Command::WriteBuffer {
            buffer: self.handles.params_buffer,
            offset: 0,
            bytes: range,
        });
        commands.push(Command::CreateBindGroup(
            bind_group,
            self.handles.bgl,
            vec![
                Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(
                        self.handles.params_buffer,
                        0,
                        Self::PARAMS_BYTES,
                    ),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Texture(color),
                },
                Binding {
                    binding: 2,
                    resource: BindingResource::Texture(output),
                },
            ],
        ));
        commands.push(Command::BeginComputePass(ComputePassDesc {
            reads: vec![color],
            writes: vec![output],
            pass: pass_id,
        }));
        commands.push(Command::SetComputePipeline(self.handles.pipeline));
        commands.push(Command::SetComputeBindGroup(0, bind_group));
        commands.push(Command::DispatchWorkgroups(
            display_size[0].div_ceil(SUPPORT_WORKGROUP_SIZE[0]),
            display_size[1].div_ceil(SUPPORT_WORKGROUP_SIZE[1]),
            1,
        ));
        commands.push(Command::EndComputePass);
        commands.push(Command::Destroy(
            Kind::BindGroup,
            Handle::new(bind_group.index, bind_group.generation),
        ));
        Ok(())
    }
}

/// Display-resolution Filmic tone mapping + sRGB encode (`Rgba16Float` -> `Rgba8Unorm`).
#[derive(Clone, Copy, Debug)]
pub struct FilmicToneMapPass {
    handles: ComputePassHandles,
}

impl FilmicToneMapPass {
    pub const PARAMS_BYTES: u64 = 16;

    pub const fn new(handles: ComputePassHandles) -> Self {
        Self { handles }
    }

    pub fn emit_setup(
        handles: ComputePassHandles,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) {
        let src = push_bytes(bytes, TONEMAP_SHADER.as_bytes());
        let entry = push_bytes(bytes, TONEMAP_ENTRY.as_bytes());
        commands.push(Command::CreateShaderModule(
            handles.shader,
            src,
            Capabilities::default(),
        ));
        commands.push(Command::CreateBindGroupLayout(
            handles.bgl,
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
                    kind: BindingKind::StorageTextureWriteRgba8Unorm,
                },
            ],
        ));
        commands.push(Command::CreatePipelineLayout(handles.pl, vec![handles.bgl]));
        commands.push(Command::CreateComputePipeline(
            handles.pipeline,
            ComputePipelineDesc {
                layout: handles.pl,
                shader: handles.shader,
                entry,
            },
        ));
        commands.push(Command::CreateBuffer(
            handles.params_buffer,
            BufferDesc {
                size: Self::PARAMS_BYTES,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit_dispatch(
        &self,
        display_size: [u32; 2],
        exposure_stops: f32,
        bind_group: Handle<BindGroup>,
        hdr_in: Handle<TextureView>,
        ldr_out: Handle<TextureView>,
        pass_id: u32,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        validate_dim(display_size)?;
        if !exposure_stops.is_finite() {
            return Err(UpscaleError::NonFiniteInput);
        }
        let scale = exact_game_core::math::powf(2.0, exposure_stops);
        if !scale.is_finite() || scale <= 0.0 {
            return Err(UpscaleError::InvalidPreExposure(scale));
        }
        let mut payload = [0u8; 16];
        payload[0..4].copy_from_slice(&display_size[0].to_le_bytes());
        payload[4..8].copy_from_slice(&display_size[1].to_le_bytes());
        payload[8..12].copy_from_slice(&scale.to_le_bytes());
        let range = push_bytes(bytes, &payload);
        commands.push(Command::WriteBuffer {
            buffer: self.handles.params_buffer,
            offset: 0,
            bytes: range,
        });
        commands.push(Command::CreateBindGroup(
            bind_group,
            self.handles.bgl,
            vec![
                Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(
                        self.handles.params_buffer,
                        0,
                        Self::PARAMS_BYTES,
                    ),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Texture(hdr_in),
                },
                Binding {
                    binding: 2,
                    resource: BindingResource::Texture(ldr_out),
                },
            ],
        ));
        commands.push(Command::BeginComputePass(ComputePassDesc {
            reads: vec![hdr_in],
            writes: vec![ldr_out],
            pass: pass_id,
        }));
        commands.push(Command::SetComputePipeline(self.handles.pipeline));
        commands.push(Command::SetComputeBindGroup(0, bind_group));
        commands.push(Command::DispatchWorkgroups(
            display_size[0].div_ceil(SUPPORT_WORKGROUP_SIZE[0]),
            display_size[1].div_ceil(SUPPORT_WORKGROUP_SIZE[1]),
            1,
        ));
        commands.push(Command::EndComputePass);
        commands.push(Command::Destroy(
            Kind::BindGroup,
            Handle::new(bind_group.index, bind_group.generation),
        ));
        Ok(())
    }
}

/// Display-resolution EDR linear tone mapper (`Rgba16Float` -> `Rgba16Float`) for HDR/EDR displays.
#[derive(Clone, Copy, Debug)]
pub struct EdrToneMapPass {
    handles: ComputePassHandles,
}

impl EdrToneMapPass {
    pub const PARAMS_BYTES: u64 = 16;

    pub const fn new(handles: ComputePassHandles) -> Self {
        Self { handles }
    }

    pub fn emit_setup(
        handles: ComputePassHandles,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) {
        let src = push_bytes(bytes, EDR_TONEMAP_SHADER.as_bytes());
        let entry = push_bytes(bytes, EDR_TONEMAP_ENTRY.as_bytes());
        commands.push(Command::CreateShaderModule(
            handles.shader,
            src,
            Capabilities::default(),
        ));
        commands.push(Command::CreateBindGroupLayout(
            handles.bgl,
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
                    kind: BindingKind::StorageTextureWriteRgba16Float,
                },
            ],
        ));
        commands.push(Command::CreatePipelineLayout(handles.pl, vec![handles.bgl]));
        commands.push(Command::CreateComputePipeline(
            handles.pipeline,
            ComputePipelineDesc {
                layout: handles.pl,
                shader: handles.shader,
                entry,
            },
        ));
        commands.push(Command::CreateBuffer(
            handles.params_buffer,
            BufferDesc {
                size: Self::PARAMS_BYTES,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit_dispatch(
        &self,
        display_size: [u32; 2],
        exposure_stops: f32,
        headroom: f32,
        bind_group: Handle<BindGroup>,
        hdr_in: Handle<TextureView>,
        edr_out: Handle<TextureView>,
        pass_id: u32,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        validate_dim(display_size)?;
        if !exposure_stops.is_finite()
            || !headroom.is_finite()
            || !(1.0..=60_000.0).contains(&headroom)
        {
            return Err(UpscaleError::NonFiniteInput);
        }
        let scale = exact_game_core::math::powf(2.0, exposure_stops);
        if !scale.is_finite() || scale <= 0.0 {
            return Err(UpscaleError::InvalidPreExposure(scale));
        }
        let mut payload = [0u8; 16];
        payload[0..4].copy_from_slice(&display_size[0].to_le_bytes());
        payload[4..8].copy_from_slice(&display_size[1].to_le_bytes());
        payload[8..12].copy_from_slice(&scale.to_le_bytes());
        payload[12..16].copy_from_slice(&headroom.to_le_bytes());
        let range = push_bytes(bytes, &payload);
        commands.push(Command::WriteBuffer {
            buffer: self.handles.params_buffer,
            offset: 0,
            bytes: range,
        });
        commands.push(Command::CreateBindGroup(
            bind_group,
            self.handles.bgl,
            vec![
                Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(
                        self.handles.params_buffer,
                        0,
                        Self::PARAMS_BYTES,
                    ),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Texture(hdr_in),
                },
                Binding {
                    binding: 2,
                    resource: BindingResource::Texture(edr_out),
                },
            ],
        ));
        commands.push(Command::BeginComputePass(ComputePassDesc {
            reads: vec![hdr_in],
            writes: vec![edr_out],
            pass: pass_id,
        }));
        commands.push(Command::SetComputePipeline(self.handles.pipeline));
        commands.push(Command::SetComputeBindGroup(0, bind_group));
        commands.push(Command::DispatchWorkgroups(
            display_size[0].div_ceil(SUPPORT_WORKGROUP_SIZE[0]),
            display_size[1].div_ceil(SUPPORT_WORKGROUP_SIZE[1]),
            1,
        ));
        commands.push(Command::EndComputePass);
        commands.push(Command::Destroy(
            Kind::BindGroup,
            Handle::new(bind_group.index, bind_group.generation),
        ));
        Ok(())
    }
}

fn validate_dim(size: [u32; 2]) -> Result<(), UpscaleError> {
    if size[0] == 0 || size[1] == 0 {
        return Err(UpscaleError::ZeroDimension(size));
    }
    if size[0] > MAX_DIMENSION || size[1] > MAX_DIMENSION {
        return Err(UpscaleError::DimensionExceedsMax {
            size,
            max: MAX_DIMENSION,
        });
    }
    Ok(())
}

fn push_bytes(arena: &mut Vec<u8>, data: &[u8]) -> exact_gpu_device::ByteRange {
    let offset = arena.len() as u32;
    arena.extend_from_slice(data);
    exact_gpu_device::ByteRange {
        offset,
        length: data.len() as u32,
    }
}
