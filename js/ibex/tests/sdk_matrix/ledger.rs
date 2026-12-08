//! The 15-fixture run and its ledger, `js/ibex/sdk-matrix-ledger.toml`.
//!
//! Each row holds what a run decides (status, the classified stop, pumps, fuel, entropy
//! draws, template eligibility and the burst's size) and what it measured (wall times). A
//! run fails when a decided field differs from its row; times are recorded, not compared. A
//! bundle that is missing or not the matrix's fails the run before anything is compared or
//! written: it is never a row.
use super::burst;
use super::replay::{self, Fixture};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Calls in each burst (LLP 1208 D5 Bar 5).
const BURST: usize = 20;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Ledger {
    pub fixture: Vec<Row>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Row {
    pub name: String,
    /// `pass`, or `stop` with `stop` naming the stage and its first refusal.
    pub status: String,
    pub stop: String,
    pub pumps: u64,
    pub fuel: u64,
    pub entropy_draws: u64,
    pub template_eligible: bool,
    pub burst_calls: usize,
    pub compile_ms: f64,
    pub cold_ms: f64,
    pub burst_median_ms: f64,
    pub burst_max_ms: f64,
    pub fresh_median_ms: f64,
}

impl Row {
    /// The fields a run decides.
    fn decided(&self) -> (&str, &str, u64, u64, u64, bool, usize) {
        (
            &self.status,
            &self.stop,
            self.pumps,
            self.fuel,
            self.entropy_draws,
            self.template_eligible,
            self.burst_calls,
        )
    }
}

fn ms(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 1e5).round() / 100.0
}

fn stopped(name: &str, stop: String) -> Row {
    if !stop.is_empty() {
        eprintln!("{name}: {stop}");
    }
    Row {
        name: name.into(),
        status: "stop".into(),
        stop: stop.replace('\n', " "),
        pumps: 0,
        fuel: 0,
        entropy_draws: 0,
        template_eligible: false,
        burst_calls: 0,
        compile_ms: 0.0,
        cold_ms: 0.0,
        burst_median_ms: 0.0,
        burst_max_ms: 0.0,
        fresh_median_ms: 0.0,
    }
}

/// The fixture's bundle from `bundles`, refused when it is missing, is not the matrix's by
/// SHA-256, or is not UTF-8.
pub fn load_bundle(fixture: &Fixture, bundles: &std::path::Path) -> Result<String, String> {
    let path = bundles.join(format!("{}.mjs", fixture.name));
    let source = std::fs::read(&path).map_err(|error| {
        format!(
            "bundle {}: {error}; build it with bun bundle.mjs",
            path.display()
        )
    })?;
    replay::verify_bundle(fixture, &source)?;
    String::from_utf8(source).map_err(|_| format!("bundle {} is not UTF-8", path.display()))
}

/// Run one fixture: compile its graph, call it once cold, then burst it.
fn row(fixture: &Fixture, source: &str) -> Row {
    let name = fixture.name.as_str();
    let units = replay::platform_units(name);
    let started = Instant::now();
    let module = match replay::compile(source, &fixture.operation, &units, "") {
        Ok(module) => module,
        Err(fault) => return stopped(name, format!("compile: {fault}")),
    };
    let compile_ms = ms(started.elapsed());
    let mut engine = replay::hardened_engine();
    let trace = || replay::trace(name);
    let cold = replay::run(&mut engine, &module, fixture, trace());
    if let Err(why) = cold.passes(fixture) {
        return stopped(name, format!("run: {why}"));
    }
    let fresh = replay::compile(source, &fixture.operation, &units, replay::FRESH)
        .expect("the fresh reference compiles as the fixture did");
    let mut row = Row {
        status: "pass".into(),
        stop: String::new(),
        pumps: cold.pumps,
        fuel: cold.fuel,
        entropy_draws: cold.entropy_draws,
        compile_ms,
        cold_ms: ms(cold.wall),
        ..stopped(name, String::new())
    };
    match burst::run(fixture, &module, &fresh, BURST, &trace) {
        Ok(measured) => {
            row.template_eligible = measured.template_eligible;
            row.burst_calls = measured.calls;
            row.burst_median_ms = ms(measured.median);
            row.burst_max_ms = ms(measured.max);
            row.fresh_median_ms = ms(measured.fresh_median);
        }
        Err(why) => {
            row.status = "stop".into();
            row.stop = format!("burst: {}", why.lines().next().unwrap_or_default());
        }
    }
    row
}

