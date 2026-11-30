//! Counted laws of the compiled package workloads (LLP 1189 §12.4 and
//! §12.5, stages C1 and C3): instructions a J4 record and a J5 step, at 1,000
//! and 8,000 records or steps, each refusing the compiler seeds that copy
//! operands, check every binding (the update seed is the loop law's), keep
//! every captured binding in a cell, and call the function, field and
//! literal helpers, each asserting the answer. They read the bodies `run.sh` prepares under
//! `target/js-reading/input` and are ignored without them.
use super::{call, reading::package_realm};
use exact_js_compile::{compile_artifact_seeded, Seeds};
use exact_js_syntax::Mode;
use exact_js_vm::verify_with_units;
use exact_js_vm_api::*;

/// (job, the text that sets its size, a record's or step's bound).
/// Before the compiler's temporaries stage a record took 1,535 and a step
/// 1,801; after it 954 and 1,281; from fuel schedule 8 a method call moves its
/// receiver into the window its callee begins at (the copy the VM made
/// before), so 968 and 1,312 are measured; with the forms of fuel schedule 10,
/// 809 and 1,121; with the register pass of fuel schedule 11, 577 and 784, with
/// its suspension points 577 and 809, and with its allocation forms 580 and
/// 756.
const JOBS: &[(&str, &str, u64)] = &[("j4", "length: 1e4", 585), ("j5", "i < 1e4", 760)];

fn body(job: &str) -> Option<String> {
    let dir = std::env::var("EXACT_JS_READING_DIR").unwrap_or("../../target/js-reading".into());
    std::fs::read_to_string(format!("{dir}/input/{job}.mjs")).ok()
}

/// Instructions a warm call executes per record or step at size `n`.
fn per_unit(job: &str, anchor: &str, n: u64, seeds: Seeds) -> f64 {
    let text = body(job).unwrap();
    assert_eq!(text.matches(anchor).count(), 1, "{job}: {anchor}");
    let sized = anchor.replace("1e4", &n.to_string());
    let source = text.replace(anchor, &sized);
    let module = exact_js_syntax::parse(&source, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact_seeded(&module, seeds).unwrap();
    let units = artifact.required_units;
    let code = verify_with_units(&artifact.encode(), units).unwrap();
    let mut realm = package_realm(units).with_throw_sites();
    realm.load(code).unwrap();
    call(&mut realm, "__init__", &[], &[], &Shape::Unit);
    let expected = if job == "j4" { n * (n - 1) / 2 } else { n };
    let main = |realm: &mut exact_js_vm::Realm| call(realm, "main", &[], &[], &Shape::Number);
    assert_eq!(
        main(&mut realm),
        Value::Number(expected as f64),
        "{job} {n}"
    );
    realm.reset_counts();
    assert_eq!(
        main(&mut realm),
        Value::Number(expected as f64),
        "{job} {n}"
    );
    let total: u64 = realm.counts().ops.iter().map(|c| c.get()).sum();
    total as f64 / n as f64
}

fn holds(seeds: Seeds) -> Vec<String> {
    let mut over = vec![];
    for &(job, anchor, bound) in JOBS {
        for n in [1_000, 8_000] {
            let reading = per_unit(job, anchor, n, seeds);
            eprintln!("  {job} {n}: {reading:.1} instructions each");
            if reading > bound as f64 {
                over.push(format!("{job} {n}: {reading:.1} over {bound}"));
            }
        }
    }
    over
}

#[test]
#[ignore = "reads the bodies run.sh prepares"]
fn seeded_a_record_and_a_step_execute_no_needless_instructions() {
    assert!(
        body("j4").is_some() && body("j5").is_some(),
        "prepare the reading's inputs"
    );
    let over = holds(Seeds::default());
    assert!(over.is_empty(), "{}", over.join("\n"));
    for (name, seeds) in [
        (
            "copy operands",
            Seeds {
                copy_operands: true,
                ..Default::default()
            },
        ),
        (
            "check bindings",
            Seeds {
                check_bindings: true,
                ..Default::default()
            },
        ),
        (
            "cells",
            Seeds {
                cells: true,
                ..Default::default()
            },
        ),
        (
            "function helper",
            Seeds {
                function_helper: true,
                ..Default::default()
            },
        ),
        (
            "field helper",
            Seeds {
                field_helper: true,
                ..Default::default()
            },
        ),
        (
            "literal helpers",
            Seeds {
                literal_helpers: true,
                ..Default::default()
            },
        ),
    ] {
        let over = holds(seeds);
        eprintln!("{name}: {over:?}");
        assert!(!over.is_empty(), "{name} passes");
    }
}
