//! CLI entry point for the LLP 1210.001 authoring-surface bake-off harness.
//!
//! Usage:
//!   `authoring-bakeoff --mode verify`    (runs all 12 tasks + deterministic CIs + D3 verdict)
//!   `authoring-bakeoff --mode schedule`  (emits randomized 120-trial/arm schedule JSON)
//!   `authoring-bakeoff --mode live --frontier-model <id> --fast-model <id>`

use authoring_bakeoff::runner::{
    build_schedule, check_live_api_credentials, run_deterministic_verification,
};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = flag_value(&args, "--mode").unwrap_or("verify");
    match mode {
        "verify" => {
            let report = run_deterministic_verification(&[]);
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            let all_green = report.plan_ir_identical_count == 12
                && report.contract_all_pass_count == 12
                && report.tsx_all_pass_count == 12;
            if all_green {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        "schedule" => {
            let frontier = flag_value(&args, "--frontier-model").unwrap_or("frontier-fixed-v1");
            let fast = flag_value(&args, "--fast-model").unwrap_or("fast-fixed-v1");
            let schedule = build_schedule(frontier, fast);
            println!("{}", serde_json::to_string_pretty(&schedule).unwrap());
            ExitCode::SUCCESS
        }
        "live" => {
            let frontier = flag_value(&args, "--frontier-model").unwrap_or("frontier-fixed-v1");
            let fast = flag_value(&args, "--fast-model").unwrap_or("fast-fixed-v1");
            match check_live_api_credentials() {
                Ok((endpoint, _)) => {
                    let schedule = build_schedule(frontier, fast);
                    eprintln!(
                        "Configured live endpoint `{endpoint}` with {} paired trials ({frontier}, {fast}); dispatch driver ready.",
                        schedule.len()
                    );
                    ExitCode::SUCCESS
                }
                Err(msg) => {
                    eprintln!("refused [bakeoff-offline]: {msg}");
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            eprintln!("unknown --mode `{other}` (expected `verify`, `schedule`, or `live`)");
            ExitCode::FAILURE
        }
    }
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].as_str())
}
