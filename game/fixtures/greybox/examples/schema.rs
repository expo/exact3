//! The page's schema: arguments, input, the count the HUD reads, the actions it
//! presses, and the names a delivery does not carry.
// An Android build links neither the page's crates nor the scenario drive:
// there this example's main says so and fails.
#[cfg(not(target_os = "android"))]
use exact_game_greybox::{Args, Greybox as Drift};
#[cfg(not(target_os = "android"))]
mod exact_game_drift {
    pub const SEED: u64 = exact_game_greybox::SEED;
}
#[cfg(not(target_os = "android"))]
mod schema {
    use super::*;
    include!("../../../web/fixture/examples/schema/body.rs");
    pub fn print() {
        let (name, value) = exact_game_greybox::look::BEACONS.shape();
        let beacons = format!("{name:?}:{}", shape_with_caps(&value, Some((256, 4096))));
        println!("export const publications = {{{beacons}}};");
        println!("export const messagesIn = {{}};");
        println!("export const messagesOut = {{}};");
        println!(
            "export const bridgeWire = {};",
            shape(&Vec::<exact_game_web::HostRecord>::shape())
        );
        println!("export const actions = {:?};", exact_game_greybox::ACTIONS);
        println!(
            "export const gamepadShape = {};",
            shape(&exact_game_web::devices::Physical::shape())
        );
        main();
    }
}
#[cfg(not(target_os = "android"))]
fn main() {
    schema::print();
}

#[cfg(target_os = "android")]
fn main() {
    eprintln!("unsupported on android");
    std::process::exit(1);
}
