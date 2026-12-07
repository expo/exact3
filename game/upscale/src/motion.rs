//! Frame-to-frame unjittered motion vectors, sky reprojection, behind-camera
//! sentinels, and multi-backend sign/scale conventions (LLP 1183.028).

use crate::config::UpscaleError;
use exact_game_core::math::{Pose, Vec3};
use exact_gpu_device::{Command, Handle, TextureView};

/// Finite off-screen sentinel emitted when a surface point lies behind the camera
/// (`w <= 1e-5`) in either the current or previous frame.
pub const BEHIND_CAMERA_MV_SENTINEL: [f32; 2] = [2.0, 2.0];

const CLIP_W_EPSILON: f32 = 1e-5;
const MV_CLAMP: f32 = 2.0;

/// Supported temporal upscaler backends sharing Exact3's canonical rendering contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionBackend {
    /// Built-in portable WGSL compute `TaauPass` (canonical UV motion vectors).
    ExactPortable,
    /// Apple public `MTLFXTemporalScaler` (macOS / iOS / tvOS).
    MetalFxTemporal,
    /// AMD FidelityFX Super Resolution 2.
    Fsr2,
    /// AMD FidelityFX Super Resolution 3.
    Fsr3,
    /// NVIDIA DLSS (optional native plugin; negated jitter sign).
    Dlss,
}

/// Verified motion-vector and jitter conventions for a concrete upscaler backend.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackendConventions {
    pub backend: MotionBackend,
    /// Multiplier applied to canonical UV motion `prev_uv - curr_uv`.
    pub mv_scale: [f32; 2],
    /// Sign multiplier applied to render-pixel jitter `(jx, jy)` (`+y` down).
    pub jitter_sign: [f32; 2],
    /// True when the backend expects reverse-Z depth (`1.0` near, `0.0` far).
    pub depth_reversed: bool,
    /// True when the backend accepts `pre_exposure`.
    pub uses_pre_exposure: bool,
    /// True when output texture must use GPU-private storage (MetalFX).
    pub requires_private_output: bool,
    /// Minimum OS version for reactive-mask attachment where platform-gated.
    pub reactive_min_os: Option<&'static str>,
}

impl MotionBackend {
    /// Returns the verified sign/scale conventions for `render_size`.
    pub fn conventions(self, render_size: [u32; 2]) -> BackendConventions {
        let rw = render_size[0].max(1) as f32;
        let rh = render_size[1].max(1) as f32;
        match self {
            Self::ExactPortable => BackendConventions {
                backend: self,
                mv_scale: [1.0, 1.0],
                jitter_sign: [1.0, 1.0],
                depth_reversed: true,
                uses_pre_exposure: true,
                requires_private_output: false,
                reactive_min_os: None,
            },
            Self::MetalFxTemporal => BackendConventions {
                backend: self,
                mv_scale: [rw, rh],
                jitter_sign: [1.0, 1.0],
                depth_reversed: true,
                uses_pre_exposure: true,
                requires_private_output: true,
                reactive_min_os: Some("macOS 14.4 / iOS 17.4"),
            },
            Self::Fsr2 | Self::Fsr3 => BackendConventions {
                backend: self,
                mv_scale: [rw, rh],
                jitter_sign: [1.0, 1.0],
                depth_reversed: true,
                uses_pre_exposure: true,
                requires_private_output: false,
                reactive_min_os: None,
            },
            Self::Dlss => BackendConventions {
                backend: self,
                mv_scale: [rw, rh],
                jitter_sign: [-1.0, -1.0],
                depth_reversed: true,
                uses_pre_exposure: true,
                requires_private_output: false,
                reactive_min_os: None,
            },
        }
    }

    /// Converts canonical `jitter_px` (`+x` right, `+y` down) to this backend's
    /// expected jitter convention.
    pub fn backend_jitter_px(self, jitter_px: [f32; 2], render_size: [u32; 2]) -> [f32; 2] {
        let c = self.conventions(render_size);
        [
            jitter_px[0] * c.jitter_sign[0],
            jitter_px[1] * c.jitter_sign[1],
        ]
    }

    /// Converts canonical `mv_uv = prev_uv - curr_uv` into this backend's
    /// expected motion-vector units and signs.
    pub fn backend_motion_vector(self, mv_uv: [f32; 2], render_size: [u32; 2]) -> [f32; 2] {
        let c = self.conventions(render_size);
        [mv_uv[0] * c.mv_scale[0], mv_uv[1] * c.mv_scale[1]]
    }
}

