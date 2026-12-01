//! A local extent placed through one rigid motion, with jumps kept disjoint.
use super::rigid;
use exact_game_core::math::{Pose, Vec3};
use rigid::{Endpoint, SourceMotion, Window};

fn corners(b: Window) -> impl Iterator<Item = Vec3> {
    (0..8).map(move |i| {
        Vec3::new(
            if i & 1 == 0 { b.min.x } else { b.max.x },
            if i & 2 == 0 { b.min.y } else { b.max.y },
            if i & 4 == 0 { b.min.z } else { b.max.z },
        )
    })
}
pub fn union(a: Window, b: Window) -> Window {
    Window {
        min: Vec3::new(
            a.min.x.min(b.min.x),
            a.min.y.min(b.min.y),
            a.min.z.min(b.min.z),
        ),
        max: Vec3::new(
            a.max.x.max(b.max.x),
            a.max.y.max(b.max.y),
            a.max.z.max(b.max.z),
        ),
    }
}
fn placed(b: Window, p: Pose) -> Window {
    if p == Pose::IDENTITY {
        return b;
    }
    let far = corners(b)
        .map(|p| p.x.abs() + p.y.abs() + p.z.abs())
        .fold(0., f32::max);
    let at = p.translation;
    let err = (Vec3::new(at.x.abs(), at.y.abs(), at.z.abs()) + Vec3::splat(far + 1.))
        * (16. * f32::EPSILON);
    let mut bounds = corners(b).map(|v| {
        let p = p.rotation.rotate(v) + at;
        Window {
            min: p - err,
            max: p + err,
        }
    });
    let first = bounds.next().unwrap();
    bounds.fold(first, union)
}
/// The planar tier keeps depth for rendering. Its collision frame has
/// only the root's XY translation and its rotation about Z.
pub(crate) fn section(m: SourceMotion, planar: bool) -> SourceMotion {
    if !planar {
        return m;
    }
    let project = |mut p: Pose| {
        p.translation.z = 0.;
        p
    };
    match m {
        SourceMotion::Fixed => m,
        SourceMotion::Advance { previous, current } => SourceMotion::Advance {
            previous: project(previous),
            current: project(current),
        },
        SourceMotion::Jump { previous, current } => SourceMotion::Jump {
            previous: previous.map(project),
            current: project(current),
        },
    }
}
pub fn windows(mut b: Window, m: SourceMotion, planar: bool, mut visit: impl FnMut(Window)) {
    if planar {
        b.min.z = 0.;
        b.max.z = 0.;
    }
    let mut emit = |mut b: Window| {
        if planar {
            b.min.z = 0.;
            b.max.z = 0.;
        }
        visit(b)
    };
    match section(m, planar) {
        SourceMotion::Fixed => emit(b),
        SourceMotion::Jump { previous, current } => {
            if let Some(p) = previous {
                emit(placed(b, p));
            }
            emit(placed(b, current));
        }
        SourceMotion::Advance { previous, current } => {
            if previous.rotation == current.rotation {
                emit(union(placed(b, previous), placed(b, current)));
            } else {
                // Half the chord bounds the sagitta of any minor arc.
                // Cross the translations with both rotations, since the
                // chord parameter need not be the translation parameter.
                let a = placed(b, previous);
                let z = placed(b, current);
                let bb = union(
                    union(a, z),
                    union(
                        placed(
                            b,
                            Pose {
                                rotation: current.rotation,
                                ..previous
                            },
                        ),
                        placed(
                            b,
                            Pose {
                                rotation: previous.rotation,
                                ..current
                            },
                        ),
                    ),
                );
                let chord = corners(b)
                    .map(|p| (previous.rotation.rotate(p) - current.rotation.rotate(p)).length())
                    .fold(0., f32::max);
                let radius = corners(b).map(|p| p.length()).fold(0., f32::max);
                let pad = Vec3::splat(0.5 * chord + (radius + 1.) * 32. * f32::EPSILON);
                emit(Window {
                    min: bb.min - pad,
                    max: bb.max + pad,
                });
            }
        }
    }
}
pub fn at_end(mut b: Window, m: SourceMotion, planar: bool) -> Window {
    if planar {
        b.min.z = 0.;
        b.max.z = 0.;
    }
    let mut placed = placed(b, section(m, planar).placement(Endpoint::End).unwrap());
    if planar {
        placed.min.z = 0.;
        placed.max.z = 0.;
    }
    placed
}
