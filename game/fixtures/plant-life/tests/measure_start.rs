//! The page's start: a renderer as the page makes it, its producers, and the
//! solids that draw the baked art, as shelving the catalogue adds them, nine
//! times; each run's nanoseconds. A measurement, not a check.

mod support;

use exact_game_plant_life::{art, host, Drawn};
use exact_game_web::WebGame;
use std::time::Instant;

#[test]
#[ignore = "records paired release timings"]
fn measure_start() {
    let baked = support::art::baked();
    let runs: Vec<String> = (0..9)
        .map(|_| {
            let started = Instant::now();
            let mut renderer = Drawn::renderer(1, 1);
            host::producers(&mut renderer);
            let shelf = exact_game_asset::Shelf::default();
            let models = art::add(&mut renderer, &shelf, &baked.catalogue);
            let ns = started.elapsed().as_nanos();
            drop(std::hint::black_box((
                renderer,
                models.expect("the art is added"),
            )));
            ns.to_string()
        })
        .collect();
    println!("start-plant-life {}", runs.join(" "));
}