/// Computes `(prev_rendered_pose, curr_rendered_pose)` for two frames within the
/// same simulation tick `(before, now)`.
///
/// Using rendered-frame poses rather than raw tick endpoints guarantees exact
/// zero motion when `prev_phase == curr_phase` (e.g., paused or duplicated frames)
/// and smooth sub-tick motion on high-refresh displays.
pub fn same_tick_frame_poses(
    before: Pose,
    now: Pose,
    prev_phase: f32,
    curr_phase: f32,
    epoch_changed: bool,
) -> (Pose, Pose) {
    if prev_phase == curr_phase {
        let p = Pose::between(before, now, curr_phase, epoch_changed);
        return (p, p);
    }
    (
        Pose::between(before, now, prev_phase, epoch_changed),
        Pose::between(before, now, curr_phase, epoch_changed),
    )
}

/// Multiplies a column-major 4x4 matrix by homogeneous point `(p.x, p.y, p.z, 1.0)`.
#[inline]
pub fn project_clip(m: &[f32; 16], p: Vec3) -> [f32; 4] {
    [
        m[0] * p.x + m[4] * p.y + m[8] * p.z + m[12],
        m[1] * p.x + m[5] * p.y + m[9] * p.z + m[13],
        m[2] * p.x + m[6] * p.y + m[10] * p.z + m[14],
        m[3] * p.x + m[7] * p.y + m[11] * p.z + m[15],
    ]
}

/// Multiplies a column-major 4x4 matrix by a 4D clip-space vector.
#[inline]
fn mul_mat4_vec4(m: &[f32; 16], v: [f32; 4]) -> [f32; 4] {
    [
        m[0] * v[0] + m[4] * v[1] + m[8] * v[2] + m[12] * v[3],
        m[1] * v[0] + m[5] * v[1] + m[9] * v[2] + m[13] * v[3],
        m[2] * v[0] + m[6] * v[1] + m[10] * v[2] + m[14] * v[3],
        m[3] * v[0] + m[7] * v[1] + m[11] * v[2] + m[15] * v[3],
    ]
}

/// Converts WebGPU/Exact3 NDC (`x` in `[-1, 1]` right, `y` in `[-1, 1]` up) to
/// top-left texture UV (`[0, 1]`, `+y` down).
#[inline]
pub fn ndc_to_uv(ndc: [f32; 2]) -> [f32; 2] {
    [ndc[0] * 0.5 + 0.5, 0.5 - ndc[1] * 0.5]
}

/// Converts top-left texture UV (`[0, 1]`, `+y` down) to WebGPU/Exact3 NDC.
#[inline]
pub fn uv_to_ndc(uv: [f32; 2]) -> [f32; 2] {
    [uv[0] * 2.0 - 1.0, 1.0 - uv[1] * 2.0]
}

/// Inputs for computing a frame-to-frame unjittered motion vector for a local point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionInput {
    pub local_pos: Vec3,
    pub prev_rendered_pose: Pose,
    pub curr_rendered_pose: Pose,
    pub prev_unjittered_vp: [f32; 16],
    pub curr_unjittered_vp: [f32; 16],
}

fn finalize_mv_uv(curr_uv: [f32; 2], prev_uv: [f32; 2]) -> [f32; 2] {
    let dx = prev_uv[0] - curr_uv[0];
    let dy = prev_uv[1] - curr_uv[1];
    if !dx.is_finite() || !dy.is_finite() {
        return BEHIND_CAMERA_MV_SENTINEL;
    }
    [dx.clamp(-MV_CLAMP, MV_CLAMP), dy.clamp(-MV_CLAMP, MV_CLAMP)]
}

