//! The page's schema: arguments, input, the publications and messages a page reads
//! and sends, the actions it presses, and the names a delivery does not carry.
use exact_game_plant_life::{Args, Drawn as Drift};
mod exact_game_drift {
    pub const SEED: u64 = exact_game_plant_life::SEED;
}
mod schema {
    use super::*;
    include!("../../../web/fixture/examples/schema/body.rs");
    use exact_game_core::Publication;
    use exact_game_plant_life::{published, Command, Note};

    fn row<T: Data>(p: Publication<T>) -> String {
        let (name, value) = p.shape();
        format!("{name:?}:{}", shape_with_caps(&value, Some((256, 4096))))
    }

    pub fn print() {
        let rows = [
            row(published::STATUS),
            row(published::PLOT),
            row(published::TIMERS),
            row(published::CLOCK),
            row(published::SHOP),
            row(published::CATALOGUE),
            row(published::BACKPACK),
            row(published::SHOWING),
        ];
        println!("export const publications = {{{}}};", rows.join(","));
        let commands = [
            row(Publication::<u64>::named(exact_game_plant_life::AWAY)),
            row(Publication::<Command>::named(
                exact_game_plant_life::COMMAND,
            )),
            row(Publication::<u32>::named(exact_game_plant_life::PAGE)),
        ];
        println!("export const messagesIn = {{{}}};", commands.join(","));
        let notes = row(Publication::<Note>::named(exact_game_plant_life::NOTE.name));
        println!("export const messagesOut = {{{notes}}};");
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
