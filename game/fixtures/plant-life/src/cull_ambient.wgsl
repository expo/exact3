// Compute-cull shader for Plant Life's native ambient firefly/pollen overlay.
//
// Evaluates 96 deterministic drifting garden motes on the GPU, culls motes outside
// the screen bounds or faded below visibility, compacts visible motes into
// `visible_motes`, and atomically increments `indirect[1]` (instanceCount) to drive
// `Command::DrawIndexedIndirect` (or direct `Command::DrawIndexed` fallback).
//
// `indirect` layout matches 20-byte `DrawIndexedIndirectArgs`:
//   [0] index_count    = 6u (2-triangle glowing soft sprite quad)
//   [1] instance_count = atomic counter of compacted visible motes
//   [2] first_index    = 0u
//   [3] base_vertex    = 0u
//   [4] first_instance = 0u

struct MoteSeed {
    base_pos_size: vec4f,   // (x_norm, y_norm, radius_ndc, phase)
    drift_speed_hue: vec4f, // (drift_x, drift_y, pulse_hz, warm_mix)
};

struct VisibleMote {
    pos_radius_alpha: vec4f, // (x_ndc, y_ndc, radius_ndc, alpha)
    color: vec4f,            // (r, g, b, a)
};

struct CullParams {
    mote_count: u32,
    time_s: f32,
    twilight: f32, // 0.0 = daytime golden pollen, 1.0 = twilight/night fireflies
    aspect: f32,
};

@group(0) @binding(0) var<uniform> params: CullParams;
@group(0) @binding(1) var<storage, read> seeds: array<MoteSeed>;
@group(0) @binding(2) var<storage, read_write> visible_motes: array<VisibleMote>;
@group(0) @binding(3) var<storage, read_write> indirect: array<atomic<u32>, 5>;

@compute @workgroup_size(64, 1, 1)
fn cull_ambient_main(@builtin(global_invocation_id) gid: vec3u) {
    let idx = gid.x;
    if idx >= params.mote_count {
        return;
    }
    let s = seeds[idx];
    let t = params.time_s;
    let phase = s.base_pos_size.w;

    // Gentle drifting path wrapping smoothly across the garden viewport.
    let raw_x = s.base_pos_size.x + t * s.drift_speed_hue.x + sin(t * 0.65 + phase) * 0.06;
    let raw_y = s.base_pos_size.y + t * s.drift_speed_hue.y + cos(t * 0.52 + phase * 1.3) * 0.05;
    let x = fract(raw_x * 0.5 + 0.5) * 2.0 - 1.0;
    let y = fract(raw_y * 0.5 + 0.5) * 2.0 - 1.0;

    // Keep motes softly inside viewport margins and away from extreme top/bottom HUD strips.
    if abs(x) > 0.94 || y < -0.78 || y > 0.80 {
        return;
    }

    let twinkle = 0.5 + 0.5 * sin(t * s.drift_speed_hue.z + phase * 2.1);
    let alpha = mix(0.26 + 0.30 * twinkle, 0.38 + 0.56 * twinkle * twinkle, params.twilight);
    if alpha < 0.14 {
        return;
    }

    let slot = atomicAdd(&indirect[1], 1u);
    let warm = s.drift_speed_hue.w;
    // Daytime: warm golden pollen; twilight/night: luminous chartreuse-amber fireflies.
    let day_col = mix(vec3f(1.0, 0.90, 0.52), vec3f(1.0, 0.96, 0.78), warm);
    let night_col = mix(vec3f(0.84, 1.0, 0.36), vec3f(1.0, 0.80, 0.28), warm);
    let rgb = mix(day_col, night_col, params.twilight);
    let radius = s.base_pos_size.z * mix(0.85, 1.30, params.twilight) * (0.82 + 0.34 * twinkle);

    visible_motes[slot] = VisibleMote(
        vec4f(x, y, radius, alpha),
        vec4f(rgb, alpha),
    );
}
