//! What is seen and heard: the field under a sun and a sky, the player, the
//! crates and the beacon as lit solids, the listener at the player, the wind,
//! the count the HUD reads, and the camera that follows the player.

use crate::host::{BALL, CAPSULE, CLAY, CUBE, GLASS, GRID, GROUND, WIND, WOOD};
use crate::{Beacon, Crate, Lit, Rules, Seeded, Walker, GLOW_TICKS};
use exact_game_3d::{Environment, Fill, Glow, Solid, Sun};
use exact_game_audio::{Listener, Voice};
use exact_game_camera::Follow;
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::{Grade, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::Place;

/// The count of beacons lit, which the page's HUD reads.
pub const BEACONS: Publication<Lit> = Publication::named("beacons");

/// A lit beacon's emission at full, in candela a square metre: about twice the
/// brightest sunlit surface under the view's exposure.
pub const GLOW: [f32; 3] = [60_000.0; 3];

/// A beacon's glow, lit at `lit`: a linear rise from none to [`GLOW`] over
/// [`GLOW_TICKS`], from the start of the tick that lit it.
pub fn glow(lit: Tick) -> Track<[f32; 3]> {
    Track {
        value: [0.0; 3],
        target: GLOW,
        start: lit,
        phase: Phase::ZERO,
        ticks: GLOW_TICKS,
        curve: Curve::Linear,
    }
}

/// Every look of the field.
pub fn present(read: &Read, out: &mut Present, _: &Settings) {
    out.global(|out| {
        let sun = Sun::new(Vec3::new(-0.5, -1.0, -0.5), 100_000.0);
        out.instance("sun").look(sun);
        let fill = Fill::new(Vec3::new(0.6, -0.3, 0.5), 15_000.0);
        out.instance("fill").look(fill);
        out.instance("sky").look(Environment::day());
        out.instance("ground")
            .look(Place(Pose::IDENTITY))
            .look(Solid::new(GROUND, GRID));
        out.instance("wind").look(Voice::new(WIND).gain(0.036));
        let lit = *out.resource::<Lit>(read);
        if out.resource::<Rules>(read).seeded != Seeded::CountUnpublished {
            out.look(Publish::new(BEACONS, &lit));
        }
    });
    out.each::<Walker>(read, |_, _, out| {
        out.look(Solid::new(CAPSULE, CLAY));
        out.look(Listener);
    });
    out.each::<Crate>(read, |_, _, out| {
        out.look(Solid::new(CUBE, WOOD));
    });
    let rewritten = read.resource::<Rules>().seeded == Seeded::GlowRewritten;
    out.each::<Beacon>(read, |_, beacon, out| {
        out.look(Solid::new(BALL, GLASS));
        match (beacon.lit, rewritten) {
            // Declared once, when it is lit: the producer's shader draws the rise.
            (Some(lit), false) => drop(out.look(Glow::new(glow(lit)))),
            // The seed: its value at the tick, declared again at each tick of the rise.
            (Some(lit), true) => {
                let now = glow(lit).at(read.tick(), 0.0);
                out.look(Glow::new(Track::constant(now)));
            }
            (None, _) => {}
        }
    });
}

/// The camera follows the player from five metres up and eight behind, looking
/// at it; the scene is exposed for the sun and tone-mapped.
pub fn view(read: &Read, view: &mut ViewTick) {
    let mut player = None;
    read.query::<&Walker>()
        .for_each_entity(|e, _| player = Some(e));
    if let Some(player) = player {
        view.rig(|| {
            Follow::new(player, Lens::perspective(core::f32::consts::FRAC_PI_3, 0.1))
                .look_from(Vec3::new(0.0, 5.0, 8.0), Vec3::Y)
        });
    }
    view.post(Grade {
        exposure: -15.0,
        ..Grade::default()
    });
    view.post(ToneMap {
        curve: ToneCurve::Filmic,
    });
}
