//! Schema for the embedded Contract HUD Plant Life Web build (`plant-life.say` + `hud_json`).
use exact_game_plant_life::contract_hud::ContractWindowed as Drift;
use exact_game_plant_life::Args;
mod exact_game_drift {
    pub const SEED: u64 = exact_game_plant_life::SEED;
}
mod schema {
    use super::*;
    include!("../../../web/fixture/examples/schema/body.rs");
    use exact_game_core::Publication;
    use exact_game_plant_life::contract_hud::{HUD_JSON, SAY};

    fn row<T: Data>(p: Publication<T>) -> String {
        let (name, value) = p.shape();
        format!("{name:?}:{}", shape_with_caps(&value, Some((256, 4096))))
    }

    pub fn print() {
        let rows = [row(HUD_JSON)];
        println!("export const publications = {{{}}};", rows.join(","));
        let commands = [
            row(Publication::<u64>::named(exact_game_plant_life::AWAY)),
            row(Publication::<String>::named(SAY)),
        ];
        println!("export const messagesIn = {{{}}};", commands.join(","));
        println!("export const messagesOut = {{}};");
        println!(
            "export const bridgeWire = {};",
            shape(&Vec::<exact_game_web::HostRecord>::shape())
        );
        println!(
            "export const actions = {:?};",
            exact_game_plant_life::host::ACTIONS
        );
        main();
    }
}
fn main() {
    schema::print();
}
