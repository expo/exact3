//! Unified WGSL for sprites, signed-distance shapes, and built-in bitmap digits.

#[cfg(not(exact_baked_shaders))]
use exact_game_core::data::{text, Replaced};

/// `depth_2d` is the 2D depth rule: a look's clip depth times `1 + layer / 2^22`,
/// its layer clamped to -127..=127, and a point on or inside the near plane kept there
/// (the crate's docs say why). A product of a depth of zero or more is zero or more,
/// so the far plane needs no bound. A point outside keeps the product, so a primitive
/// that crosses a plane is scaled alike at both ends.
#[cfg(not(exact_baked_shaders))]
const WGSL: &str = r#"struct Payload2d {
    a: vec4f,
    b: vec4f,
    c: vec2f,
    aux: u32,
    extra: u32,
}
@group(1) @binding(0) var<storage, read> payloads_2d: array<Payload2d>;
@group(1) @binding(1) var sprite_atlas: texture_2d<f32>;
@group(1) @binding(2) var sprite_sampler: sampler;
DIGIT_BINDING

struct VertexOut {
    @builtin(position) position: vec4f,
    @location(0) uv_or_local: vec2f,
    @location(1) colour: vec4f,
    @location(2) @interpolate(flat) payload_index: u32,
    @location(3) @interpolate(flat) meta_word: u32,
}

fn depth_2d(p: vec4f, word: u32) -> vec4f {
    let z = p.z * (1.0 + f32(clamp(bitcast<i32>(word) >> 16u, -127, 127)) * 0x1p-22f);
    return vec4f(p.xy, select(z, min(z, p.w), p.z <= p.w), p.w);
}

@vertex
fn sprite_vertex(@location(0) corner: vec2f, @builtin(instance_index) instance: u32) -> VertexOut {
    let record = exact_record(instance);
    let p = payloads_2d[record.payload];
    let pose = exact_pose(record.pose);
    let kind = record.word1 & 0xfu;
    var out: VertexOut;
    if (kind <= 1u) {
        let local = (vec2f(corner.x + 0.5, corner.y + 0.5) - p.a.zw) * p.a.xy + p.c;
        out.position = exact_clip(exact_world(pose, vec3f(local, 0.0)));
        out.uv_or_local = mix(p.b.xy, p.b.zw, vec2f(corner.x + 0.5, 0.5 - corner.y));
    } SHAPE_VERTEX
    out.position = depth_2d(out.position, record.word1);
    out.colour = unpack4x8unorm(record.word0);
    out.payload_index = record.payload;
    out.meta_word = record.word1;
    return out;
}

DISTANCE_FUNCTIONS
@fragment
fn sprite_fragment(in: VertexOut) -> @location(0) vec4f {
    let kind = in.meta_word & 0xfu;
    let blend = (in.meta_word >> 4u) & 0x3u;
    SHAPE_EVALUATION
    if (kind == 0u) {
        let s = textureSampleLevel(sprite_atlas, sprite_sampler, in.uv_or_local, 0.0) * in.colour;
        return select(s, vec4f(s.rgb, 1.0), blend == 0u);
    }
DIGIT_FRAGMENT
SHAPE_FRAGMENT
}
"#;

/// Breaks the layer's depth on purpose, for an acceptance check to refuse.
#[cfg(all(debug_assertions, not(exact_baked_shaders)))]
pub(crate) fn seed_depth(source: String, seed: crate::LayerDepthSeed) -> String {
    use crate::LayerDepthSeed::*;
    let (from, to) = match seed {
        Omitted => ("out.position = depth_2d(out.position, record.word1);", ""),
        Reversed => ("(1.0 + f32(", "(1.0 - f32("),
        Unclamped => (
            "clamp(bitcast<i32>(word) >> 16u, -127, 127)",
            "bitcast<i32>(word) >> 16u",
        ),
        Fine => ("0x1p-22f", "0x1p-26f"),
        PastPlane => ("select(z, min(z, p.w), p.z <= p.w)", "z"),
    };
    assert!(source.contains(from), "the seed {from:?} matches nothing");
    source.replaced(from, to)
}

#[cfg(not(exact_baked_shaders))]
#[derive(Default)]
pub(crate) struct Parts {
    vertex: String,
    distance: String,
    evaluation: &'static str,
    finish: Option<&'static str>,
    binding: &'static str,
    digit: &'static str,
    #[cfg(debug_assertions)]
    fixed_digit_strip: bool,
}

