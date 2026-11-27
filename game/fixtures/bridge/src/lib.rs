//! A saved count, published as the page's own HTML, with valued and held input.
#![forbid(unsafe_code)]
use exact_game_core::*;
use exact_game_web::{Renderer, WebGame};

#[derive(Clone, Copy, Default, Data)]
pub struct Args {
    pub names: u8,
    pub every: u8,
    pub wide: u64,
    pub automatic: bool,
    pub paused: bool,
    pub large: u8,
}
#[derive(Clone, Copy, Default, Data)]
pub struct Counter {
    pub count: i32,
    pub moves: u32,
}
#[derive(Clone, Copy, Default, Data)]
pub struct Delta {
    pub amount: i32,
}
#[derive(Clone, Default, Data)]
pub struct Payload {
    #[data(owned)]
    pub items: Vec<u8>,
    #[data(owned)]
    pub text: String,
}
#[derive(Clone, Copy, Default, Data)]
pub struct Wallet {
    pub coins: u64,
}
#[derive(Clone, Copy, Default, Data)]
pub struct Wide {
    pub wallet: Wallet,
}
#[derive(Clone, Copy, Data)]
pub enum Detailed {
    Value { number: u32 },
}
#[derive(Clone, Copy, Data)]
pub struct Pair(pub u32, pub u32);
components! { resources: [Counter, Args] }
pub const PAYLOAD: Publication<Payload> = Publication::named("payload");
pub const WIDE: Publication<Wide> = Publication::named("wide");
pub const DETAILED: Publication<Detailed> = Publication::named("detailed");
pub const PAIR: Publication<Pair> = Publication::named("pair");
pub const COUNT: Publication<Counter> = Publication::named("count");
pub const ACTIONS: [&str; 2] = ["move", "button-only"];
pub const ADD: Publication<Delta> = Publication::named("add");
pub const COMMANDS: Publication<String> = Publication::named("commands");
pub const ADDED: Publication<Delta> = Publication::named("added");
pub const NAMES: [&str; 32] = [
    "count", "count01", "count02", "count03", "count04", "count05", "count06", "count07",
    "count08", "count09", "count10", "count11", "count12", "count13", "count14", "count15",
    "count16", "count17", "count18", "count19", "count20", "count21", "count22", "count23",
    "count24", "count25", "count26", "count27", "count28", "count29", "count30", "count31",
];
pub struct CounterGame;
impl Game for CounterGame {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new()
            .pause("paused")
            .list(list())
            .list(publish::list())
            .list(exact_game_2d::list())
            .list(exact_game_render_core::list())
    }
    fn setup(w: &mut World, args: &Args) {
        w.insert_resource(*args);
        w.insert_resource(Counter::default());
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        if args.automatic && (w.tick().0 + 1).is_multiple_of(u64::from(args.every.max(1))) {
            w.resource_mut::<Counter>().count += 1;
        }
        if ACTIONS
            .iter()
            .any(|action| input.player(Player(0)).held(action))
        {
            let mut counter = w.resource_mut::<Counter>();
            counter.moves = counter.moves.wrapping_add(1);
        }
        for message in input.messages().iter().filter(|m| m.topic == "add") {
            let Ok(delta) = message.value::<Delta>() else {
                continue;
            };
            let mut counter = w.resource_mut::<Counter>();
            counter.count = counter.count.wrapping_add(delta.amount);
            drop(counter);
            w.emit("added", delta);
        }
        for text in input
            .messages()
            .iter()
            .filter(|m| m.topic == "commands")
            .filter_map(|m| m.value::<String>().ok())
        {
            let Some(amount) = text
                .strip_prefix("add ")
                .and_then(|n| n.parse::<i32>().ok())
            else {
                continue;
            };
            let mut counter = w.resource_mut::<Counter>();
            counter.count = counter.count.wrapping_add(amount);
            drop(counter);
            w.emit("added", Delta { amount });
        }
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let counter = out.resource::<Counter>(w);
            let args = out.resource::<Args>(w);
            if args.large != 0 {
                let (items, text) = match args.large {
                    1 => (257, 0),
                    2 => (0, 4097),
                    3 => (256, 4096),
                    _ => (0, 0),
                };
                out.look(Publish::new(
                    PAYLOAD,
                    &Payload {
                        items: vec![7; items],
                        text: "x".repeat(text),
                    },
                ));
            }
            if args.wide != 0 {
                out.look(Publish::new(
                    WIDE,
                    &Wide {
                        wallet: Wallet { coins: args.wide },
                    },
                ));
            }
            if counter.count >= 0 {
                for name in &NAMES[..usize::from(args.names).min(32)] {
                    out.look(Publish::new(Publication::<Counter>::named(name), &*counter));
                }
            }
            let x = (counter.moves % 100) as f32 / 25.0 - 2.0;
            out.instance("marker")
                .look(exact_game_2d::Shape::circle(0.3, [64, 210, 180, 255]))
                .look(exact_game_render_core::Place(math::Pose {
                    translation: math::Vec3::new(x, 0.0, 0.0),
                    ..math::Pose::IDENTITY
                }));
        });
    }
    fn view(_: &Read, view: &mut ViewTick) {
        view.camera(Camera::new(math::Pose::IDENTITY, Lens::orthographic(6.0)));
    }
}
impl WebGame for CounterGame {
    fn identity() -> Identity {
        Identity {
            logic: 0x6272_6964_6765,
            content: 0,
        }
    }
    fn producers(renderer: &mut Renderer) {
        renderer.add(
            exact_game_2d::Sprites::new(exact_game_2d::Atlas::flat(1, 1, &[[255; 4]])).shapes(),
        );
    }
}
#[cfg(target_arch = "wasm32")]
exact_game_web::export!(CounterGame);
#[cfg(target_arch = "wasm32")]
exact_game_web::export_bridge!();

#[cfg(target_arch = "wasm32")]
exact_game_web::export_messages!();
