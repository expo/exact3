//! Prints the pinned run's hash after 600 ticks, for the architecture it is built for.

fn main() {
    println!("{:#018x}", exact_game_drift::run(&Default::default(), 600));
}
