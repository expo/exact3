use exact_apple_tool::{
    build::{self, Options},
    envelope, envelope_of,
    launch::Command,
    Failure, Result,
};
use exact_diag::ids;
use exact_op::Outcome;
use std::time::Instant;

const USAGE: &str =
    "exact-apple-tool <prebuild|build> <simulator|device> [development] [reference] [core|core-seed|tier2], prebuild host, test host, test simulator, stage device core <directory>, or launch device core <core-identifier> <core-seed-identifier>";

fn operation(args: &[String]) -> Result<Outcome> {
    if let Some(command) = Command::of(args) {
        return command.run(args);
    }
    if args == ["prebuild", "host"] {
        build::prebuild_host()?;
        return Ok(Outcome::new(
            serde_json::json!({"prebuilt": true}),
            "The optimized host inputs are prebuilt.",
        ));
    }
    if args == ["test", "host"] {
        let inputs = build::prebuild_host()?;
        let status = std::process::Command::new(&inputs.check)
            .arg(&inputs.session)
            .arg(&inputs.development)
            .status()
            .map_err(|e| format!("run {}: {e}; rerun prebuild host", inputs.check.display()))?;
        if !status.success() {
            return Err(format!("input-check refused the optimized host inputs ({status})").into());
        }
        return Ok(Outcome::new(
            serde_json::json!({"checked": true}),
            "The optimized host inputs pass input-check.",
        ));
    }
    let simulator = match args.get(1).map(String::as_str) {
        Some("simulator") => true,
        Some("device") => false,
        Some(other) => {
            return Err(Failure::usage(
                ids::CLI_UNEXPECTED_ARGUMENT,
                format!("{other} is not a target; use {USAGE}"),
            ))
        }
        None => {
            return Err(Failure::usage(
                ids::CLI_MISSING_ARGUMENT,
                format!("name a target: {USAGE}"),
            ))
        }
    };
    let verb = args.first().map(String::as_str);
    if let Some(option) = args
        .iter()
        .skip(2)
        .find(|s| !["development", "reference", "core", "core-seed", "tier2"].contains(&s.as_str()))
    {
        return Err(Failure::usage(
            ids::CLI_UNKNOWN_FLAG,
            format!(
                "unknown Apple build option {option}; use development, reference, core, core-seed or tier2"
            ),
        ));
    }
    match verb {
        Some("prebuild") => {
            build::prebuild(simulator)?;
            Ok(Outcome::new(
                serde_json::json!({"prebuilt": true}),
                "The Rust catalogue is prebuilt.",
            ))
        }
        Some("build") => {
            let options = Options {
                simulator,
                development: args.iter().any(|a| a == "development"),
                reference: args.iter().any(|a| a == "reference"),
            };
            // `core` builds hello on the incremental core, beside the default build;
            // `core-seed` is that build with the current engine in the core's place.
            // Each refuses `reference`, which builds an app with no engine.
            let named = |name: &str| args.iter().any(|a| a == name);
            build::outcome(&match (named("core"), named("core-seed"), named("tier2")) {
                (true, true, _) | (true, _, true) | (_, true, true) => {
                    return Err(Failure::usage(
                        ids::CLI_UNEXPECTED_ARGUMENT,
                        "core, core-seed and tier2 are distinct builds; name one",
                    ))
                }
                (true, false, false) => build::build_core(options)?,
                (false, true, false) => build::build_core_seed(options)?,
                (false, false, true) => build::build_tier2(options)?,
                (false, false, false) => build::build(options)?,
            })
        }
        Some("test") if simulator && args.len() == 2 => exact_apple_tool::qualify(),
        _ => Err(Failure::usage(
            ids::CLI_UNKNOWN_VERB,
            format!("unknown Apple operation; use {USAGE}"),
        )),
    }
}

fn main() {
    let started = Instant::now();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let result = operation(&args);
    let value = match Command::of(&args) {
        Some(command) => {
            let argv = command.template().into_iter().map(String::from).collect();
            envelope_of(command.verb(), argv, started, result)
        }
        None => {
            let verb = args.first().cloned().unwrap_or_else(|| "build".into());
            envelope(&verb, started, result)
        }
    };
    println!(
        "{}",
        serde_json::to_string(&value).expect("envelope serializes")
    );
    // What a person reads follows the envelope, so it ends the terminal's output.
    let lines = value.result["lines"].as_array();
    for line in lines.into_iter().flatten().filter_map(|l| l.as_str()) {
        eprintln!("{line}");
    }
    std::process::exit(value.exit_code);
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
