//! What verification and the VM's walks are bounded by (LLP 1189).
//!
//! Verifying a body of `n` instructions and `r` registers with `p`
//! suspension points and `h` handlers takes at most `liveness::STEPS` steps
//! of liveness an analysis and one instruction's more, holds `n * ceil(r /
//! 64)` words of it only while those are at most 2^18, and lists at most
//! `p * r` registers for its points while it holds them and none past that:
//! never more than 2^24. A walk along a delegation chain reports each step,
//! pays for it first and checks fuel every `work::BATCH` steps.
use super::*;
#[path = "../tests/support/limit_bodies.rs"]
mod limit_bodies;
use limit_bodies::{chained, suspending};

#[cfg(debug_assertions)]
struct Local;
#[cfg(debug_assertions)]
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}

/// The steps of liveness verifying `bytes` took and the registers its
/// points list.
fn verified(bytes: &[u8]) -> (u64, usize) {
    let program = Realm::verify_bytecode(bytes).unwrap();
    let body = &program.0.functions[0];
    (
        body.work,
        body.resume.iter().map(verify::ResumePoint::held).sum(),
    )
}

#[test]
fn points_list_a_bounded_number_of_registers() {
    for (registers, points) in [(64, 1_000), (4_096, 60), (40_000, 1_024), (65_535, 640)] {
        let words = (registers as u64).div_ceil(64) * (points as u64 + 1);
        let (_, listed) = verified(&suspending(registers, points));
        let bound = if words <= 1 << 18 {
            points as usize * registers as usize
        } else {
            0
        };
        println!("registers {registers} points {points}: {listed} listed, bound {bound}");
        assert!(
            listed <= bound,
            "{registers} registers and {points} points list {listed}"
        );
    }
}

#[test]
fn liveness_stops_at_its_step_bound() {
    for (jumps, handlers) in [(64, 0), (16_384, 0), (8_192, 4_096)] {
        let (steps, _) = verified(&chained(jumps, handlers));
        let instruction = 2 * (handlers as u64 + 2);
        println!("jumps {jumps} handlers {handlers}: {steps} steps");
        assert!(
            steps <= liveness::STEPS + instruction,
            "{jumps} jumps and {handlers} handlers take {steps} steps"
        );
    }
}

/// A chain of `depth` generators, each delegating to the next, parked at
/// the innermost one's first yield: what the next `next` reports.
#[cfg(debug_assertions)]
fn resumed(depth: usize) -> (work::Reading, u64) {
    let source = format!(
        "function* leaf() {{ yield 1; yield 2; yield 3; }}\nfunction* wrap(g) {{ yield* g; }}\nlet g = leaf();\nfor (let i = 0; i < {depth}; i++) g = wrap(g);\nexport function start() {{ return String(g.next().value); }}\nexport function step() {{ return String(g.next().value); }}"
    );
    let module =
        exact_js_syntax::parse(&source, exact_js_syntax::Mode::Module, &Default::default())
            .unwrap();
    let bytes = exact_js_compile::compile_artifact(&module)
        .unwrap()
        .encode();
    let mut realm = Realm::new(Limits::default(), SessionInputs::default());
    realm.load(Realm::verify_bytecode(&bytes).unwrap()).unwrap();
    let call = |realm: &mut Realm, export: &str| match realm.start_call(
        export,
        &[],
        &[],
        &Shape::String,
        &mut Local,
    ) {
        CallOutcome::Settled(Ok(v)) => v.text().to_owned(),
        other => panic!("{other:?}"),
    };
    assert_eq!(call(&mut realm, "start"), "1");
    let start = realm.state.fuel;
    realm.work_reading.set(Some(work::Reading {
        start,
        ..Default::default()
    }));
    assert_eq!(call(&mut realm, "step"), "2");
    (realm.work_reading.get().unwrap(), realm.state.fuel - start)
}

#[cfg(debug_assertions)]
#[test]
fn a_parked_chain_is_walked_in_paid_batches() {
    const DEPTH: usize = 5_000;
    let (deep, deep_fuel) = resumed(DEPTH);
    let (_, flat_fuel) = resumed(1);
    println!("depth {DEPTH}: {deep:?}, fuel {deep_fuel}; depth 1: fuel {flat_fuel}");
    // Resuming walks the chain to its innermost generator, and its yield
    // parks every generator of it.
    assert!(deep.done >= 2 * DEPTH as u64, "{deep:?}");
    assert!(deep.batch <= work::BATCH, "{deep:?}");
    assert_eq!(deep.unpaid, 0, "{deep:?}");
    assert!(deep_fuel - flat_fuel >= (2 * (DEPTH as u64 - 1)).div_ceil(4));
}

/// A completion resumes the generator that delegated, and an error reads
/// its delegating generators, from the realm's list of suspended generators
/// in a step each. Seeded to walk the chain from its outermost generator
/// instead, a recursion 600 deep gives the same stack and pays a unit for
/// every four generators above each completion.
#[cfg(debug_assertions)]
#[test]
fn a_completion_finds_its_delegator_without_walking_the_chain() {
    const DEPTH: u64 = 600;
    let run = |walked: bool| {
        let source = format!(
            "function* f(n) {{ return n ? yield* f(n - 1) : new Error('e').stack; }}\nexport function main() {{ return f({DEPTH}).next().value; }}"
        );
        let module =
            exact_js_syntax::parse(&source, exact_js_syntax::Mode::Module, &Default::default())
                .unwrap();
        let bytes = exact_js_compile::compile_artifact(&module)
            .unwrap()
            .encode();
        let mut realm = Realm::new(Limits::default(), SessionInputs::default());
        if walked {
            realm.seed(counts::Seed::DelegatorWalked);
        }
        realm.load(Realm::verify_bytecode(&bytes).unwrap()).unwrap();
        let answer = match realm.start_call("main", &[], &[], &Shape::String, &mut Local) {
            CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
            other => panic!("{other:?}"),
        };
        (answer, realm.fuel_spent())
    };
    let (listed, walked) = (run(false), run(true));
    assert_eq!(listed.0, walked.0);
    assert_eq!(listed.0.lines().count(), 33, "{}", listed.0);
    assert!(
        walked.1 >= listed.1 + DEPTH * DEPTH / 10,
        "listed {}, walked {}",
        listed.1,
        walked.1
    );
}
