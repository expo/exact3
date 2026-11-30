fn main() {
    use exact_game_lantern_isle::{level, LanternIsle};
    exact_game_web::schema::print::<LanternIsle>(level().seed);
}
