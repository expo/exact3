//! Typed refusals retain their code and plain arguments without formatting a sentence in delivery.
#![allow(unexpected_cfgs)]

use crate::{Collider, Shape, Unplaced};
use exact_game_core::data::refusal::Fragment;
#[cfg(any(
    exact_delivery_refusals,
    exact_collide_delivery_refusals,
    all(target_arch = "wasm32", not(debug_assertions))
))]
use exact_game_core::data::refusal::{raise_refusal, Argument, Refusal};
use exact_game_core::Entity;

#[cfg(any(
    exact_delivery_refusals,
    exact_collide_delivery_refusals,
    all(target_arch = "wasm32", not(debug_assertions))
))]
fn raise(code: &'static str, arguments: Vec<Argument>) -> ! {
    #[cfg(exact_collide_seed_refusal)]
    let arguments = {
        let mut b = arguments;
        b.clear();
        b
    };
    raise_refusal(Refusal { code, arguments })
}

#[rustfmt::skip]
macro_rules! fragments {
    ($( $name:ident ($($arg:ident : $ty:ty),*) = $code:literal : $message:literal; )*) => {
        $( #[allow(clippy::too_many_arguments)] fn $name($($arg: $ty),*) -> Fragment {
            let _ = ($(&$arg),*);
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            { Fragment::new(format!($message), $code, vec![$($arg.into()),*]) }
            #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
            { Fragment::delivery($code, vec![$($arg.into()),*]) }
        } )*
    };
}

#[rustfmt::skip]
macro_rules! refusals {
    ($( $name:ident ($($arg:ident : $ty:ty),*) = $code:literal : $message:literal; )*) => {
        $( #[cfg_attr(debug_assertions, track_caller)] #[allow(clippy::too_many_arguments)] pub(crate) fn $name($($arg: $ty),*) -> ! {
            let _ = ($(&$arg),*);
            #[cfg(not(any(exact_delivery_refusals, exact_collide_delivery_refusals, all(target_arch = "wasm32", not(debug_assertions)))))]
            panic!($message);
            #[cfg(any(exact_delivery_refusals, exact_collide_delivery_refusals, all(target_arch = "wasm32", not(debug_assertions))))]
            raise($code, vec![$($arg.into()),*]);
        } )*
    };
}

// The web build reads these declarations to emit the same templates and argument names.
fragments! {
    shape_sphere(radius: f32) = "E0302": "Sphere {{ radius: {radius:?} }}";
    shape_capsule(radius: f32, half_height: f32) = "E0303": "Capsule {{ radius: {radius:?}, half_height: {half_height:?} }}";
    shape_box(hx: f32, hy: f32, hz: f32) = "E0304": "Box {{ half: Vec3 {{ x: {hx:?}, y: {hy:?}, z: {hz:?} }} }}";
    unplaced_size(shape: Fragment) = "E0313": "the shape {shape} has a length below zero or not finite; give every radius, half height and half extent a finite length of at least zero";
    unplaced_pose(tx: f32, ty: f32, tz: f32, rx: f32, ry: f32, rz: f32, rw: f32, sx: f32, sy: f32, sz: f32) = "E0314": "the pose Pose {{ translation: Vec3 {{ x: {tx:?}, y: {ty:?}, z: {tz:?} }}, rotation: Quat {{ x: {rx:?}, y: {ry:?}, z: {rz:?}, w: {rw:?} }}, scale: Vec3 {{ x: {sx:?}, y: {sy:?}, z: {sz:?} }} }} cannot place a shape; give it a finite translation, a rotation of nonzero length and a scale above zero on every axis";
    unplaced_stretched(shape: Fragment, sx: f32, sy: f32, sz: f32) = "E0315": "the shape {shape} is a sphere or a capsule under the scale Vec3 {{ x: {sx:?}, y: {sy:?}, z: {sz:?} }}, which differs by axis; scale it the same on every axis, or use a box";
    unplaced_offset(ox: f32, oy: f32, oz: f32) = "E0316": "the offset Vec3 {{ x: {ox:?}, y: {oy:?}, z: {oz:?} }} is not finite; give a finite offset";
}

