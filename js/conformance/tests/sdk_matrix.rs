#![forbid(unsafe_code)]
#[path = "support/replay.rs"]
mod replay;
#[path = "sdk/runner.rs"]
mod runner;

use std::{fs, path::PathBuf};

#[test]
#[ignore = "Requires the pinned Rolldown bundles from js/conformance/matrix.toml"]
fn pinned_sdk_operations() {
    let bundles = PathBuf::from(
        std::env::var_os("S2_BUNDLES").expect("set S2_BUNDLES to the bundle output directory"),
    );
    let previous = runner::Schedule::Eleven;
    runner::check(
        &runner::ledger(&bundles, previous),
        include_str!("sdk/ledger-11.tsv"),
    )
    .expect("schedule 11 matrix ledger");
    let rows = replay::lines(
        |name| fs::read_to_string(bundles.join(format!("{name}.mjs"))).unwrap(),
        previous,
    );
    runner::check(&rows, include_str!("../examples/sdk-replay-11.tsv"))
        .expect("schedule 11 replay");
    let ledger = runner::ledger(&bundles, runner::Schedule::Current);
    print!("{ledger}");
    if let Some(path) = std::env::var_os("EXACT_JS_WRITE_SDK_LEDGER") {
        fs::write(path, ledger).unwrap();
    } else {
        runner::check(&ledger, include_str!("sdk/ledger.tsv")).unwrap();
    }
}

#[test]
fn seeded_sdk_measurement_refuses_a_wrong_answer_or_host_call() {
    runner::seeded();
}

#[test]
fn platform_units_send_what_the_reference_engine_sent() {
    runner::platform_cases::recorded_cases();
}

#[test]
fn crypto_bytes_match_the_pinned_session_seed() {
    runner::platform_cases::pinned_random_bytes();
}

#[test]
fn platform_units_refuse_what_they_do_not_offer_by_name() {
    runner::platform_cases::named_refusals();
}

#[test]
#[ignore = "The fuel sweep row runs it in release, at four sizes up to 4,096 items."]
fn every_operation_in_platform_units_charges_work() {
    runner::platform_cases::platform_work();
}

#[test]
fn an_adapter_that_changes_what_it_forwards_is_refused() {
    runner::platform_cases::adapter_seeds();
}

#[test]
fn platform_units_answer_as_the_reference_engine_or_refuse_by_name() {
    use exact_js_vm_api::BuiltinUnit;
    let mut differing = vec![];
    for (unit, text, bit) in [
        (
            "url",
            include_str!("../traces/reference-url.json"),
            BuiltinUnit::Url,
        ),
        (
            "utf8",
            include_str!("../traces/reference-utf8.json"),
            BuiltinUnit::TextEncoding,
        ),
        (
            "headers",
            include_str!("../traces/reference-headers.json"),
            BuiltinUnit::Fetch,
        ),
        (
            "response",
            include_str!("../traces/reference-response.json"),
            BuiltinUnit::Fetch,
        ),
    ] {
        let compared = runner::platform_cases::compare_with_reference(unit, text, bit);
        println!(
            "{unit}\t{} cases\t{} equal\t{} refused by name\t{} differing",
            compared.cases,
            compared.equal,
            compared.refused,
            compared.differing.len()
        );
        assert_eq!(
            compared.cases,
            compared.equal + compared.refused + compared.differing.len()
        );
        differing.extend(compared.differing);
    }
    assert!(differing.is_empty(), "{}", differing.join("\n"));
}

#[test]
fn timers_fire_in_the_reference_engine_order() {
    assert_eq!(runner::platform_cases::timer_order(), 12);
}
