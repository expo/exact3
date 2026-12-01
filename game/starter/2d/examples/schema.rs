//! The shapes the page build reads: the game's arguments, input and names, and the
//! seed `page.mjs` states.
use exact_game_starter_2d::{TheGame, SEED};

fn main() {
    exact_game_web::schema::print::<TheGame>(SEED);
}
