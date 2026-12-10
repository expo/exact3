// Compute-cull shader for Vector Swarm (LLP 1239):
// Reads up to 64 arena drones, culls dead or out-of-bounds entries, compacts visible
// instances into `visible_instances`, and atomically increments `indirect.instance_count`
// to drive `Command::DrawIndexedIndirect` (or fallback `DrawIndexed`).
//
// `indirect` layout matches 20-byte `DrawIndexedIndirectArgs`:
//   [0] index_count    = 18u (6 triangles for neon hex/star drone)
//   [1] instance_count = atomic counter of compacted visible drones
//   [2] first_index    = 0u
//   [3] base_vertex    = 0u
//   [4] first_instance = 0u

struct DroneInput {
    pos_radius_kind: vec4f, // (x, y, radius, kind_f32)
    vel_alive_phase: vec4f, // (vx, vy, alive_f32, phase_f32)
};

struct VisibleInstance {
    pos_radius_angle: vec4f, // (x, y, radius, spin_angle)
    color: vec4f,            // (r, g, b, a)
};

struct CullParams {
    drone_count: u32,
    aspect: f32,
    time: f32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> params: CullParams;
@group(0) @binding(1) var<storage, read> input_drones: array<DroneInput>;
@group(0) @binding(2) var<storage, read_write> visible_instances: array<VisibleInstance>;
@group(0) @binding(3) var<storage, read_write> indirect: array<atomic<u32>, 5>;

@compute @workgroup_size(64, 1, 1)
fn cull_main(@builtin(global_invocation_id) gid: vec3u) {
    let idx = gid.x;
    if idx >= params.drone_count {
        return;
    }
    let d = input_drones[idx];
    if d.vel_alive_phase.z < 0.5 {
        return;
    }
    let x = d.pos_radius_kind.x;
    let y = d.pos_radius_kind.y;
    if abs(x) > 0.96 || abs(y) > 0.96 {
        return;
    }
    let slot = atomicAdd(&indirect[1], 1u);
    let kind = u32(d.pos_radius_kind.w + 0.5);
    var color = vec4f(0.15, 0.95, 1.0, 1.0);
    if kind == 1u {
        color = vec4f(1.0, 0.25, 0.72, 1.0);
    } else if kind == 2u {
        color = vec4f(1.0, 0.82, 0.22, 1.0);
    }
    let angle = params.time * (1.5 + f32(kind) * 0.7) + f32(idx) * 0.45;
    visible_instances[slot] = VisibleInstance(
        vec4f(x, y, d.pos_radius_kind.z, angle),
        color,
    );
}
