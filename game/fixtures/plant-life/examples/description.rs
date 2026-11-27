//! `description <path>`: writes Plant Life's authoring description, with every
//! model of its art declared, where the bake reads it (LLP 1183.006 B2).
use exact_game_core::authoring::Asset;

/// The bake's kind of a model.
const MODEL: u8 = 5;

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let [path] = &argv[..] else {
        panic!("usage: description <path>");
    };
    let described = exact_game_core::authoring::describe::<exact_game_plant_life::Drawn, ()>();
    let mut description = described.unwrap_or_else(|refused| panic!("{refused}"));
    for (line, path) in exact_game_plant_life::art::paths().into_iter().enumerate() {
        description.assets.push(Asset {
            name: path.into(),
            kind: MODEL,
            code: false,
            path: path.into(),
            facts: vec![],
            file: "src/art.rs".into(),
            line: line as u32 + 1,
        });
    }
    std::fs::write(path, description.export()).expect("the description is written");
}
