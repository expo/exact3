//! Schema generator for `game/web/build.mjs` (Exact3 Spectacle).

use exact_game_core::Publication;
use exact_game_spectacle::{
    hud::{HUD_JSON, SAY},
    Args, SpectacleGame as Drift,
};

mod exact_game_drift {
    pub const SEED: u64 = exact_game_spectacle::SEED;
}

mod schema {
    use super::*;
    include!("../../../web/fixture/examples/schema/body.rs");

    fn row<T: Data>(p: Publication<T>) -> String {
        let (name, value) = p.shape();
        format!("{name:?}:{}", shape_with_caps(&value, Some((256, 8192))))
    }

    pub fn print() {
        let pub_row = row(HUD_JSON);
        println!("export const publications = {{{pub_row}}};");
        let cmd_row = row(Publication::<String>::named(SAY));
        println!("export const messagesIn = {{{cmd_row}}};");
        println!("export const messagesOut = {{}};");
        println!(
            "export const bridgeWire = {};",
            shape(&Vec::<exact_game_web::HostRecord>::shape())
        );
        println!(
            "export const actions = {:?};",
            [
                "scene0",
                "scene1",
                "scene2",
                "scene3",
                "act",
                "secondary",
                "reset",
                "toggle_hud",
            ]
        );
        main();
    }
}

fn main() {
    schema::print();
}
