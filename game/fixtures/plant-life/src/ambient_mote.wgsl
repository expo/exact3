// Instanced soft-glow pollen/firefly quad rendered via `Command::DrawIndexedIndirect`
// from the compute-compacted `visible_motes` storage buffer over Plant Life's picture.

struct VisibleMote {
    pos_radius_alpha: vec4f,
    color: vec4f,
};

struct ViewParams {
    aspect: f32,
    twilight: f32,
    time_s: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> view: ViewParams;
@group(0) @binding(1) var<storage, read> visible_motes: array<VisibleMote>;

struct VOut {
    @builtin(position) pos: vec4f,
    @location(0) color: vec4f,
    @location(1) uv: vec2f,
};

@vertex fn vs_ambient_mote(
    @location(0) corner: vec2f,
    @builtin(instance_index) inst: u32,
) -> VOut {
    let mote = visible_motes[inst];
    let r = mote.pos_radius_alpha.z;
    var offset = corner * r;
    if view.aspect > 1.0 {
        offset.x = offset.x / view.aspect;
    } else {
        offset.y = offset.y * view.aspect;
    }
    var out: VOut;
    out.pos = vec4f(mote.pos_radius_alpha.x + offset.x, mote.pos_radius_alpha.y + offset.y, 0.0, 1.0);
    out.color = mote.color;
    out.uv = corner;
    return out;
}

@fragment fn fs_ambient_mote(v: VOut) -> @location(0) vec4f {
    let dist = length(v.uv);
    let glow = smoothstep(1.0, 0.0, dist);
    let core = smoothstep(0.45, 0.0, dist);
    let rgb = mix(v.color.rgb, vec3f(1.0, 0.99, 0.92), core * 0.7);
    let alpha = v.color.a * glow * glow;
    return vec4f(rgb, alpha);
}
