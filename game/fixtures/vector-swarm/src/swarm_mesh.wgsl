// Instanced neon star-drone mesh rendered via `Command::DrawIndexedIndirect`
// from the compute-compacted `visible_instances` storage buffer (LLP 1239).

struct VisibleInstance {
    pos_radius_angle: vec4f,
    color: vec4f,
};

struct ViewParams {
    aspect: f32,
    pulse_r: f32,
    pulse_alpha: f32,
    time: f32,
};

@group(0) @binding(0) var<uniform> view: ViewParams;
@group(0) @binding(1) var<storage, read> visible_instances: array<VisibleInstance>;

struct VOut {
    @builtin(position) pos: vec4f,
    @location(0) color: vec4f,
    @location(1) radial: f32,
};

@vertex fn vs_drone(
    @location(0) local_pos: vec2f,
    @location(1) radial: f32,
    @builtin(instance_index) inst: u32,
) -> VOut {
    let item = visible_instances[inst];
    let c = cos(item.pos_radius_angle.w);
    let s = sin(item.pos_radius_angle.w);
    let rot = vec2f(
        local_pos.x * c - local_pos.y * s,
        local_pos.x * s + local_pos.y * c,
    );
    let r = item.pos_radius_angle.z;
    var world = item.pos_radius_angle.xy + rot * r;
    // Aspect-correct X or Y so drones stay circular on portrait phones and landscape windows.
    if view.aspect > 1.0 {
        world.x = world.x / view.aspect;
    } else {
        world.y = world.y * view.aspect;
    }
    var out: VOut;
    out.pos = vec4f(world.x, -world.y, 0.0, 1.0);
    out.color = item.color;
    out.radial = radial;
    return out;
}

@fragment fn fs_drone(v: VOut) -> @location(0) vec4f {
    // Bright white-hot core fading to saturated neon rim.
    let core = smoothstep(0.55, 0.0, v.radial);
    let rgb = mix(v.color.rgb, vec3f(1.0, 1.0, 1.0), core * 0.65);
    return vec4f(rgb, 1.0);
}
