//! One marker, sent left and right by two actions, that tells its host when it
//! comes to rest.
#![forbid(unsafe_code)]

use exact_game_core::math::Pose;
use exact_game_core::*;
use exact_game_web::{Renderer, WebGame};

/// The game's identity, which a save carries and a load checks: change `logic` when
/// a change to the rules makes an older save mean something else.
pub const IDENTITY: Identity = Identity {
    logic: 0x1c41_4b03_d9df_379e,
    content: 0,
};

/// The seed the page, the window and the tests start a world from.
pub const SEED: u64 = 1;

/// What a host starts the game with.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Args {
    /// No tick runs while this is set.
    pub paused: bool,
    /// How far one tick of an action sends the marker, in sixty-fourths of a unit.
    /// The default is one glide, so the marker arrives in the tick that sends it.
    pub stride: u8,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            paused: false,
            stride: 4,
        }
    }
}

/// The marker: where it is and where it is going, in sixty-fourths of a unit from
/// the centre.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Marker {
    pub at: i32,
    pub target: i32,
}

/// What the marker tells the host when it comes to rest, on the topic `arrived`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Arrived {
    pub at: i32,
}

components! {
    saved: [Marker],
}

/// The farthest the marker goes from the centre.
pub const REACH: i32 = 160;

/// How far the marker moves toward its target in one tick.
pub const GLIDE: i32 = 4;

pub struct TheGame;

impl Game for TheGame {
    type Args = Args;

    fn registration() -> Registration {
        Registration::new()
            .hz(60)
            .pause("paused")
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_render_core::list())
    }

    fn setup(world: &mut World, _: &Args) {
        world.spawn((Marker { at: 0, target: 0 }, Transform(Pose::IDENTITY)));
    }

    fn tick(world: &mut World, input: &Input, args: &Args) {
        // A tap that is pressed and released within one tick is held for none of it.
        let player = input.player(Player(0));
        let moving = |action| i32::from(player.held(action) || player.pressed(action));
        let direction = moving("right") - moving("left");
        let mut markers = world.query::<&Marker>();
        let found = markers
            .iter()
            .next()
            .map(|(entity, marker)| (entity, *marker));
        drop(markers);
        let Some((entity, was)) = found else { return };
        let stride = direction * i32::from(args.stride);
        let target = (was.target + stride).clamp(-REACH, REACH);
        let step = (target - was.at).clamp(-GLIDE, GLIDE);
        let marker = Marker {
            at: was.at + step,
            target,
        };
        // A tick that changes nothing writes nothing.
        if marker == was {
            return;
        }
        *world.require_mut::<Marker>(entity) = marker;
        if step != 0 {
            world.require_mut::<Transform>(entity).0.translation.x = marker.at as f32 / 64.0;
            if marker.at == marker.target {
                world.emit("arrived", Arrived { at: marker.at });
            }
        }
    }

    fn present(read: &Read, present: &mut Present, _: &Settings) {
        present.each::<Marker>(read, |_, _, out| {
            out.look(exact_game_2d::Shape::circle(0.3, [64, 210, 180, 255]));
        });
    }

    fn view(_: &Read, view: &mut ViewTick) {
        view.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(6.0)));
    }
}

impl WebGame for TheGame {
    fn producers(renderer: &mut Renderer) {
        let atlas = exact_game_2d::Atlas::flat(1, 1, &[[255; 4]]);
        renderer.add(exact_game_2d::Sprites::new(atlas).shapes());
    }

    fn identity() -> Identity {
        IDENTITY
    }
}

#[cfg(target_arch = "wasm32")]
exact_game_web::export!(TheGame);

/// The window's keys, as the page binds them in `page.mjs`.
#[cfg(not(target_arch = "wasm32"))]
pub fn bindings() -> exact_game_native::Bindings {
    let mut bindings = exact_game_native::Bindings::new();
    for (action, key) in [
        ("left", "ArrowLeft"),
        ("left", "KeyA"),
        ("right", "ArrowRight"),
        ("right", "KeyD"),
    ] {
        let bound = bindings.bind_action(Player(0), action, key);
        bound.expect("the keys are distinct");
    }
    bindings
}
