//! Drift in a page: its existing sprites and props, plus held input receipts.

#![forbid(unsafe_code)]

use exact_game_core::math::{Pose, Vec2, Vec3};
use exact_game_core::*;
use exact_game_drift::{Body, Drift as Base, PROPS};
use exact_game_web::{Renderer, WebGame};

#[derive(Clone, Copy, Debug, Data)]
pub struct Args {
    pub bodies: u32,
    pub rest: bool,
    pub panic_at: u64,
}
impl Default for Args {
    fn default() -> Self {
        Self {
            bodies: 64,
            rest: false,
            panic_at: 0,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Receipt {
    pub pointer: [i32; 2],
}
components! { resources: [Receipt], }

pub struct Drift;
impl Game for Drift {
    type Args = Args;
    fn registration() -> Registration {
        Base::registration().list(list())
    }
    fn setup(w: &mut World, args: &Args) {
        Base::setup(w, &base(args));
        w.insert_resource(Receipt { pointer: [0, 0] });
        let bodies: Vec<_> = w
            .query::<&Body>()
            .iter()
            .map(|(e, b)| (e, b.position))
            .collect();
        for (e, p) in bodies {
            w.insert(e, Transform(at(p)));
        }
        for [x, y] in PROPS.0 {
            w.spawn(Transform(Pose {
                translation: Vec3::new(x, y, PROPS.1),
                ..Pose::IDENTITY
            }));
        }
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        if args.panic_at == u32::MAX as u64 {
            exact_game_2d::Atlas::new([2, 3], [1, 1], Vec::new());
        }
        if args.panic_at != 0 && w.tick().0 + 1 == args.panic_at {
            panic!("fixture panic at tick {}", args.panic_at);
        }
        exact_game_drift::tick_pinned(w, input, &base(args));
        let player = input.player(Player(0));
        for pointer in player.pointers() {
            w.resource_mut::<Receipt>().pointer = pointer.position;
        }
        let direction = i32::from(player.held("right")) - i32::from(player.held("left"));
        if direction != 0 {
            let first = w.query::<&Body>().iter().next().map(|(e, _)| e);
            if let Some(e) = first {
                let position = {
                    let mut body = w.require_mut::<Body>(e);
                    body.position.x += direction as f32 * 0.25;
                    body.position
                };
                *w.require_mut::<Transform>(e) = Transform(at(position));
            }
        }
    }
    fn present(w: &Read, p: &mut Present, settings: &Settings) {
        Base::present(w, p, settings);
    }
    fn view(w: &Read, v: &mut ViewTick) {
        Base::view(w, v);
    }
}
fn base(args: &Args) -> exact_game_drift::Args {
    exact_game_drift::Args {
        bodies: args.bodies,
        movers: if args.rest { 0 } else { 2 },
        ..Default::default()
    }
}
fn at(p: Vec2) -> Pose {
    Pose {
        translation: Vec3::new(p.x, p.y, 0.),
        ..Pose::IDENTITY
    }
}
/// The game's identity (LLP 1183.000 F7), which its saves carry and a load checks:
/// the number of its logic, which changes when a change makes an older save mean
/// something else. It reads no simulation content. Its page and its window give
/// this one.
pub const IDENTITY: Identity = Identity {
    logic: 0x6472_6966_7401,
    content: 0,
};
impl WebGame for Drift {
    fn producers(r: &mut Renderer) {
        r.add(exact_game_drift::sprites());
        r.add(exact_game_drift::meshes());
    }
    fn identity() -> Identity {
        IDENTITY
    }
    fn inspect(sim: &Sim) -> String {
        let w = sim.world();
        let mut bodies = w.query::<&Body>();
        let x = bodies.iter().next().map_or(0., |(_, b)| b.position.x);
        drop(bodies);
        let [a, b] = w.resource::<Receipt>().pointer;
        // The same JSON without `Debug` or formatting, which a delivery would link
        // only for this.
        #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
        return data::text(&[
            "{\"x_bits\":",
            &data::decimal(x.to_bits().into()),
            ",\"pointer\":[",
            &data::signed(a.into()),
            ",",
            &data::signed(b.into()),
            "]}",
        ]);
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        format!("{{\"x\":{x},\"pointer\":{:?}}}", [a, b])
    }
}
exact_game_web::export!(Drift);