refusals! {
    shear_inner(index: u32, gen: u32, shape: Fragment, ox: f32, oy: f32, oz: f32, on: u32, touches: u32, sensor: &'static str) = "E0300": "the world pose of {index}v{gen} shears, so its collider Collider {{ shape: {shape}, offset: Vec3 {{ x: {ox:?}, y: {oy:?}, z: {oz:?} }}, on: {on}, touches: {touches}, sensor: {sensor} }} has no shape there; scale a collider's chain the same on every axis, or turn nothing under a scale that differs by axis";
    collider_unplaced_inner(index: u32, gen: u32, why: Fragment) = "E0301": "the collider of {index}v{gen} cannot be placed: {why}";
    query_unplaced_inner(why: Fragment) = "E0305": "a query's shape cannot be placed: {why}";
    sweep_motion(x: f32, y: f32, z: f32) = "E0306": "a sweep's motion is Vec3 {{ x: {x:?}, y: {y:?}, z: {z:?} }}; give it finite coordinates";
    batch_mismatch(requests: usize, results: usize) = "E0307": "assertion `left == right` failed: a batch has one result for each request\n  left: {requests}\n right: {results}";
    ray_origin(x: f32, y: f32, z: f32) = "E0308": "a ray's origin is Vec3 {{ x: {x:?}, y: {y:?}, z: {z:?} }}; give it finite coordinates";
    ray_max(max: f32) = "E0309": "a ray's greatest distance is {max}; give a finite distance of at least zero";
    ray_direction(x: f32, y: f32, z: f32) = "E0310": "a ray's direction is Vec3 {{ x: {x:?}, y: {y:?}, z: {z:?} }}; give it a finite direction that is not zero";
    contact_self(index: u32, gen: u32) = "E0311": "assertion `left != right` failed: {index}v{gen} cannot touch itself; a contact pairs two entities\n  left: Entity {{ index: {index}, generation: {gen} }}\n right: Entity {{ index: {index}, generation: {gen} }}";
    contact_repeat(low_i: u32, low_g: u32, high_i: u32, high_g: u32, phase: &'static str) = "E0312": "{low_i}v{low_g} and {high_i}v{high_g} are in a contact list as {phase} twice in a row; a pair's entries alternate in the order they happened, `Began` then `Ended` or `Ended` then `Began`";
}

fn shape_part(shape: Shape) -> Fragment {
    match shape {
        Shape::Sphere { radius } => shape_sphere(radius),
        Shape::Capsule {
            radius,
            half_height,
        } => shape_capsule(radius, half_height),
        Shape::Box { half } => shape_box(half.x, half.y, half.z),
    }
}

fn unplaced_part(why: Unplaced) -> Fragment {
    match why {
        Unplaced::Size(s) => unplaced_size(shape_part(s)),
        Unplaced::Pose(p) => unplaced_pose(
            p.translation.x,
            p.translation.y,
            p.translation.z,
            p.rotation.x,
            p.rotation.y,
            p.rotation.z,
            p.rotation.w,
            p.scale.x,
            p.scale.y,
            p.scale.z,
        ),
        Unplaced::Stretched { shape, scale } => {
            unplaced_stretched(shape_part(shape), scale.x, scale.y, scale.z)
        }
        Unplaced::Offset(o) => unplaced_offset(o.x, o.y, o.z),
    }
}

#[track_caller]
pub(crate) fn shear(e: Entity, c: &Collider) -> ! {
    shear_inner(
        e.index,
        e.generation,
        shape_part(c.shape),
        c.offset.x,
        c.offset.y,
        c.offset.z,
        c.on,
        c.touches,
        if c.sensor { "true" } else { "false" },
    )
}

#[track_caller]
pub(crate) fn collider_unplaced(
    e: Entity,
    why: Unplaced,
    written: exact_game_core::math::Pose,
) -> ! {
    // Report the offending input axis even when composition propagated its NaN.
    let why = match why {
        Unplaced::Pose(_) => Unplaced::Pose(written),
        other => other,
    };
    collider_unplaced_inner(e.index, e.generation, unplaced_part(why))
}

/// E0317: a source shown after its owner was despawned. A page's delivery
/// names the code alone, as it does for the two below.
#[track_caller]
pub(crate) fn source_gone(owner: Entity) -> ! {
    #[cfg(not(any(
        exact_delivery_refusals,
        exact_collide_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    )))]
    panic!("E0317: the source owned by {owner} is shown after its owner was despawned; show a source only while its owner lives");
    #[cfg(any(
        exact_delivery_refusals,
        exact_collide_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    ))]
    {
        let _ = owner;
        panic!("E0317")
    }
}

/// E0318: a triangle tested against a triangle, which no test of this crate
/// answers.
#[track_caller]
pub(crate) fn triangles() -> ! {
    panic!("E0318: a triangle meets a triangle, and no test answers two; test a triangle against a sphere, a capsule or a box")
}

#[track_caller]
pub(crate) fn query_unplaced(why: Unplaced) -> ! {
    query_unplaced_inner(unplaced_part(why))
}

// Raised by a development build's audit alone.
#[cfg(debug_assertions)]
refusals! {
    heights_changed_inner(index: u32, gen: u32, version: u64) = "E0319": "the heightfield of {index}v{gen} has other heights under its version {version}; change a heightfield's version whenever its heights change";
}

/// E0319: a heightfield whose heights differ from what a development build
/// read of it under the same version.
#[cfg(debug_assertions)]
#[track_caller]
pub(crate) fn heights_changed(owner: Entity, version: u64) -> ! {
    heights_changed_inner(owner.index, owner.generation, version)
}
