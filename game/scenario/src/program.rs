//! A game's drive as a native program, which `game/scripts/architectures` runs:
//! `write <file>` encodes the scenario's drive, `run <file>` runs an encoded drive
//! and prints each pin, and `loaded <file>` and `restarted <file>` run it as those
//! histories ([`History`]), whose pins a proof holds equal to `run`'s.

use crate::{drive_history, History, Scenario};
use exact_game_core::Game;
use std::ffi::OsString;
use std::process::ExitCode;

/// How a drive example is run.
const USAGE: &str = "usage: <drive-example> <write|run|loaded|restarted> <drive-file>";

/// Runs a drive example's command line for game `G` and the scenario `made`:
/// `write <file>` writes the scenario's encoded drive, and `run <file>` runs an
/// encoded drive and prints one line a pin, its tick, the world's hash and the
/// digest of what was emitted; `loaded <file>` and `restarted <file>` print the
/// same for those histories. Anything else, a scenario with no portable drive
/// and a drive the game refuses are printed with the fix and fail.
pub fn drive_program<G: Game>(made: impl FnOnce() -> Scenario) -> ExitCode {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    match drive_command::<G>(&arguments, made) {
        Ok(pins) => {
            print!("{pins}");
            ExitCode::SUCCESS
        }
        Err(refusal) => {
            eprintln!("{refusal}");
            ExitCode::from(2)
        }
    }
}

/// What [`drive_program`] prints for `arguments`, or its refusal.
pub fn drive_command<G: Game>(
    arguments: &[OsString],
    made: impl FnOnce() -> Scenario,
) -> Result<String, String> {
    let [mode, file] = arguments else {
        return Err(USAGE.to_owned());
    };
    if mode == "write" {
        let drive = made().drive()?;
        std::fs::write(file, drive.encode())
            .map_err(|error| format!("the drive was not written to {file:?}: {error}"))?;
        return Ok(String::new());
    }
    let history = match mode.to_str() {
        Some("run") => History::Uninterrupted,
        Some(word) => History::named(word).ok_or(USAGE)?,
        None => return Err(USAGE.to_owned()),
    };
    let bytes = std::fs::read(file)
        .map_err(|error| format!("the drive was not read from {file:?}: {error}"))?;
    let mut pins = String::new();
    for hash in drive_history::<G>(&bytes, history)? {
        let (tick, world, emitted) = (hash.tick.0, hash.world, hash.emitted);
        pins.push_str(&format!("{tick} {world:#018x} {emitted:#018x}\n"));
    }
    Ok(pins)
}
