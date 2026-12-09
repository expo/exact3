//! The sun's cascades (LLP 1183.007 L3). A producer given [`Shadows`] reaches
//! this module through [`PARTS`]; one given none links none of it.
//!
//! Cascade `i` covers a slice of the depth the camera sees, the slices' ends
//! split between a logarithmic and an even spacing for a perspective lens and
//! evenly for an orthographic one. Each is a box along the sun around the
//! sphere about its slice's corners: the sphere is found in the camera's own
//! space, so it does not change as the camera moves or turns. The box is wider
//! than the sphere by what may move a point read against it toward its edge
//! ([`ROOM`]), and rounded up to a sixteenth of a metre. The box's centre is snapped to whole
//! texels across the sun and in depth, so a still scene's shadow is drawn from
//! the same texels wherever the camera stands; it reaches toward the sun by the
//! cascades' distance past the sphere, so a caster outside the view still
//! shadows what is inside.

use crate::producer::{Solids, SolidsFault};
use crate::Shadows;
use exact_game_core::math::{powf, tan, Vec3};
use exact_game_core::{Camera, Lens, ViewId};
use exact_game_render_core::{Filter, Fitted, FrameAt, Pipeline, PipelineId, Registrar, Sampled};

/// The depth passes' names, of which a producer declares its count.
/// The sun shadow cascade pass names declared by [`crate::Solids::shadows`].
pub const SHADOW_PASSES: [&str; 3] = ["sun.0", "sun.1", "sun.2"];

pub(crate) static NAMES: [&str; 3] = SHADOW_PASSES;

/// Parameterised WGSL cascade shadow receiver shared by sibling direct
/// producers (`exact-game-terrain`, `exact-game-foliage`), matching `shadow.wgsl`
/// (`P11`) without modifying `Solids`'s own legacy shadow shader digest.
///
/// Expects `@group(1) @binding(1)` comparison sampler (`Filter::Linear`) and
/// `@group(2) @binding(0..cascades)` bound to [`SHADOW_PASSES`]`[..cascades]`.
pub fn shadow_receiver_wgsl(cascades: u32) -> String {
    assert!(
        cascades <= 3,
        "shadow_receiver_wgsl supports 0..=3 cascades, got {cascades}"
    );
    #[cfg(exact_baked_shaders)]
    {
        String::new()
    }
    #[cfg(not(exact_baked_shaders))]
    {
        shadow_receiver_wgsl_source(cascades)
    }
}

#[cfg(not(exact_baked_shaders))]
fn shadow_receiver_wgsl_source(cascades: u32) -> String {
    if cascades == 0 {
        return String::from(
            "fn exact_shadow_sunlit(world: vec3f, n: vec3f, toward_sun: vec3f) -> f32 { return 1.0; }
",
        );
    }
    let mut out = String::from(
        "@group(1) @binding(1) var exact_shadow_sampler: sampler_comparison;
",
    );
    for i in 0..cascades {
        out.push_str(&format!(
            "@group(2) @binding({i}) var exact_shadow{i}: texture_depth_2d;
"
        ));
    }
    out.push_str(
        "fn exact_shadow_compared(i: u32, uv: vec2f, z: f32) -> f32 {
",
    );
    out.push_str(
        "    let a = textureSampleCompareLevel(exact_shadow0, exact_shadow_sampler, uv, z);
",
    );
    if cascades >= 2 {
        out.push_str(
            "    let b = textureSampleCompareLevel(exact_shadow1, exact_shadow_sampler, uv, z);
",
        );
    }
    if cascades >= 3 {
        out.push_str(
            "    let c = textureSampleCompareLevel(exact_shadow2, exact_shadow_sampler, uv, z);
",
        );
        out.push_str(
            "    return select(select(a, b, i == 1u), c, i == 2u);
",
        );
    } else if cascades == 2 {
        out.push_str(
            "    return select(a, b, i == 1u);
",
        );
    } else {
        out.push_str(
            "    return a;
",
        );
    }
    out.push_str(
        "}
",
    );
    out.push_str(&format!(
        r#"fn exact_shadow_filtered(i: u32, uv: vec2f, z: f32, size: f32) -> f32 {{
    let d = 0.5 / size;
    let low = exact_shadow_compared(i, uv + vec2f(-d, -d), z) + exact_shadow_compared(i, uv + vec2f(d, -d), z);
    let high = exact_shadow_compared(i, uv + vec2f(-d, d), z) + exact_shadow_compared(i, uv + vec2f(d, d), z);
    return 0.25 * (low + high);
}}
fn exact_shadow_sunlit(world: vec3f, n: vec3f, toward_sun: vec3f) -> f32 {{
    let size = f32(textureDimensions(exact_shadow0).x);
    let cosine = clamp(dot(n, toward_sun), 0.0, 1.0);
    let lean = 1.5 + sqrt(1.0 - cosine * cosine);
    for (var i = 0u; i < {cascades}u; i++) {{
        let m = exact_globals.reads[i];
        let texel = 2.0 / (length(vec3f(m[0].x, m[1].x, m[2].x)) * size);
        let clip = m * vec4f(world + n * texel * lean, 1.0);
        let uv = clip.xy * vec2f(0.5, -0.5) + 0.5;
        let margin = 2.0 / size;
        let inside = all(uv >= vec2f(margin)) && all(uv <= vec2f(1.0 - margin));
        if (inside && clip.z >= 0.0 && clip.z <= 1.0) {{
            return exact_shadow_filtered(i, uv, clip.z, size);
        }}
    }}
    return 1.0;
}}
"#
    ));
    out
}

