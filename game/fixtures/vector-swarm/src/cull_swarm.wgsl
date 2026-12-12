// Vector Swarm (LLP 1239). A single invocation scans at most 64 inputs.
// Opaque overlaps follow snapshot order, including across culled gaps.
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
@group(0) @binding(3) var<storage, read_write> indirect: array<u32, 5>;

@compute @workgroup_size(1)
fn cull_main() {
    let capacity = min(arrayLength(&input_drones), arrayLength(&visible_instances));
    let count = min(params.drone_count, capacity);
    var alive = 0u;
    var visible = 0u;
    for (var idx = 0u; idx < count; idx++) {
        let d = input_drones[idx];
        if d.vel_alive_phase.z < 0.5 {
            continue;
        }
        alive++;
        let drone = d.pos_radius_kind;
        if any(abs(drone.xy) > vec2f(0.96)) {
            continue;
        }

        let kind = u32(drone.w + 0.5);
        var color = vec4f(0.15, 0.95, 1.0, 1.0);
        if kind == 1u {
            color = vec4f(1.0, 0.25, 0.72, 1.0);
        } else if kind == 2u {
            color = vec4f(1.0, 0.82, 0.22, 1.0);
        }
        let angle = params.time * (1.5 + f32(kind) * 0.7) + f32(idx) * 0.45;
        visible_instances[visible] = VisibleInstance(vec4f(drone.xyz, angle), color);
        visible++;
    }
    indirect[1] = visible;

    // DrawIndexed uses the live count. Collapse any slots left by live
    // drones outside the bounds so the draw cannot reuse old instances.
    for (var i = visible; i < alive; i++) {
        visible_instances[i].pos_radius_angle = vec4f(0.0);
    }
}
