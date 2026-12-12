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
    direct_count: u32,
};

// first_index and base_vertex are zero for this mesh. Use their two words
// as rejection masks only during culling and restore both before the draw.
struct DrawArgs {
    index_count: u32,
    instance_count: u32,
    rejected: array<atomic<u32>, 2>,
    first_instance: u32,
};

@group(0) @binding(0) var<uniform> params: CullParams;
@group(0) @binding(1) var<storage, read> input_drones: array<DroneInput>;
@group(0) @binding(2) var<storage, read_write> visible_instances: array<VisibleInstance>;
@group(0) @binding(3) var<storage, read_write> indirect: DrawArgs;

@compute @workgroup_size(64)
fn cull_main(@builtin(local_invocation_index) idx: u32) {
    let n = min(params.drone_count, 64u);
    let bit = 1u << (idx % 32u);
    var drone: vec4f;
    var visible = false;
    if idx < n {
        let d = input_drones[idx];
        drone = d.pos_radius_kind;
        visible = d.vel_alive_phase.z >= 0.5 && all(abs(drone.xy) <= vec2f(0.96));
        if !visible {
            atomicOr(&indirect.rejected[idx / 32u], bit);
        }
    }
    storageBarrier();

    // Read only the words needed to count earlier rejections. Lane zero
    // also needs the full count, even if its own input was culled.
    var low = 0u;
    var high = 0u;
    if visible || idx == 0u {
        low = atomicLoad(&indirect.rejected[0]);
        if idx >= 32u || idx == 0u {
            high = atomicLoad(&indirect.rejected[1]);
        }
    }
    storageBarrier();

    if idx == 0u {
        let count = n - countOneBits(low) - countOneBits(high);
        indirect.instance_count = count;
        atomicStore(&indirect.rejected[0], 0u);
        atomicStore(&indirect.rejected[1], 0u);
        // DrawIndexed includes live drones outside the bounds. Collapse
        // those extra slots so the draw cannot reuse old instances.
        for (var i = count; i < min(params.direct_count, n); i++) {
            visible_instances[i].pos_radius_angle = vec4f(0.0);
        }
    }
    if !visible {
        return;
    }

    let earlier = bit - 1u;
    let skipped = select(countOneBits(low & earlier),
                         countOneBits(low) + countOneBits(high & earlier), idx >= 32u);
    let kind = u32(drone.w + 0.5);
    var color = vec4f(0.15, 0.95, 1.0, 1.0);
    if kind == 1u {
        color = vec4f(1.0, 0.25, 0.72, 1.0);
    } else if kind == 2u {
        color = vec4f(1.0, 0.82, 0.22, 1.0);
    }
    let angle = params.time * (1.5 + f32(kind) * 0.7) + f32(idx) * 0.45;
    visible_instances[idx - skipped] = VisibleInstance(vec4f(drone.xyz, angle), color);
}
