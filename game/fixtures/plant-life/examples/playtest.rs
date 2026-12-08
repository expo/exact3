//! Dev-only headless JSONL playtest binary for `exact-game-plant-life` (`LLP 1226.003 D1`).
//! Driven by `bun game/dev/playtest.mjs --bin "cargo run --manifest-path game/Cargo.toml -p exact-game-plant-life --example playtest --"`.
use exact_game_core::Read;
use exact_game_plant_life::{contract_hud::ContractWindowed, Args, Farm, IDENTITY, SEED};
use exact_game_playtest::OrderedMap;
use exact_game_playtest::{run_stdio_jsonl, FactValue, PlaytestAdapter, PlaytestSession};
use std::io::{self, BufReader, BufWriter};

#[derive(Clone, Default)]
struct PlantLifeAdapter;

impl PlaytestAdapter<ContractWindowed> for PlantLifeAdapter {
    fn observe_facts(&self, read: &Read<'_>, out: &mut OrderedMap<String, FactValue>) {
        let farm = read.resource::<Farm>();
        out.insert("coins".into(), FactValue::Int(farm.coins as i64));
        out.insert("orders".into(), FactValue::Int(i64::from(farm.orders)));
        out.insert("tick".into(), FactValue::Int(read.tick().0 as i64));
    }
}

fn main() {
    let mut session = PlaytestSession::<ContractWindowed, _>::new(
        Args::default(),
        SEED,
        IDENTITY,
        PlantLifeAdapter,
    )
    .expect("plant-life playtest session constructs");
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_stdio_jsonl(
        &mut session,
        BufReader::new(stdin.lock()),
        BufWriter::new(stdout.lock()),
    )
    .expect("plant-life playtest stdio loop");
}
