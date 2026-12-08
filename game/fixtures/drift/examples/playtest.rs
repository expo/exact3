//! Dev-only headless JSONL playtest binary for `exact-game-drift` (`LLP 1226.003 D1`).
//! Driven by `bun game/dev/playtest.mjs --bin "cargo run --manifest-path game/Cargo.toml -p exact-game-drift --example playtest --"`.
use exact_game_core::Read;
use exact_game_drift::{interactive, SEED};
use exact_game_playtest::{
    run_stdio_jsonl, FactValue, OrderedMap, PlaytestAdapter, PlaytestSession,
};
use std::io::{self, BufReader, BufWriter};

#[derive(Clone, Default)]
struct DriftAdapter;

impl PlaytestAdapter<interactive::Drift> for DriftAdapter {
    fn observe_facts(&self, read: &Read<'_>, out: &mut OrderedMap<String, FactValue>) {
        out.insert("tick".into(), FactValue::Int(read.tick().0 as i64));
    }
}

fn main() {
    let mut session = PlaytestSession::<interactive::Drift, _>::new(
        interactive::Args::default(),
        SEED,
        interactive::IDENTITY,
        DriftAdapter,
    )
    .expect("drift playtest session constructs");
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_stdio_jsonl(
        &mut session,
        BufReader::new(stdin.lock()),
        BufWriter::new(stdout.lock()),
    )
    .expect("drift playtest stdio loop");
}