/// Every fixture's row, after every bundle is loaded and verified: a missing or tampered
/// bundle refuses the whole run, naming each such bundle.
pub fn measure(fixtures: &[Fixture], bundles: &std::path::Path) -> Result<Vec<Row>, String> {
    let (sources, refused): (Vec<_>, Vec<_>) = fixtures
        .iter()
        .map(|fixture| load_bundle(fixture, bundles))
        .partition(Result::is_ok);
    if !refused.is_empty() {
        let refused: Vec<String> = refused.into_iter().filter_map(Result::err).collect();
        return Err(refused.join("\n"));
    }
    let rows = fixtures
        .iter()
        .zip(sources.into_iter().map(Result::unwrap))
        .map(|(fixture, source)| {
            let row = row(fixture, &source);
            eprintln!(
                "{:<9} {:<4} fuel {:>10} pumps {:>2} template {:<5} burst {:>2} cold {:>9.2} ms median {:>8.2} ms max {:>8.2} ms fresh {:>9.2} ms {}",
                row.name, row.status, row.fuel, row.pumps, row.template_eligible, row.burst_calls,
                row.cold_ms, row.burst_median_ms, row.burst_max_ms, row.fresh_median_ms, row.stop
            );
            row
        })
        .collect();
    Ok(rows)
}

pub fn run_matrix() {
    let bundles = std::env::var_os("S2_BUNDLES")
        .map(std::path::PathBuf::from)
        .expect("set S2_BUNDLES to the directory bun bundle.mjs wrote");
    let matrix = replay::matrix();
    assert_eq!(matrix.bundle.len(), 15, "the matrix pins fifteen fixtures");
    let rows = measure(&matrix.bundle, &bundles).unwrap_or_else(|refused| panic!("{refused}"));
    let passed = rows.iter().filter(|row| row.status == "pass").count();
    eprintln!("{passed}/15 fixtures pass");
    let path = replay::repo_root().join("js/ibex/sdk-matrix-ledger.toml");
    let measured = Ledger { fixture: rows };
    if std::env::var_os("EXACT_IBEX_WRITE_SDK_LEDGER").is_some() {
        let text = toml::to_string(&measured).expect("the ledger serializes");
        let header = "# Written by the sdk_matrix_15 test (js/ibex/tests/sdk_matrix_15.rs) with\n\
                      # EXACT_IBEX_WRITE_SDK_LEDGER=1; times are one release run's, on one machine.\n\n";
        std::fs::write(&path, format!("{header}{text}")).expect("the ledger writes");
        return;
    }
    let differences = differences(&recorded(), &measured);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// The checked-in ledger.
pub fn recorded() -> Ledger {
    let path = replay::repo_root().join("js/ibex/sdk-matrix-ledger.toml");
    let text = std::fs::read_to_string(&path).expect("js/ibex/sdk-matrix-ledger.toml reads");
    toml::from_str(&text).expect("the ledger parses")
}

/// Each row whose decided fields differ from the ledger's row at its place, and a row the
/// run or the ledger lacks.
pub fn differences(recorded: &Ledger, measured: &Ledger) -> Vec<String> {
    let mut differences = Vec::new();
    for (index, row) in measured.fixture.iter().enumerate() {
        match recorded.fixture.get(index) {
            Some(was) if was.name == row.name && was.decided() == row.decided() => {}
            was => differences.push(format!(
                "{}: ran {:?}, ledger holds {:?}",
                row.name,
                row.decided(),
                was.map(Row::decided)
            )),
        }
    }
    for was in recorded.fixture.iter().skip(measured.fixture.len()) {
        differences.push(format!(
            "{}: not run, ledger holds {:?}",
            was.name,
            was.decided()
        ));
    }
    differences
}