/// Computes the canonical top-left UV motion vector `prev_uv - curr_uv` for a
/// local mesh point across consecutive rendered frames using unjittered `VP`
/// matrices.
///
/// Emits [`BEHIND_CAMERA_MV_SENTINEL`] (`[2.0, 2.0]`) whenever either clip `w`
/// is `<= 1e-5` or non-finite.
pub fn compute_motion_vector_uv(input: &MotionInput) -> [f32; 2] {
    let curr_world = input.curr_rendered_pose.transform(input.local_pos);
    let prev_world = input.prev_rendered_pose.transform(input.local_pos);
    let clip_curr = project_clip(&input.curr_unjittered_vp, curr_world);
    let clip_prev = project_clip(&input.prev_unjittered_vp, prev_world);
    if !clip_curr[3].is_finite()
        || !clip_prev[3].is_finite()
        || clip_curr[3] <= CLIP_W_EPSILON
        || clip_prev[3] <= CLIP_W_EPSILON
    {
        return BEHIND_CAMERA_MV_SENTINEL;
    }
    let curr_uv = ndc_to_uv([clip_curr[0] / clip_curr[3], clip_curr[1] / clip_curr[3]]);
    let prev_uv = ndc_to_uv([clip_prev[0] / clip_prev[3], clip_prev[1] / clip_prev[3]]);
    finalize_mv_uv(curr_uv, prev_uv)
}

/// Computes the motion vector directly in `backend`'s units and sign convention.
pub fn compute_motion_vector_for_backend(
    input: &MotionInput,
    backend: MotionBackend,
    render_size: [u32; 2],
) -> [f32; 2] {
    let mv_uv = compute_motion_vector_uv(input);
    backend.backend_motion_vector(mv_uv, render_size)
}

/// Reprojects a reverse-Z sky pixel (`depth == 0.0`, `z_ndc = 0.0`) at `curr_uv`
/// from the current unjittered camera back to the previous unjittered camera.
pub fn compute_sky_motion_vector_uv(
    curr_uv: [f32; 2],
    prev_unjittered_vp: &[f32; 16],
    curr_inv_unjittered_vp: &[f32; 16],
) -> [f32; 2] {
    let ndc = uv_to_ndc(curr_uv);
    // In reverse-Z infinite perspective, z_ndc = 0 corresponds to the far plane / sky.
    let world_h = mul_mat4_vec4(curr_inv_unjittered_vp, [ndc[0], ndc[1], 0.0, 1.0]);
    let prev_clip = mul_mat4_vec4(prev_unjittered_vp, world_h);
    if !prev_clip[3].is_finite() || prev_clip[3] <= CLIP_W_EPSILON {
        return BEHIND_CAMERA_MV_SENTINEL;
    }
    let prev_uv = ndc_to_uv([prev_clip[0] / prev_clip[3], prev_clip[1] / prev_clip[3]]);
    finalize_mv_uv(curr_uv, prev_uv)
}