#[cfg(exact_baked_shaders)]
#[derive(Default)]
pub(crate) struct Parts;

#[cfg(not(exact_baked_shaders))]
pub(crate) fn source(parts: Parts) -> String {
    let digit_atlas = "vec2f(textureDimensions(text_atlas))";
    #[cfg(debug_assertions)]
    let digit_atlas = if parts.fixed_digit_strip {
        "vec2f(475.0, 7.0)"
    } else {
        digit_atlas
    };
    WGSL.replaced("DIGIT_BINDING", parts.binding)
        .replaced("SHAPE_VERTEX", &parts.vertex)
        .replaced("DISTANCE_FUNCTIONS", &parts.distance)
        .replaced("DIGIT_FRAGMENT", parts.digit)
        .replaced("DIGIT_ATLAS", digit_atlas)
        .replaced("SHAPE_EVALUATION", parts.evaluation)
        .replaced(
            "SHAPE_FRAGMENT",
            parts.finish.unwrap_or("return vec4f(0.0);"),
        )
}

#[cfg(not(exact_baked_shaders))]
pub(crate) fn patch_text(source: String) -> String {
    source
        .replaced(
            "@group(1) @binding(2) var sprite_sampler: sampler;",
            "@group(1) @binding(2) var sprite_sampler: sampler;\n@group(1) @binding(4) var text_atlas: texture_2d<f32>;",
        )
        .replaced(
            "if (kind <= 1u)",
            "if (kind <= 1u || kind == 9u || kind == 10u)",
        )
        .replaced(
            "return select(s, vec4f(s.rgb, 1.0), blend == 0u);\n    }",
            &text(&[
                "return select(s, vec4f(s.rgb, 1.0), blend == 0u);\n    }\n",
                TEXT_FRAGMENT,
            ]),
        )
}

#[cfg(not(exact_baked_shaders))]
pub(crate) fn patch_pixel(source: String, snapping: bool) -> String {
    let snap = if snapping {
        "if pixel_view_2d.snapping != 0u { let origin = pixel_parallax(pose, vec3f(0.0), factor); let origin_ndc = origin.xy / origin.w; var virtual_position = (origin_ndc * vec2f(0.5, -0.5) + vec2f(0.5)) * exact_globals.viewport; virtual_position = sign(virtual_position) * floor(abs(virtual_position) + vec2f(0.5)); let snapped_ndc = (virtual_position / exact_globals.viewport - vec2f(0.5)) * vec2f(2.0, -2.0); clip = vec4f(clip.xy + (snapped_ndc - origin_ndc) * clip.w, clip.zw); }"
    } else {
        ""
    };
    let pixel_fn = PIXEL_FUNCTION.replaced("PIXEL_SNAP", snap);
    source
        .replaced(
            "@group(1) @binding(2) var sprite_sampler: sampler;",
            "@group(1) @binding(2) var sprite_sampler: sampler;\nstruct PixelView2d { camera: vec3f, snapping: u32 }\n@group(1) @binding(5) var<uniform> pixel_view_2d: PixelView2d;",
        )
        .replaced("@vertex", &text(&[&pixel_fn, "\n\n@vertex"]))
        .replaced(
            "    var out: VertexOut;",
            "    let parallax = bitcast<f32>(p.extra);\n    var out: VertexOut;",
        )
        .replaced("exact_clip(exact_world(pose, ", "pixel_clip(pose, ")
        .replaced(", 0.0)))", ", 0.0), parallax)")
}

#[cfg(not(exact_baked_shaders))]
const PIXEL_FUNCTION: &str = r#"fn pixel_parallax(pose: ExactPose, local: vec3f, factor: f32) -> vec4f {
    var world = exact_world(pose, local);
    world += pixel_view_2d.camera * (1.0 - factor);
    return exact_clip(world);
}
fn pixel_clip(pose: ExactPose, local: vec3f, factor: f32) -> vec4f {
    var clip = pixel_parallax(pose, local, factor);
    PIXEL_SNAP
    return clip;
}"#;

