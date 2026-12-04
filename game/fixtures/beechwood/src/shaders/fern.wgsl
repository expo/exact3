// Ferns gone bronze: each frond an arching strip, its pinnae combed along the
// rachis and slanting toward the tip, each pinna lobed, lit through like a leaf.

const FROND_SEGMENTS: u32 = 14u;

struct FrondPlaced {
    world: vec3f,
    uv: vec2f,
    normal: vec3f,
    item: u32,
}

struct FrondOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) uv: vec2f,
    @location(2) normal: vec3f,
    @location(3) @interpolate(flat) item: u32,
    @location(4) @interpolate(flat) eye: vec3f,
}

fn frond_place(vid: u32, instance: u32) -> FrondPlaced {
    let per = FROND_SEGMENTS * 6u;
    let record = exact_record(instance);
    let index = record.payload + vid / per;
    let it = grove_items[index];
    let local = vid % per;
    let seg = local / 6u;
    let corner = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u)[local % 6u];
    let s = (f32(seg) + select(0.0, 1.0, corner >= 2u)) / f32(FROND_SEGMENTS);
    let q = select(-1.0, 1.0, corner == 1u || corner == 2u);
    let base = it.a.xyz;
    let len = it.a.w;
    let dir = oct_decode(it.b.x);
    let side0 = oct_decode(it.b.y);
    let curl = byte_of(it.b.w, 0u);
    let width = byte_of(it.b.w, 2u);
    let droop = byte_of(it.b.w, 3u);
    let e0 = asin(clamp(dir.y, -1.0, 1.0));
    let flat_dir = normalize(vec3f(dir.x, 0.0, dir.z) + vec3f(1e-5, 0.0, 0.0));
    let k = 0.5 + curl * 2.4;
    let e = e0 - k * s;
    let along = len * (sin(e0) - sin(e)) / k;
    let rise = len * (cos(e) - cos(e0)) / k;
    let spine = base + flat_dir * along + vec3f(0.0, rise, 0.0);
    let tangent = normalize(flat_dir * cos(e) + vec3f(0.0, sin(e), 0.0));
    let twist = droop * s * 0.9;
    let side1 = normalize(side0 - tangent * dot(side0, tangent));
    let side = normalize(side1 * cos(twist) + cross(tangent, side1) * sin(twist));
    let w = len * 0.2 * (0.6 + 0.4 * width) * pow(sin(PI * clamp(s * 1.04, 0.0, 1.0)), 0.55) * (1.0 - 0.3 * s);
    let t = seconds();
    let phase = dot(base, vec3f(0.3, 0.0, 0.2)) + f32(it.b.z & 63u) * 0.1;
    let sway = wind(spine, 0.35 + 0.65 * s, t, phase, gust_of(record.word0, t));
    var out: FrondPlaced;
    out.world = spine + side * (q * w) + sway * 1.6;
    out.uv = vec2f(q, s);
    out.normal = normalize(cross(side, tangent));
    out.item = index;
    return out;
}

@vertex
fn frond_vertex(@builtin(vertex_index) vid: u32, @builtin(instance_index) instance: u32) -> FrondOut {
    let f = frond_place(vid, instance);
    var out: FrondOut;
    out.world = f.world;
    out.position = exact_clip(f.world);
    out.uv = f.uv;
    out.normal = f.normal;
    out.item = f.item;
    out.eye = eye_position();
    return out;
}

@vertex
fn frond_depth_vertex(@builtin(vertex_index) vid: u32, @builtin(instance_index) instance: u32) -> DepthOut {
    let f = frond_place(vid, instance);
    var out: DepthOut;
    out.position = exact_clip(f.world);
    out.uv = f.uv;
    out.item = f.item;
    return out;
}

// How far inside the frond a point is (negative inside), in pinna widths, and
// which pinna it is on.
fn frond_shape(uv: vec2f) -> vec2f {
    let a = abs(uv.x);
    let count = 22.0;
    let slant = 0.5;
    let sp = uv.y * count - a * slant * count * 0.35;
    let j = floor(sp);
    let across = abs(fract(sp) - 0.5);
    let lobes = 0.06 * sin(a * 34.0);
    let width_here = 0.36 * (1.0 - pow(a, 1.6)) + lobes;
    var d = across - width_here;
    // The rachis, and the bare stipe at the frond's foot.
    let rachis = a - 0.045;
    d = min(d, rachis);
    d = select(d, rachis, uv.y < 0.12);
    return vec2f(d, j);
}

@fragment
fn frond_depth_fragment(in: DepthOut) {
    if (frond_shape(in.uv).x > 0.0) {
        discard;
    }
}

@fragment
fn frond_fragment(in: FrondOut) -> LeafPixel {
    let shape = frond_shape(in.uv);
    let footprint = length(fwidth(vec2f(in.uv.x, in.uv.y * 22.0))) * 0.7;
    let it = grove_items[in.item];
    let seed = it.b.z;
    var out: LeafPixel;
    let far = smoothstep(0.5, 1.4, footprint);
    let sharp = clamp(0.5 - shape.x / max(footprint, 1e-4), 0.0, 1.0);
    let cover = mix(sharp, 0.55 * (1.0 - smoothstep(0.7, 1.0, abs(in.uv.x))), far);
    out.mask = coverage_mask(cover, in.position.xy, hash_u(seed + u32(shape.y)));
    if (out.mask == 0u) {
        discard;
    }
    let colour = clamp(byte_of(it.b.w, 1u) + (rnd(seed, u32(shape.y)) - 0.5) * 0.2 + in.uv.y * 0.15, 0.0, 1.0);
    let green = vec3f(0.16, 0.28, 0.05);
    let gold = vec3f(0.55, 0.4, 0.09);
    let rust = vec3f(0.46, 0.18, 0.05);
    let brown = vec3f(0.2, 0.09, 0.035);
    var albedo = mix(green, gold, smoothstep(0.0, 0.4, colour));
    albedo = mix(albedo, rust, smoothstep(0.4, 0.75, colour));
    albedo = mix(albedo, brown, smoothstep(0.8, 1.0, colour));
    // Tips of the pinnae browner; the rachis a pale straw.
    albedo = mix(albedo, brown, smoothstep(0.75, 1.0, abs(in.uv.x)) * 0.6);
    let rachis = 1.0 - smoothstep(0.03, 0.05, abs(in.uv.x));
    albedo = mix(albedo, vec3f(0.45, 0.33, 0.16), rachis);
    let n = normalize(in.normal);
    let c = shade_leaf(in.world, in.eye, n, albedo, rachis * 0.5, 0.75, 1.2);
    out.colour = vec4f(c, 1.0);
    return out;
}
