//! One marker, sent left and right by two actions, that tells its host when it
//! comes to rest.
#![forbid(unsafe_code)]

use exact_game_2d::Shape;
use exact_game_core::math::{Pose, Vec2, Vec3};
use exact_game_core::*;
use exact_game_render_core::Place;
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

    fn view(read: &Read, view: &mut ViewTick) {
        // Leave a unit beyond each stop, even when the view is taller than it is wide.
        let reach = REACH as f32 / 64.0;
        let [w, h] = view.size_pixels();
        let aspect = w.max(1) as f32 / h.max(1) as f32;
        let height = (2.0 * (reach + 1.0) / aspect).max(4.0);
        view.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(height)));

        let mint = [96, 219, 197, 255];
        let chalk = [157, 235, 211, 255];
        let cream = [255, 249, 218, 255];
        let shadow = [38, 160, 156, 255];
        let ink = [20, 49, 69, 255];
        let at = |x, y| {
            Place(Pose {
                translation: Vec3::new(x, y, 0.0),
                ..Pose::IDENTITY
            })
        };

        let field = Vec2::new(height * aspect, height) * 0.5;
        view.instance("field")
            .look(Shape::rounded_box(field, 0.0, mint).layer(-2));
        view.instance("circle")
            .look(Shape::ring(1.32, 0.035, chalk).layer(-1));
        view.instance("centre")
            .look(Shape::rounded_box(Vec2::new(0.018, field.y), 0.0, chalk).layer(-1));

        let track = |fill, rim| {
            Shape::rounded_box(Vec2::new(reach + 0.6, 0.6), 0.6, fill).outline(0.06, rim)
        };
        view.instance("shadow")
            .look(at(0.0, -0.12))
            .look(track(shadow, shadow));
        view.instance("track").look(track(ink, cream).layer(1));
        for side in [-1, 1] {
            let x = side as f32 * reach;
            view.instance(&side)
                .look(at(x, 0.0))
                .look(Shape::ring(0.45, 0.04, mint).layer(2));
            for arm in [-1, 1] {
                let to = Vec2::new(-0.15 * side as f32, arm as f32 * 0.15);
                view.instance(&[side, arm])
                    .look(at(x * 0.55, 0.0))
                    .look(Shape::capsule(to, 0.04, mint).layer(2));
            }
        }

        // Only the marker is an entity. Its transform moves the puck between the rings.
        read.query::<&Marker>().for_each_entity(|entity, _| {
            let puck = Shape::circle(0.34, [252, 106, 68, 255]).outline(0.05, cream);
            view.look(entity, puck.layer(3));
        });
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