#[cfg(not(exact_baked_shaders))]
pub(crate) fn numbers(parts: &mut Parts, shared: bool, _fixed_strip: bool) {
    parts
        .vertex
        .push_str(" if (kind == 1u) { out.uv_or_local = vec2f(corner.x + 0.5, 0.5 - corner.y); }");
    if shared {
        parts.digit = DIGIT_FRAGMENT_SHARED;
        #[cfg(debug_assertions)]
        {
            parts.fixed_digit_strip = _fixed_strip;
        }
    } else {
        parts.binding = "@group(1) @binding(3) var digit_atlas: texture_2d<f32>;";
        parts.digit = DIGIT_FRAGMENT;
    }
}

#[cfg(not(exact_baked_shaders))]
pub(crate) fn shapes(
    parts: &mut Parts,
    narrow: bool,
    unwrapped: bool,
    rim_depth: bool,
    radial_caps: bool,
) {
    parts.vertex = text(&["else { ", SHAPE_VERTEX, " }"]);
    let finish = if rim_depth {
        "if (shape.a <= 0.0) { discard; } return shape;"
    } else {
        "if (shape.a <= 0.0) { discard; } if (blend == 0u) { let rim = (in.meta_word & 128u) != 0u; if ((!rim && shape.a < 1.0) || (rim && shape.a >= 1.0)) { discard; } } return shape;"
    };
    {
        let mut distance = DISTANCE.to_owned();
        if !unwrapped {
            distance = distance.replaced("let sweep = to_a - from_a;", "let delta = to_a - from_a; var sweep = delta; if (delta < 0.0) { sweep = delta - floor(delta / 6.283185307179586) * 6.283185307179586; }")
        .replaced("0.5 * (from_a + to_a)", "from_a + 0.5 * sweep");
        }
        let mut fragment = SHAPE_COLOUR.to_owned();
        if radial_caps {
            fragment = fragment.replaced("CAP_METRIC", OLD_CAP_METRIC);
        } else {
            fragment = fragment.replaced("CAP_METRIC", CAP_METRIC);
        }
        fragment = fragment.replaced("PIXEL_SCALE", if narrow { "0.1" } else { "1.0" });
        let colour = "\nfn shape_colour(in: VertexOut) -> vec4f { ";
        parts.distance = text(&[&distance, colour, &fragment, " }"]);
    }
    parts.evaluation = "let shape = shape_colour(in);";
    parts.finish = Some(finish);
}

#[cfg(not(exact_baked_shaders))]
const SHAPE_VERTEX: &str = r#"        let center = p.a.xy;
        let c0 = exact_clip(exact_world(pose, vec3f(center, 0.0)));
        let cx = exact_clip(exact_world(pose, vec3f(center + vec2f(1.0, 0.0), 0.0)));
        let cy = exact_clip(exact_world(pose, vec3f(center + vec2f(0.0, 1.0), 0.0)));
        let ndc0 = c0.xy / c0.w;
        let ppu_x = max(length((cx.xy / cx.w - ndc0) * 0.5 * exact_globals.viewport), 1e-4);
        let ppu_y = max(length((cy.xy / cy.w - ndc0) * 0.5 * exact_globals.viewport), 1e-4);
        let pad = vec2f(p.c.x) + vec2f(2.0 / ppu_x, 2.0 / ppu_y);
        let local = center + corner * 2.0 * (p.a.zw + pad);
        out.uv_or_local = local;
        out.position = exact_clip(exact_world(pose, vec3f(local, 0.0)));
"#;

#[cfg(not(exact_baked_shaders))]
const DISTANCE: &str = r#"fn sdf_box(p: vec2f, half: vec2f, r: f32) -> f32 {
    let q = abs(p) - (half - vec2f(r));
    return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn sdf_arc(pt: vec2f, radius: f32, hw: f32, from_a: f32, to_a: f32) -> f32 {
    let sweep = to_a - from_a;
    if (sweep <= 0.0) { return 1e6; }
    if (sweep >= 6.283185307179586) { return abs(length(pt) - radius) - hw; }
    let mid = 0.5 * (from_a + to_a);
    let cm = cos(mid);
    let sm = sin(mid);
    let q = vec2f(pt.x * cm + pt.y * sm, abs(-pt.x * sm + pt.y * cm));
    let sc = vec2f(cos(0.5 * sweep), sin(0.5 * sweep));
    let d_cap = q.y * sc.x - q.x * sc.y;
    let d_rad = abs(length(q) - radius) - hw;
    if (d_cap <= 0.0) { return select(d_rad, max(d_rad, d_cap), d_rad <= 0.0); }
    let t = clamp(dot(q, sc), max(radius - hw, 0.0), radius + hw);
    return length(q - sc * t);
}

