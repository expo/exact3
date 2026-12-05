//! Every crop at every stage, in a window: a row a crop, from the seedling to
//! the mature plant with its fruit ripe, then mature with its fruit unripe,
//! gold, and under the weather's mutations. A picture of the art, not a garden
//! anyone plays: `bun game/fixtures/plant-life/build.mjs --window --gallery
//! --release --held --ticks 2 --screenshot gallery.png`.
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
mod gallery {
    use exact_game_core::*;
    use exact_game_plant_life::balance::{CHILLED, FROZEN, GOLD, KINDS, RAINBOW, SHOCKED, WET};
    use exact_game_plant_life::garden::{self, Fruit, Plant};
    use exact_game_plant_life::window::{self, Windowed};
    use exact_game_plant_life::{Args, Plots, Seeded, Shown};

    /// What the columns past the mature plant show: unripe fruit, then each mutation.
    const MUTATED: [u8; 7] = [0, GOLD, RAINBOW, WET, CHILLED, FROZEN, SHOCKED];

    pub struct Gallery;

    impl Game for Gallery {
        type Args = Args;
        fn look_bake() -> Result<Option<authoring::LookBake>, data::refusal::Fragment> {
            Windowed::look_bake()
        }
        fn registration() -> Registration {
            Windowed::registration()
        }
        fn setup(w: &mut World, args: &Args) {
            Windowed::setup(w, args);
            w.resource_mut::<Plots>().size = KINDS as u16;
            w.spawn((Shown {
                first: 0,
                overview: true,
                smooth: false,
            },));
            for kind in 0..KINDS as u8 {
                for column in 0..12u16 {
                    let tile = [column, u16::from(kind)];
                    let e = garden::plant(w, kind, tile, 0);
                    let stage = column.min(4) as u8;
                    if stage < 4 {
                        w.require_mut::<Plant>(e).stage = stage;
                        continue;
                    }
                    w.require_mut::<Plant>(e).stage = 3;
                    let due = w.require::<Plant>(e).next_stage();
                    garden::grow(w, Seeded::None, e, due);
                    let fruits = w.require::<Plant>(e).fruits;
                    for f in fruits.into_iter().flatten() {
                        if column == 5 {
                            continue;
                        }
                        let ripe_at = w.require::<Fruit>(f).ripe_at;
                        garden::ripen_due(w, Seeded::None, f, ripe_at);
                        let muts = MUTATED.get(usize::from(column.saturating_sub(5)));
                        w.require_mut::<Fruit>(f).muts = muts.copied().unwrap_or(0);
                    }
                }
            }
        }
        fn tick(w: &mut World, input: &Input, args: &Args) {
            Windowed::tick(w, input, args);
        }
        fn present(read: &Read, out: &mut Present, settings: &Settings) {
            Windowed::present(read, out, settings);
        }
        fn view(read: &Read, view: &mut ViewTick) {
            Windowed::view(read, view);
        }
    }

    pub fn main() -> std::process::ExitCode {
        let start = match window::start::<Gallery>() {
            Ok(start) => start,
            Err(refused) => {
                eprintln!("{refused}");
                return std::process::ExitCode::FAILURE;
            }
        };
        exact_game_native::run_native(exact_game_native::Options {
            title: "Plant Life: every crop",
            start,
            bindings: Some(exact_game_plant_life::drawn::bindings()),
            size: [1600.0, 1000.0],
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    gallery::main()
}

#[cfg(target_arch = "wasm32")]
fn main() {}
