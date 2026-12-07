//! `description <path>`: writes Plant Life Contract Web's authoring description
//! where the look bake reads it (LLP 1225.003 D1).
fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let [path] = &argv[..] else {
        panic!("usage: description <path>");
    };
    let described = exact_game_core::authoring::describe::<
        exact_game_plant_life::contract_hud::ContractWindowed,
        exact_game_plant_life::tuning::Tuning,
    >();
    let description = described.unwrap_or_else(|refused| panic!("{refused}"));
    std::fs::write(path, description.export()).expect("the description is written");
}