fn arc_gradient(pt: vec2f, radius: f32, hw: f32, from_a: f32, to_a: f32) -> vec2f {
    let sweep = to_a - from_a;
    if (sweep >= 6.283185307179586) { return normalize(pt); }
    let mid = 0.5 * (from_a + to_a);
    let c = cos(mid);
    let s = sin(mid);
    let rotated = vec2f(pt.x * c + pt.y * s, -pt.x * s + pt.y * c);
    let q = vec2f(rotated.x, abs(rotated.y));
    let sc = vec2f(cos(0.5 * sweep), sin(0.5 * sweep));
    let cap = q.y * sc.x - q.x * sc.y;
    let rad = abs(length(q) - radius) - hw;
    var g = normalize(q);
    if (cap > 0.0) {
        let t = clamp(dot(q, sc), max(radius - hw, 0.0), radius + hw);
        g = normalize(q - sc * t);
    } else if (rad <= 0.0 && cap >= rad) { g = vec2f(-sc.y, sc.x); }
    g.y *= select(-1.0, 1.0, rotated.y >= 0.0);
    return vec2f(g.x * c - g.y * s, g.x * s + g.y * c);
}

"#;

#[cfg(not(exact_baked_shaders))]
const DIGIT_FRAGMENT: &str = r#"    if (kind == 1u) {
        let digit = (in.meta_word>>8u)&0xffu;
        let cell = min(vec2u(in.uv_or_local * vec2f(5.0, 7.0)), vec2u(4u, 6u));
        if (textureLoad(digit_atlas, vec2u(digit * 5u, 0u) + cell, 0).a < 0.5) { discard; }
        return select(in.colour, vec4f(in.colour.rgb, 1.0), blend == 0u);
    }
"#;

#[cfg(not(exact_baked_shaders))]
const DIGIT_FRAGMENT_SHARED: &str = r#"    if (kind == 1u) {
        let digit = (in.meta_word>>8u)&0xffu;
        var ascii = digit+16u;
        if(digit==10u) { ascii=13u; }
        else if(digit==11u) { ascii=14u; }
        else if(digit==12u) { ascii=26u; }
        else if(digit==13u) { ascii=5u; }
        let cell = min(vec2u(in.uv_or_local * vec2f(5.0, 7.0)), vec2u(4u, 6u));
        let uv = (vec2f(vec2u(ascii * 5u, 0u) + cell) + vec2f(0.5))/DIGIT_ATLAS;
        if(textureSampleLevel(text_atlas, sprite_sampler, uv, 0.0).a<0.5) { discard; }
        return select(in.colour, vec4f(in.colour.rgb, 1.0), blend == 0u);
    }
"#;

#[cfg(not(exact_baked_shaders))]
const TEXT_FRAGMENT: &str = r#"    if (kind == 9u) {
        let s = textureSampleLevel(text_atlas, sprite_sampler, in.uv_or_local, 0.0) * in.colour;
        return select(s, vec4f(s.rgb, 1.0), blend == 0u);
    }
    if (kind == 10u) { discard; }
"#;

#[cfg(not(exact_baked_shaders))]
const SHAPE_COLOUR: &str = r#"    let kind = in.meta_word & 0xfu;
    let p = payloads_2d[in.payload_index];
    let pt = in.uv_or_local;
    var d: f32 = 1e6;
    if (kind == 2u) { d = length(pt) - p.b.x; }
    else if (kind == 3u) { d = abs(length(pt) - p.b.x) - p.b.y; }
    else if (kind == 4u) { d = sdf_arc(pt, p.b.x, p.b.y, p.b.z, p.b.w); }
    else if (kind == 5u) { d = sdf_box(pt, p.b.xy, p.b.z); }
    else if (kind == 6u) {
        let to = p.b.xy;
        let len = max(length(to), 1e-6);
        let dir = to / len;
        let dp = pt - to * 0.5;
        d = sdf_box(vec2f(dot(dp, dir), -dp.x * dir.y + dp.y * dir.x), vec2f(len * 0.5, p.b.z), 0.0);
        if (length(to) == 0.0) { d = length(pt) - p.b.z; }
    } else if (kind == 7u) {
        let to = p.b.xy;
        let len_sq = dot(to, to);
        let h = select(0.0, clamp(dot(pt, to) / len_sq, 0.0, 1.0), len_sq > 0.0);
        d = length(pt - to * h) - p.b.z;
    } else {
        d = sdf_box(pt, vec2f(p.b.x), 0.0);
    }
    CAP_METRIC
    var fill_cov = clamp(0.5 - d / px, 0.0, 1.0);
    fill_cov = min(fill_cov, width / px);
    let ow = p.c.x;
    if (ow > 0.0) {
        let out_cov = max(clamp(0.5 - (d - ow) / px, 0.0, 1.0) - fill_cov, 0.0);
        let out_col = unpack4x8unorm(p.aux);
        let fa = in.colour.a * fill_cov;
        let oa = out_col.a * out_cov;
        let total_a = fa + oa;
        if (total_a <= 0.0) { return vec4f(0.0); }
        return vec4f((in.colour.rgb * fa + out_col.rgb * oa) / total_a, total_a);
    }
    let alpha = in.colour.a * fill_cov;
    if (alpha <= 0.0) { return vec4f(0.0); }
    return vec4f(in.colour.rgb, alpha);"#;

