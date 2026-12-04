//! Beechwood: fifteen seconds of a walk down a lane through an old beech wood in
//! autumn, at sunrise. The sun is low behind the crowns, and its light comes
//! through the gaps in shafts that the morning mist makes visible.
//!
//! Everything is grown in code when the renderer starts, and nothing is loaded:
//! some three hundred beeches (trunk, limbs, branches and surface roots),
//! saplings, ferns, fallen logs, and more than half a million sprays of leaves.
//! The [`Grove`](grove::Grove) producer draws them with its own shaders and the
//! sun's two shadow cascades. Each leaf's outline, veins and colour are worked
//! out per pixel, and leaves glow where the sun shines through them. The mist is
//! drawn as slices that each read the cascades, so the shafts are lit air and not
//! an effect on the image. Dust and falling leaves catch the light. The post chain
//! adds bloom, the lens (`Lens`), AgX tone mapping and a film finish (`Film`).

#![forbid(unsafe_code)]
#![allow(clippy::manual_clamp)]

pub mod finish;
pub mod grove;
pub mod grow;
pub mod path;
mod tree;

use exact_game_atmosphere::AgxToneMap;
use exact_game_core::math::{atan2, sqrt, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::{Bloom, Post, ViewPost};
use exact_game_render_core::Renderer;
use finish::{Film, Lens as LensEffect};
use grove::{Grove, Woods};

pub const IDENTITY: Identity = Identity {
    logic: 0xBEEC_0001,
    content: 1,
};

pub const SEED: u64 = 1183;

/// The walk's clock: the only saved state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Walk {
    pub ticks: u64,
}

components! {
    resources: [Walk],
}

/// The game: a clock, the wood's one look, and the eye on the walk.
pub struct Beechwood;

impl Game for Beechwood {
    type Args = ();

    fn registration() -> Registration {
        Registration::new()
            .hz(path::HZ)
            .list(list())
            .list(grove::list())
            .list(finish::list())
            .list(exact_game_post::list())
            .list(exact_game_post::bloom_list())
            .list(exact_game_atmosphere::list())
    }

    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Walk::default());
    }

    fn tick(w: &mut World, _: &Input, _: &()) {
        let mut walk = w.resource_mut::<Walk>();
        walk.ticks = (walk.ticks + 1) % path::LOOP_TICKS;
    }

    fn present(_: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            out.instance("woods").look(Woods::CALM);
        });
    }

    fn view(read: &Read, v: &mut ViewTick) {
        let ticks = read.resource::<Walk>().ticks;
        let t = path::seconds(ticks);
        v.camera(Camera::new(
            look_pose(path::eye(t), path::target(t)),
            Lens::perspective(path::FOV_Y, path::NEAR),
        ));
        post(v, ticks);
    }
}

/// The view's effects, in the order they run. The grain changes with `ticks`.
pub fn post(v: &mut ViewTick, ticks: u64) {
    v.post(Bloom {
        threshold: 1.1,
        intensity: 0.32,
        radius: 2.6,
    });
    v.post(LensEffect::default());
    v.post(AgxToneMap {
        exposure: -0.2,
        contrast: 1.28,
        saturation: 1.18,
        punch: 0.35,
    });
    v.post(Film {
        frame: (ticks % 4096) as f32,
        ..Film::default()
    });
}

/// The producers a renderer draws the wood with, and the lit view.
pub fn producers(r: &mut Renderer) {
    r.msaa(exact_game_render_core::SampleCount::Four);
    r.add(Grove::new());
    r.add(
        Post::new()
            .lit()
            .effect::<Bloom>()
            .effect::<LensEffect>()
            .effect::<AgxToneMap>()
            .effect::<Film>(),
    );
    r.light(ViewId(0));
}

/// A camera at `eye` looking at `target`, upright.
pub fn look_pose(eye: [f32; 3], target: [f32; 3]) -> Pose {
    let d = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
    let horizontal = sqrt(d[0] * d[0] + d[2] * d[2]).max(1e-6);
    let yaw = atan2(-d[0], -d[2]);
    let pitch = atan2(d[1], horizontal);
    Pose {
        translation: Vec3::new(eye[0], eye[1], eye[2]),
        rotation: Quat::from_axis_angle(Vec3::Y, yaw) * Quat::from_axis_angle(Vec3::X, pitch),
        scale: Vec3::ONE,
    }
}
