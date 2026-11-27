use exact_game_bridge::{Args, CounterGame as Drift};
mod exact_game_drift {
    pub const SEED: u64 = 0;
}
mod schema {
    use super::*;
    include!("../../../web/fixture/examples/schema/body.rs");
    pub fn print() {
        use exact_game_bridge::{
            Counter, ADD, ADDED, COMMANDS, DETAILED, NAMES, PAIR, PAYLOAD, WIDE,
        };
        let rows = NAMES
            .iter()
            .map(|name| {
                let (name, value) = exact_game_core::Publication::<Counter>::named(name).shape();
                format!("{name:?}:{}", shape_with_caps(&value, Some((256, 4096))))
            })
            .collect::<Vec<_>>()
            .join(",");
        let (name, value) = PAYLOAD.shape();
        let payload = format!("{name:?}:{}", shape_with_caps(&value, Some((256, 4096))));
        let (name, value) = WIDE.shape();
        let wide = format!("{name:?}:{}", shape_with_caps(&value, Some((256, 4096))));
        let without_plain = [DETAILED.shape(), PAIR.shape()]
            .map(|(name, value)| format!("{name:?}:{}", shape_with_caps(&value, Some((256, 4096)))))
            .join(",");
        println!("export const publications = {{{rows},{payload},{wide},{without_plain}}};");
        let incoming = [ADD.shape(), COMMANDS.shape()]
            .map(|(name, value)| format!("{name:?}:{}", shape_with_caps(&value, Some((256, 4096)))))
            .join(",");
        println!("export const messagesIn = {{{incoming}}};");
        let (name, value) = ADDED.shape();
        println!(
            "export const messagesOut = {{{name:?}:{}}};",
            shape_with_caps(&value, Some((256, 4096)))
        );
        println!(
            "export const bridgeWire = {};",
            shape(&Vec::<exact_game_web::HostRecord>::shape())
        );
        println!("export const actions = {:?};", exact_game_bridge::ACTIONS);
        main();
    }
}
fn main() {
    schema::print();
}