#[cfg(not(exact_baked_shaders))]
const OLD_CAP_METRIC: &str = r#"    var metric = d;
    if (kind == 3u || kind == 4u) { metric = length(pt) - p.b.x; }
    var width = 1e6;
    if (kind == 3u || kind == 4u) { width = 2.0 * p.b.y; }
    if ((kind == 6u || kind == 7u) && length(p.b.xy) > 0.0) {
        let to = p.b.xy;
        let along = dot(pt, to) / length(to);
        let across = dot(pt, vec2f(-to.y, to.x)) / length(to);
        if (along > 0.0 && along < length(to) && (kind == 7u || abs(across) - p.b.z >= -min(along, length(to) - along))) {
            metric = across; width = 2.0 * p.b.z;
        }
    }
    let px = max(length(vec2f(dpdx(metric), dpdy(metric))), 1e-6) * PIXEL_SCALE;
"#;

#[cfg(not(exact_baked_shaders))]
const CAP_METRIC: &str = r#"    var metric = d;
    var width = 1e6;
    var gradient = vec2f(0.0);
    if (kind == 3u || kind == 4u) {
        width = 2.0 * p.b.y;
        gradient = normalize(pt);
        if (kind == 4u) { gradient = arc_gradient(pt, p.b.x, p.b.y, p.b.z, p.b.w); }
    }
    if ((kind == 6u || kind == 7u) && length(p.b.xy) > 0.0) {
        let to = p.b.xy;
        let len = length(to);
        let dir = to / len;
        let along = dot(pt, dir);
        let normal = vec2f(-dir.y, dir.x);
        let across = dot(pt, normal);
        if (kind == 7u) {
            let delta = pt - dir * clamp(along, 0.0, len);
            gradient = normal;
            if (length(delta) > 1e-4) { gradient = normalize(delta); }
            width = 2.0 * p.b.z;
        } else if (along > 0.0 && along < len && abs(across) - p.b.z >= -min(along, len - along)) {
            gradient = normal; width = 2.0 * p.b.z;
        }
    }
    let screen_gradient = select(vec2f(dpdx(metric), dpdy(metric)), vec2f(dot(dpdx(pt), gradient), dot(dpdy(pt), gradient)), length(gradient) > 0.0);
    let px = max(length(screen_gradient), 1e-6) * PIXEL_SCALE;
"#;

#[cfg(not(exact_baked_shaders))]
pub(crate) fn assemble(
    parts: Parts,
    cutout: bool,
    #[cfg(debug_assertions)] depth_seed: Option<crate::LayerDepthSeed>,
    patch_extras: impl FnOnce(String) -> String,
    patch_layers: impl FnOnce(String) -> String,
) -> String {
    let mut wgsl = patch_layers(patch_extras(source(parts)));
    if cutout {
        wgsl = wgsl.replaced(
            "return select(s, vec4f(s.rgb, 1.0), blend == 0u);",
            "if (blend == 0u && s.a < 0.5) { discard; } return select(s, vec4f(s.rgb, 1.0), blend == 0u);",
        );
    }
    #[cfg(debug_assertions)]
    if let Some(seed) = depth_seed {
        wgsl = seed_depth(wgsl, seed);
    }
    wgsl
}