/// General cofactor inverse for a column-major 4x4 matrix, returning `None` if singular.
pub fn invert_mat4(m: &[f32; 16]) -> Option<[f32; 16]> {
    let mut inv = [0.0_f64; 16];
    let a = |i: usize| m[i] as f64;
    inv[0] = a(5) * a(10) * a(15) - a(5) * a(11) * a(14) - a(9) * a(6) * a(15)
        + a(9) * a(7) * a(14)
        + a(13) * a(6) * a(11)
        - a(13) * a(7) * a(10);
    inv[4] = -a(4) * a(10) * a(15) + a(4) * a(11) * a(14) + a(8) * a(6) * a(15)
        - a(8) * a(7) * a(14)
        - a(12) * a(6) * a(11)
        + a(12) * a(7) * a(10);
    inv[8] = a(4) * a(9) * a(15) - a(4) * a(11) * a(13) - a(8) * a(5) * a(15)
        + a(8) * a(7) * a(13)
        + a(12) * a(5) * a(11)
        - a(12) * a(7) * a(9);
    inv[12] = -a(4) * a(9) * a(14) + a(4) * a(10) * a(13) + a(8) * a(5) * a(14)
        - a(8) * a(6) * a(13)
        - a(12) * a(5) * a(10)
        + a(12) * a(6) * a(9);
    inv[1] = -a(1) * a(10) * a(15) + a(1) * a(11) * a(14) + a(9) * a(2) * a(15)
        - a(9) * a(3) * a(14)
        - a(13) * a(2) * a(11)
        + a(13) * a(3) * a(10);
    inv[5] = a(0) * a(10) * a(15) - a(0) * a(11) * a(14) - a(8) * a(2) * a(15)
        + a(8) * a(3) * a(14)
        + a(12) * a(2) * a(11)
        - a(12) * a(3) * a(10);
    inv[9] = -a(0) * a(9) * a(15) + a(0) * a(11) * a(13) + a(8) * a(1) * a(15)
        - a(8) * a(3) * a(13)
        - a(12) * a(1) * a(11)
        + a(12) * a(3) * a(9);
    inv[13] = a(0) * a(9) * a(14) - a(0) * a(10) * a(13) - a(8) * a(1) * a(14)
        + a(8) * a(2) * a(13)
        + a(12) * a(1) * a(10)
        - a(12) * a(2) * a(9);
    inv[2] = a(1) * a(6) * a(15) - a(1) * a(7) * a(14) - a(5) * a(2) * a(15)
        + a(5) * a(3) * a(14)
        + a(13) * a(2) * a(7)
        - a(13) * a(3) * a(6);
    inv[6] = -a(0) * a(6) * a(15) + a(0) * a(7) * a(14) + a(4) * a(2) * a(15)
        - a(4) * a(3) * a(14)
        - a(12) * a(2) * a(7)
        + a(12) * a(3) * a(6);
    inv[10] = a(0) * a(5) * a(15) - a(0) * a(7) * a(13) - a(4) * a(1) * a(15)
        + a(4) * a(3) * a(13)
        + a(12) * a(1) * a(7)
        - a(12) * a(3) * a(5);
    inv[14] = -a(0) * a(5) * a(14) + a(0) * a(6) * a(13) + a(4) * a(1) * a(14)
        - a(4) * a(2) * a(13)
        - a(12) * a(1) * a(6)
        + a(12) * a(2) * a(5);
    inv[3] = -a(1) * a(6) * a(11) + a(1) * a(7) * a(10) + a(5) * a(2) * a(11)
        - a(5) * a(3) * a(10)
        - a(9) * a(2) * a(7)
        + a(9) * a(3) * a(6);
    inv[7] = a(0) * a(6) * a(11) - a(0) * a(7) * a(10) - a(4) * a(2) * a(11)
        + a(4) * a(3) * a(10)
        + a(8) * a(2) * a(7)
        - a(8) * a(3) * a(6);
    inv[11] = -a(0) * a(5) * a(11) + a(0) * a(7) * a(9) + a(4) * a(1) * a(11)
        - a(4) * a(3) * a(9)
        - a(8) * a(1) * a(7)
        + a(8) * a(3) * a(5);
    inv[15] = a(0) * a(5) * a(10) - a(0) * a(6) * a(9) - a(4) * a(1) * a(10)
        + a(4) * a(2) * a(9)
        + a(8) * a(1) * a(6)
        - a(8) * a(2) * a(5);

    let det = a(0) * inv[0] + a(1) * inv[4] + a(2) * inv[8] + a(3) * inv[12];
    if !det.is_finite() || det.abs() < 1e-18 {
        return None;
    }
    let inv_det = 1.0 / det;
    let mut out = [0.0_f32; 16];
    for i in 0..16 {
        let v = (inv[i] * inv_det) as f32;
        if !v.is_finite() {
            return None;
        }
        out[i] = v;
    }
    Some(out)
}

/// Resource handles and per-frame parameters passed to any [`UpscalerBackend`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UpscaleDispatch {
    pub render_size: [u32; 2],
    pub display_size: [u32; 2],
    pub jitter_px: [f32; 2],
    pub pre_exposure: f32,
    pub reset: bool,
    pub color: Handle<TextureView>,
    pub depth: Handle<TextureView>,
    pub motion: Handle<TextureView>,
    pub reactive: Handle<TextureView>,
    pub history_in: Handle<TextureView>,
    pub output: Handle<TextureView>,
    pub pass_id: u32,
}

/// Uniform seam implemented by the built-in portable WGSL TAAU/FSR3 backends and by
/// optional native adapters (MetalFX Temporal, FSR 2/3, DLSS).
pub trait UpscalerBackend {
    fn kind(&self) -> MotionBackend;

    /// Encodes compute/native upscale commands assuming any uniform buffer parameters
    /// have already been uploaded for this frame.
    fn encode(
        &mut self,
        dispatch: &UpscaleDispatch,
        commands: &mut Vec<Command>,
    ) -> Result<(), UpscaleError>;

    /// Unified single-call frame dispatch: uploads any per-frame uniform parameters into
    /// `bytes` and encodes the backend's commands into `commands`.
    ///
    /// Native adapters that do not use a WGSL uniform arena inherit the default
    /// implementation delegating to [`Self::encode`].
    fn encode_frame(
        &mut self,
        dispatch: &UpscaleDispatch,
        commands: &mut Vec<Command>,
        _bytes: &mut Vec<u8>,
    ) -> Result<(), UpscaleError> {
        self.encode(dispatch, commands)
    }
}
