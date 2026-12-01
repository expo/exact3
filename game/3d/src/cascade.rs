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

/// How many texels a point read against a cascade may move toward its box's
/// edge, at most: the filter's margin of two (`lit_sunlit`), the receiver's
/// move of up to two and a half along its normal, and the snap's half.
const ROOM: f32 = 5.0;

/// The depth passes' names, of which a producer declares its count.
pub(crate) static NAMES: [&str; 3] = ["sun.0", "sun.1", "sun.2"];

/// The depth bias a cascade's casters are drawn with: none constant, and a
/// slope's worth and a half away from the sun.
pub(crate) const BIAS: (i32, f32) = (0, -1.5);

type Declare<M> = fn(&Solids<M>, &mut Registrar<'_>, (&Shadows, Filter), &mut Vec<PipelineId>);

/// What a producer given cascades reaches: the shader text it adds; the depth
/// passes it declares, its comparison sampler, and its colour pipelines that
/// read the cascades and depth pipelines that draw them, by kind; what makes a
/// colour pipeline read them; its fit, and what drops a view's.
pub(crate) struct Parts<M: crate::producer::models::Mode> {
    pub text: fn(&mut String, u32),
    pub declare: Declare<M>,
    pub read: fn(Pipeline, &Shadows) -> Pipeline,
    pub fit: fn(&mut Solids<M>, &FrameAt, &mut Fitted<'_>),
    pub forget: fn(&mut Solids<M>, ViewId),
}

pub(crate) static PARTS: Parts<()> = Parts {
    text,
    declare: |solids, r, (shadows, filter), pipelines| {
        let names = &NAMES[..shadows.cascades as usize];
        r.depth_passes(names, [shadows.size; 2]);
        r.comparison_sampler(1, filter);
        for kind in 0..4 {
            let entry = ["lit_opaque_sun", "lit_cutout_sun"][kind / 2];
            let pipeline = (PARTS.read)(solids.colour(kind, entry), shadows);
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
    read: |mut pipeline, shadows| {
        for (n, name) in NAMES[..shadows.cascades as usize].iter().enumerate() {
            pipeline = pipeline.samples(n as u32, name, Sampled::Depth);
        }
        pipeline
    },
    fit: Solids::<()>::fit_cascades,
    forget: Solids::<()>::forget_fit,
};
impl<M: crate::producer::models::Moving> Parts<M> {
    pub(crate) const VALUE: Self = Self {
        text,
        declare: |solids, r, (shadows, filter), pipelines| {
            let names = &NAMES[..shadows.cascades as usize];
            r.depth_passes(names, [shadows.size; 2]);
            r.comparison_sampler(1, filter);
            for kind in 0..4 {
                let entry = ["lit_opaque_sun", "lit_cutout_sun"][kind / 2];
                let pipeline = (Self::VALUE.read)(solids.colour(kind, entry), shadows);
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
        read: |mut pipeline, shadows| {
            for (n, name) in NAMES[..shadows.cascades as usize].iter().enumerate() {
                pipeline = pipeline.samples(n as u32, name, Sampled::Depth);
            }
            pipeline
        },
        fit: Solids::<M>::fit_cascades,
        forget: Solids::<M>::forget_fit,
    };
}

/// The shader text of `n` cascades: each one's depth at its binding of the
/// input group, the comparison sampler at the producer's group's binding 1,
/// the text that reads them, and their count.
fn text(out: &mut String, n: u32) {
    use exact_game_core::data::{decimal, replace};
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
    out.push_str(crate::text::shader!("shadow.wgsl"));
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
    (snap, reach, room): (bool, bool, bool),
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
        // Half the box's side w holds the radius and ROOM texels of 2w / size.
        let pad = match room {
            true => 1.0 / (1.0 - 2.0 * ROOM / shadows.size as f32),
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