/// The depth bias a cascade's casters are drawn with: none constant, and a
/// slope's worth and a half away from the sun.
pub(crate) const BIAS: (i32, f32) = (0, -1.5);

type Declare<M> = fn(&Solids<M>, &mut Registrar<'_>, (&Shadows, Filter), &mut Vec<PipelineId>);

/// What a producer given cascades reaches: the shader text it adds; the depth
/// passes it declares, its comparison sampler, and its colour pipelines that
/// read the cascades and depth pipelines that draw them, by kind; what makes a
/// colour pipeline read them; its fit, and what drops a view's.
pub(crate) struct Parts<M: crate::producer::models::Mode> {
    #[cfg(not(exact_baked_shaders))]
    pub text: fn(&mut String, &Shadows),
    pub declare: Declare<M>,
    pub read: fn(Pipeline, &Shadows) -> Pipeline,
    pub fit: fn(&mut Solids<M>, &FrameAt, &mut Fitted<'_>),
    pub forget: fn(&mut Solids<M>, ViewId),
}

pub(crate) static PARTS: Parts<()> = Parts {
    #[cfg(not(exact_baked_shaders))]
    text: text_standard,
    declare: declare_rigid,
    read: read_cascades,
    fit: Solids::<()>::fit_cascades,
    forget: Solids::<()>::forget_fit,
};
pub(crate) static PARTS_HIGH: Parts<()> = Parts {
    #[cfg(not(exact_baked_shaders))]
    text: text_high,
    declare: declare_rigid,
    read: read_cascades,
    fit: Solids::<()>::fit_cascades,
    forget: Solids::<()>::forget_fit,
};

fn declare_rigid(
    solids: &Solids<()>,
    r: &mut Registrar<'_>,
    (shadows, filter): (&Shadows, Filter),
    pipelines: &mut Vec<PipelineId>,
) {
    let names = &NAMES[..shadows.cascades as usize];
    if solids.local_shadows.is_none() {
        r.depth_passes(names, [shadows.size; 2]);
    }
    r.comparison_sampler(1, filter);
    for kind in 0..4 {
        let entry = ["lit_opaque_sun", "lit_cutout_sun"][kind / 2];
        let pipeline = read_cascades(solids.colour(kind, entry), shadows);
        pipelines.push(r.pipeline(pipeline));
    }
    let unbiased = solids.fault(SolidsFault::CastersUnbiased);
    for kind in 0..4 {
        let pipeline = solids.depth(kind);
        pipelines.push(r.pipeline(match unbiased {
            true => pipeline,
            false => pipeline.depth_bias(BIAS.0, BIAS.1),
        }));
    }
}

fn read_cascades(mut pipeline: Pipeline, shadows: &Shadows) -> Pipeline {
    for (n, name) in NAMES[..shadows.cascades as usize].iter().enumerate() {
        pipeline = pipeline.samples(n as u32, name, Sampled::Depth);
    }
    pipeline
}

impl<M: crate::producer::models::Moving> Parts<M> {
    #[cfg(not(exact_baked_shaders))]
    pub(crate) const VALUE: Self = Self::with_text(text_standard);
    #[cfg(not(exact_baked_shaders))]
    pub(crate) const VALUE_HIGH: Self = Self::with_text(text_high);
    #[cfg(exact_baked_shaders)]
    pub(crate) const VALUE: Self = Self::with_text();
    #[cfg(exact_baked_shaders)]
    pub(crate) const VALUE_HIGH: Self = Self::with_text();

    const fn with_text(#[cfg(not(exact_baked_shaders))] text: fn(&mut String, &Shadows)) -> Self {
        Self {
            #[cfg(not(exact_baked_shaders))]
            text,
            declare: |solids, r, (shadows, filter), pipelines| {
                let names = &NAMES[..shadows.cascades as usize];
                if solids.local_shadows.is_none() {
                    r.depth_passes(names, [shadows.size; 2]);
                }
                r.comparison_sampler(1, filter);
                for kind in 0..4 {
                    let entry = ["lit_opaque_sun", "lit_cutout_sun"][kind / 2];
                    let pipeline = read_cascades(solids.colour(kind, entry), shadows);
                    pipelines.push(r.pipeline(pipeline));
                }
                let unbiased = solids.fault(SolidsFault::CastersUnbiased);
                for kind in 0..4 {
                    let pipeline = solids.depth(kind);
                    pipelines.push(r.pipeline(match unbiased {
                        true => pipeline,
                        false => pipeline.depth_bias(BIAS.0, BIAS.1),
                    }));
                }
            },
            read: read_cascades,
            fit: Solids::<M>::fit_cascades,
            forget: Solids::<M>::forget_fit,
        }
    }
}

/// The shader text of `n` cascades: each one's depth at its binding of the
/// input group, the comparison sampler at the producer's group's binding 1,
/// the text that reads them, and their count.
#[cfg(not(exact_baked_shaders))]
fn text_common(out: &mut String, shadows: &Shadows) {
    use exact_game_core::data::{decimal, replace};
    let n = shadows.cascades;
    // A line once for each cascade, its `I` the cascade's one digit (`NAMES` bounds them).
    let each = |out: &mut String, line: &str| {
        (0..n).for_each(|i| out.push_str(&replace(line, "I", &decimal(i.into()))))
    };
    each(
        out,
        "@group(2) @binding(I) var lit_sunI: texture_depth_2d;\n",
    );
    let mut cases = String::new();
    let case = "case Iu: { return textureSampleCompareLevel(lit_sunI, lit_compare, uv, z); }\n";
    each(&mut cases, case);
    out.push_str("@group(1) @binding(1) var lit_compare: sampler_comparison;\n");
    out.push_str("fn lit_compared(i: u32, uv: vec2f, z: f32) -> f32 {\nswitch i {\n");
    out.push_str(&cases);
    out.push_str("default: { return 1.0; }\n}\n}\nconst LIT_CASCADES: u32 = ");
    out.push_str(&decimal(n.into()));
    out.push_str("u;\n");
}

#[cfg(not(exact_baked_shaders))]
fn text_standard(out: &mut String, shadows: &Shadows) {
    text_common(out, shadows);
    out.push_str(crate::text::shader!("shadow.wgsl"));
}

#[cfg(not(exact_baked_shaders))]
fn text_high(out: &mut String, shadows: &Shadows) {
    text_common(out, shadows);
    out.push_str(crate::shadow_quality::SHADOW_HIGH_CORE_WGSL);
    out.push_str(crate::text::shader!("shadow_high.wgsl"));
}

/// Each cascade's matrix, world to clip column by column with depth reversed,
/// for a camera on a view of `aspect` and a sun shining `toward` (a unit vector
/// toward it). `None` when the distance does not pass the camera's near plane.
/// `snap`, `reach` and `room` are what seeds take away.
pub(crate) fn fit(
    camera: &Camera,
    aspect: f32,
    toward: Vec3,
    shadows: &Shadows,
    flags: (bool, bool, bool),
) -> Option<[[f32; 16]; 3]> {
    fit_with_room(
        camera,
        aspect,
        toward,
        shadows,
        flags,
        crate::shadow_quality::cascade_room(shadows),
    )
}

pub(crate) fn fit_with_room(
    camera: &Camera,
    aspect: f32,
    toward: Vec3,
    shadows: &Shadows,
    (snap, reach, room): (bool, bool, bool),
    room_texels: f32,
) -> Option<[[f32; 16]; 3]> {
    let n = shadows.cascades as usize;
    let far = shadows.distance;
    // Each slice's ends, and what x and y span at a depth: per unit of it under
    // a perspective lens, outright under an orthographic one.
    let (ends, span, perspective): ([f32; 4], [f32; 4], bool) = match camera.lens {
        Lens::Perspective {
            fov_y, near, shift, ..
        } => {
            if far <= near {
                return None;
            }
            let ends = splits(camera, shadows);
            let y = tan(fov_y * 0.5);
            let x = y * aspect;
            let span = [
                (-1.0 - shift.x) * x,
                (1.0 - shift.x) * x,
                (-1.0 - shift.y) * y,
                (1.0 - shift.y) * y,
            ];
            (ends, span, true)
        }
        Lens::Orthographic { height, shift, .. } => {
            let ends = splits(camera, shadows);
            let (x, y) = (height * 0.5 * aspect, height * 0.5);
            let span = [
                (-1.0 - shift.x) * x,
                (1.0 - shift.x) * x,
                (-1.0 - shift.y) * y,
                (1.0 - shift.y) * y,
            ];
            (ends, span, false)
        }
        _ => return None,
    };
    // Across the sun and toward it, a basis fixed by the sun alone.
    let up = if toward.y.abs() < 0.99 {
        Vec3::Y
    } else {
        Vec3::X
    };
    let x = up.cross(toward).normalize_or_zero();
    let y = toward.cross(x);
    let q = camera.pose.rotation;
    let (right, upward, back) = (q.rotate(Vec3::X), q.rotate(Vec3::Y), q.rotate(Vec3::Z));
    let mut out = [[0.0; 16]; 3];
    for (i, matrix) in out.iter_mut().enumerate().take(n) {
        let corners = [ends[i], ends[i + 1]].map(|depth| {
            let scale = if perspective { depth } else { 1.0 };
            [0, 1].map(|a| [2, 3].map(|b| Vec3::new(span[a] * scale, span[b] * scale, -depth)))
        });
        let corners = corners.iter().flatten().flatten();
        let centre = corners.clone().fold(Vec3::ZERO, |sum, c| sum + *c) * 0.125;
        let radius = corners.fold(0.0f32, |r, c| r.max((*c - centre).length()));
        // Half the box's side w holds the radius and `room_texels` texels of 2w / size.
        let pad = match room {
            true => 1.0 / (1.0 - 2.0 * room_texels / shadows.size as f32),
            false => 1.005,
        };
        let radius = (radius * pad * 16.0).ceil() / 16.0;
        let world =
            camera.pose.translation + right * centre.x + upward * centre.y + back * centre.z;
        let texel = 2.0 * radius / shadows.size as f32;
        let place = |v: f32| match snap {
            true => (v / texel).round() * texel,
            false => v,
        };
        let (cx, cy) = (place(x.dot(world)), place(y.dot(world)));
        let low = place(toward.dot(world) - radius);
        let high = toward.dot(world) + radius + if reach { far } else { 0.0 };
        let rows = [
            (x * (1.0 / radius), -cx / radius),
            (y * (1.0 / radius), -cy / radius),
            (toward * (1.0 / (high - low)), -low / (high - low)),
        ];
        for (r, (axis, constant)) in rows.into_iter().enumerate() {
            let row = [axis.x, axis.y, axis.z, constant];
            for (c, value) in row.into_iter().enumerate() {
                matrix[c * 4 + r] = value;
            }
        }
        matrix[15] = 1.0;
    }
    Some(out)
}

/// The cascade slice boundaries, shared by their fit and the frame buffer.
pub(crate) fn splits(camera: &Camera, shadows: &Shadows) -> [f32; 4] {
    let (far, n) = (shadows.distance, shadows.cascades as usize);
    let mut ends = [far; 4];
    for (i, end) in ends.iter_mut().enumerate().take(n) {
        let t = i as f32 / n as f32;
        *end = match camera.lens {
            Lens::Perspective { near, .. } => {
                0.7 * near * powf(far / near, t) + 0.3 * (near + (far - near) * t)
            }
            _ => far * i as f32 / n as f32,
        };
    }
    ends
}
