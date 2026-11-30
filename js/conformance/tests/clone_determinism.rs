//! Determinism of `structuredClone` (LLP 1189 §6.1): a generated family of
//! clone programs gives one answer, fuel, charge and image however the realm
//! that runs it was made, at every fuel budget and heap limit, and under a
//! collection at every reservation.
#![forbid(unsafe_code)]
use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_structured_clone::{price, StructuredClone};
use exact_js_syntax::{parse, Mode};
use exact_js_vm::{verify_with_units, Realm, VerifiedBytecode};
use exact_js_vm_api::{CallOutcome, EncodedSnapshot, Failure, JsRealm, Limits, Shape, Value};
use sha2::{Digest, Sha256};

mod support {
    pub mod clone_programs;
}
use support::clone_programs::program;

const PROGRAMS: u64 = 48;

fn code(source: &str) -> VerifiedBytecode {
    let module = parse(source, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&module).unwrap();
    verify_with_units(&artifact.encode(), artifact.required_units).unwrap()
}

fn fresh(limits: Limits) -> Realm {
    Realm::with_builtins(limits, Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(&BigInts)
        .with_regexp(&exact_js_regexp::REGEXP_WITH_PROPERTIES)
        .with_structured_clone(&StructuredClone)
}

fn loaded(source: &str, limits: Limits) -> Realm {
    let mut realm = fresh(limits);
    realm.load(code(source)).unwrap();
    realm
}

/// What `export` answers, spends and leaves in a realm.
fn reading_of(realm: &mut Realm, export: &str) -> (String, u64, usize) {
    let before = realm.fuel_spent();
    let answer = call(realm, export);
    (answer, realm.fuel_spent() - before, realm.charged_bytes())
}

fn restored(image: &EncodedSnapshot, limits: Limits) -> Result<Realm, String> {
    Realm::from_checkpoint_with_providers(image, limits, fresh(limits).providers())
        .map_err(|refusal| format!("{refusal:?}"))
}

/// What a call answered, as text; a limit is named by its kind.
fn call(realm: &mut Realm, export: &str) -> String {
    match realm.start_call(export, &[], &[], &Shape::String, &mut LocalHost) {
        CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
        CallOutcome::Settled(Err(Failure::Limit(kind))) => format!("limit {kind:?}"),
        other => format!("{other:?}"),
    }
}

/// Runs `setup`, which builds the source; whether it completed.
fn setup(realm: &mut Realm) -> bool {
    realm.start_call("setup", &[], &[], &Shape::Unit, &mut LocalHost)
        == CallOutcome::Settled(Ok(Value::Unit))
}

/// The answer of `main`, the fuel it spent and the charge it left.
fn reading(realm: &mut Realm) -> (String, u64, usize) {
    let before = realm.fuel_spent();
    let answer = call(realm, "main");
    (answer, realm.fuel_spent() - before, realm.charged_bytes())
}

fn image(realm: &Realm) -> EncodedSnapshot {
    Realm::encode_snapshot(&realm.snapshot().unwrap())
}

/// The image after `setup`, and what `main` then `check` give a realm
/// restored from it.
fn baseline(source: &str) -> (EncodedSnapshot, (String, u64, usize), String) {
    let mut realm = loaded(source, Limits::default());
    assert!(setup(&mut realm), "{source}");
    let start = image(&realm);
    let mut realm = restored(&start, Limits::default()).unwrap();
    let main = reading(&mut realm);
    let check = call(&mut realm, "check");
    (start, main, check)
}

/// Every program, live, restored and forked; a digest of the answers.
fn family_digest() -> String {
    let mut digest = Sha256::new();
    let (mut cloned, mut threw, mut transferred) = (0, 0, 0);
    for seed in 0..PROGRAMS {
        let source = program(seed);
        let mut live = loaded(&source, Limits::default());
        assert!(setup(&mut live), "{source}");
        let start = image(&live);
        let snapshot = live.snapshot().unwrap();
        let main = reading(&mut live);
        let check = call(&mut live, "check");
        assert!(check.contains(" | #0Object("), "program {seed}: {check}");
        match main.0.as_str() {
            "cloned" => cloned += 1,
            "threw DataCloneError" => threw += 1,
            other => panic!("program {seed} answered {other}: {source}"),
        }
        transferred += usize::from(source.contains("options = { transfer"));
        let after = image(&live);

        // The realm restored from the image taken before the clone, and the
        // fork of that turn boundary, answer, spend and charge as the live
        // realm does, and leave the same image.
        let mut again = restored(&start, Limits::default()).unwrap();
        assert_eq!(reading(&mut again), main, "restored, program {seed}");
        assert_eq!(call(&mut again, "check"), check, "restored, program {seed}");
        assert_eq!(image(&again).digest, after.digest, "image, program {seed}");
        let mut fork = Realm::fork(&snapshot).unwrap();
        assert_eq!(reading(&mut fork), main, "fork, program {seed}");
        assert_eq!(call(&mut fork, "check"), check, "fork, program {seed}");
        assert_eq!(
            image(&fork).digest,
            after.digest,
            "fork image, program {seed}"
        );

        // An image taken after the clone restores it.
        let mut later = restored(&after, Limits::default()).unwrap();
        assert_eq!(call(&mut later, "check"), check, "after, program {seed}");

        digest.update(main.0.as_bytes());
        digest.update(check.as_bytes());
    }
    assert!(
        cloned >= 20 && threw >= 8 && transferred >= 8,
        "{cloned} {threw} {transferred}"
    );
    format!("{:x}", digest.finalize())
}

#[test]
fn generated_clones_answer_spend_and_charge_alike_live_restored_and_forked() {
    family_digest();
}

/// A digest of what every twelfth program answers and leaves, run live.
#[cfg(debug_assertions)]
fn stressed_digest() -> String {
    let mut digest = Sha256::new();
    for seed in (0..PROGRAMS).step_by(12) {
        let mut live = loaded(&program(seed), Limits::default());
        assert!(setup(&mut live), "program {seed}");
        digest.update(call(&mut live, "main").as_bytes());
        digest.update(call(&mut live, "check").as_bytes());
    }
    format!("{:x}", digest.finalize())
}

/// Every twelfth program, in a process that collects at every reservation,
/// answers and leaves what it does in this one.
#[test]
#[cfg(debug_assertions)]
fn generated_clones_answer_alike_under_a_collection_at_every_reservation() {
    const NAME: &str = "generated_clones_answer_alike_under_a_collection_at_every_reservation";
    if let Some(expected) = std::env::var_os("EXACT_CLONE_FAMILY") {
        assert_eq!(expected.to_str(), Some(stressed_digest().as_str()));
        return;
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME])
        .env("EXACT_JS_GC_STRESS", "1")
        .env("EXACT_CLONE_FAMILY", stressed_digest())
        .status()
        .unwrap();
    assert!(status.success());
}

/// At every fuel budget from the cost of building the source to one past
/// the cost of building and cloning it, the clone either stops at the fuel
/// limit, retiring the realm, or gives the full answer at the full price:
/// alike in a realm loaded under that budget, in one restored from its image
/// and in a fork of it. A checkpoint refuses a smaller budget than it
/// recorded, so each budget has its own realm from the load on.
#[test]
fn generated_clones_stop_alike_at_every_fuel_budget() {
    println!("{} fuel budgets", fuel_cuts(12));
}

/// The same over every program, which is minutes of work unoptimized.
#[test]
#[ignore = "every program: run by name, optimized"]
fn generated_clones_stop_alike_at_every_fuel_budget_of_every_program() {
    println!("{} fuel budgets", fuel_cuts(1));
}

/// The budgets tried over every `step`th program.
fn fuel_cuts(step: usize) -> usize {
    let mut cuts = 0;
    for seed in (0..PROGRAMS).step_by(step) {
        let source = program(seed);
        let code = code(&source);
        let under = |call_fuel: u64| {
            let mut realm = fresh(Limits {
                call_fuel,
                ..Limits::default()
            });
            realm.load(code.clone()).map(|()| realm)
        };
        let built = reading_of(&mut under(1 << 24).unwrap(), "build").1;
        let whole = reading_of(&mut under(1 << 24).unwrap(), "both");
        assert!(whole.1 > built, "program {seed}");
        for budget in built..=whole.1 + 1 {
            let mut realm = under(budget).unwrap();
            let start = image(&realm);
            let limits = Limits {
                call_fuel: budget,
                ..Limits::default()
            };
            let mut again = restored(&start, limits).unwrap();
            let mut fork = Realm::fork(&realm.snapshot().unwrap()).unwrap();
            let got = reading_of(&mut realm, "both");
            assert_eq!(
                reading_of(&mut again, "both"),
                got,
                "restored, program {seed} at {budget}"
            );
            assert_eq!(
                reading_of(&mut fork, "both"),
                got,
                "fork, program {seed} at {budget}"
            );
            if budget < whole.1 {
                assert_eq!(got.0, "limit Fuel", "program {seed} at {budget}");
                assert!(realm.is_retired() && again.is_retired() && got.1 <= budget);
            } else {
                assert_eq!(got, whole, "program {seed} at {budget}");
            }
            cuts += 1;
        }
    }
    cuts
}

type Reading = (String, u64, usize);

/// A realm's reading of `main` and whether the call left it retired.
fn ended(realm: &mut Realm) -> (Reading, bool) {
    let got = reading(realm);
    (got, realm.is_retired())
}

/// What the instrument holds of a realm's reading at a heap limit and of
/// its copy's, a realm restored from its image or forked from its turn
/// boundary: the charge is within the limit; the answer is the full one, or
/// the heap limit with the realm retired; and the copy was made and read
/// the same, retirement included. The first that does not hold is named.
fn held(
    heap_bytes: usize,
    answer: &str,
    first: &(Reading, bool),
    copy: &Result<(Reading, bool), String>,
) -> Result<(), String> {
    let (got, retired) = first;
    if got.2 > heap_bytes {
        return Err(format!("charged {} past the limit", got.2));
    }
    match (got.0.as_str(), *retired) {
        ("limit Heap", true) => {}
        ("limit Heap", false) => return Err("refused at the limit and is not retired".into()),
        (full, false) if full == answer => {}
        _ => return Err(format!("answered {got:?}, retired {retired}")),
    }
    match copy {
        Err(why) => Err(format!("its copy was not made: {why}")),
        Ok(copy) if copy != first => Err(format!("{first:?}, and its copy {copy:?}")),
        Ok(_) => Ok(()),
    }
}

/// A fork of `realm` at its turn boundary and what `main` does in it.
fn forked(realm: &Realm) -> Result<(Reading, bool), String> {
    let snapshot = realm.snapshot().map_err(|why| format!("{why:?}"))?;
    let mut fork = Realm::fork(&snapshot).map_err(|why| format!("{why:?}"))?;
    Ok(ended(&mut fork))
}

/// What a clone does at a heap limit: its answer, the fuel it spent and the
/// charge it left in a realm restored at that limit from the image taken
/// under no limit, which a fork of that realm repeats. A realm that built
/// the source live under the limit, the realm restored from its image and
/// its fork agree in turn. A restore the limit refuses and a source the
/// limit does not hold leave nothing to read; a fork that fails is a
/// failure.
fn at_heap_limit(
    code: &VerifiedBytecode,
    start: &EncodedSnapshot,
    heap_bytes: usize,
    answer: &str,
) -> Reading {
    let limits = Limits {
        heap_bytes,
        ..Limits::default()
    };
    let hold = |name: &str, first: &(Reading, bool), copy: Result<(Reading, bool), String>| {
        if let Err(why) = held(heap_bytes, answer, first, &copy) {
            panic!("{name} at {heap_bytes}: {why}");
        }
    };
    let mut live = fresh(limits);
    if live.load(code.clone()).is_ok() && setup(&mut live) {
        let (taken, fork) = (image(&live), forked(&live));
        let first = ended(&mut live);
        hold("live and forked", &first, fork);
        let again = restored(&taken, limits).map(|mut realm| ended(&mut realm));
        hold("live and restored", &first, again);
    }
    let Ok(mut realm) = restored(start, limits) else {
        return ("restore refused".into(), 0, 0);
    };
    let fork = forked(&realm);
    let first = ended(&mut realm);
    hold("restored and forked", &first, fork);
    first.0
}

/// The seeds of the instrument: a reading that holds, and each way it is
/// refused. A copy that was not made, a copy that reads differently or ends
/// differently, a refusal that left its realm running, an answer that left
/// it retired, a charge past the limit and another answer are each named.
#[test]
fn seeded_the_heap_limit_instrument_refuses_what_does_not_agree() {
    let reading = |answer: &str, fuel: u64, charge: usize| (answer.to_owned(), fuel, charge);
    let full = (reading("cloned", 40, 900), false);
    let stopped = (reading("limit Heap", 12, 700), true);
    for first in [&full, &stopped] {
        assert_eq!(held(1000, "cloned", first, &Ok(first.clone())), Ok(()));
        let unmade = held(1000, "cloned", first, &Err("no fork".into()));
        assert!(unmade.unwrap_err().contains("not made"));
        for copy in [
            (reading(&first.0 .0, first.0 .1 + 1, first.0 .2), first.1),
            (reading(&first.0 .0, first.0 .1, first.0 .2 - 16), first.1),
            (first.0.clone(), !first.1),
            if first.1 {
                full.clone()
            } else {
                stopped.clone()
            },
        ] {
            assert!(held(1000, "cloned", first, &Ok(copy)).is_err());
        }
        assert!(held(first.0 .2 - 1, "cloned", first, &Ok(first.clone()))
            .unwrap_err()
            .contains("past the limit"));
    }
    let running = (stopped.0.clone(), false);
    assert!(held(1000, "cloned", &running, &Ok(running.clone()))
        .unwrap_err()
        .contains("not retired"));
    let retired = (full.0.clone(), true);
    assert!(held(1000, "cloned", &retired, &Ok(retired.clone())).is_err());
    assert!(held(1000, "threw DataCloneError", &full, &Ok(full.clone())).is_err());
}

/// Bisection between two limits that answer differently finds a limit where
/// the answer changes.
fn spans(
    probe: &mut dyn FnMut(usize) -> Reading,
    low: (usize, Reading),
    high: (usize, Reading),
    found: &mut Vec<(usize, Reading)>,
) {
    if low.1 .0 == high.1 .0 || high.0 - low.0 <= 1 {
        return;
    }
    let middle = low.0 + (high.0 - low.0) / 2;
    let at = (middle, probe(middle));
    spans(probe, low, at.clone(), found);
    found.push(at.clone());
    spans(probe, at, high, found);
}

/// At heap limits from the charge the source leaves to past the charge a
/// clone leaves, the clone either refuses at the heap limit, retiring the
/// realm with its charge within the limit, or gives the full answer. The
/// limits are a grid of 16 and each limit bisection tries between two that
/// answer differently, over generated programs whose clone asks for a page.
/// Admission is not monotone in the limit, since a collection falls at a
/// different reservation under each: every limit is judged by its own run.
#[test]
fn generated_clones_refuse_alike_at_every_heap_limit() {
    let (mut tried, mut refused) = (0, 0);
    for seed in [1, 17, 26, 38, 41, 44] {
        let source = program(seed);
        let code = code(&source);
        let (start, main, _) = baseline(&source);
        let floor = restored(&start, Limits::default()).unwrap().charged_bytes();
        let ceiling = main.2 + (64 << 10);
        let mut probe = |limit: usize| at_heap_limit(&code, &start, limit, &main.0);
        let mut found = Vec::new();
        let grid: Vec<usize> = (0..=16)
            .map(|i| floor + (ceiling - floor) * i / 16)
            .collect();
        let mut last: Option<(usize, Reading)> = None;
        for limit in grid {
            let at = (limit, probe(limit));
            if let Some(last) = last {
                spans(&mut probe, last, at.clone(), &mut found);
            }
            found.push(at.clone());
            last = Some(at);
        }
        assert_eq!(
            found.last().unwrap().1 .0,
            main.0,
            "program {seed} at its ceiling"
        );
        refused += found
            .iter()
            .filter(|(_, got)| got.0 == "limit Heap")
            .count();
        tried += found.len();
    }
    assert!(refused > 30, "{refused} refusals");
    println!("{tried} heap limits, {refused} refused");
}

fn spent_at_limit(body: &str, heap_bytes: usize) -> (String, u64) {
    let source = format!(
        "let source; export function setup() {{ {body} }}
         export function main() {{ structuredClone(source); return 'cloned'; }}"
    );
    let mut realm = loaded(&source, Limits::default());
    assert!(setup(&mut realm));
    let start = image(&realm);
    let floor = realm.charged_bytes();
    let limits = Limits {
        heap_bytes: floor + heap_bytes,
        ..Limits::default()
    };
    let mut realm = restored(&start, limits).unwrap();
    let got = reading(&mut realm);
    (got.0, got.1)
}

/// The rule for getters: a value's clone is made where serialization meets
/// the value, so a clone the heap cannot hold refuses before any getter
/// after the value that does not fit. The seed moves the getter before the
/// value: it runs, and its fuel shows.
#[test]
fn seeded_a_clone_that_does_not_fit_refuses_before_the_getters_after_it() {
    const BURN: &str = "{ let n = 0; for (let i = 0; i < 20000; i++) n += i; return n; }";
    let room = 96 << 10;
    let first = format!("source = {{ big: new ArrayBuffer(1 << 20), get after() {BURN} }};");
    let (answer, fuel) = spent_at_limit(&first, room);
    assert_eq!(answer, "limit Heap");
    let seed = format!("source = {{ get before() {BURN}, big: new ArrayBuffer(1 << 20) }};");
    let (answer, seeded) = spent_at_limit(&seed, room);
    assert_eq!(answer, "limit Heap");
    // The copy's bytes are paid before its room is asked for; the getter's
    // loop is what the two orders differ by.
    assert!(
        fuel < (1 << 20) + 1_000,
        "the getter after the buffer ran: {fuel}"
    );
    assert!(
        seeded > fuel + 20_000,
        "the getter before the buffer did not run: {seeded}"
    );
    // With room for the copy both orders clone.
    assert_eq!(spent_at_limit(&first, 2 << 20).0, "cloned");
}

/// A transferred buffer's bytes move: the clone fits where a copy does not.
#[test]
fn seeded_a_transfer_reserves_no_room_for_the_bytes_it_moves() {
    let run = |options: &str| {
        let source = format!(
            "let source; export function setup() {{ source = new ArrayBuffer(1 << 20); }}
             export function main() {{ const c = structuredClone({{ b: source }}, {options}); return c.b.byteLength + ':' + source.byteLength; }}"
        );
        let mut realm = loaded(&source, Limits::default());
        assert!(setup(&mut realm));
        let start = image(&realm);
        let limits = Limits {
            heap_bytes: realm.charged_bytes() + (96 << 10),
            ..Limits::default()
        };
        reading(&mut restored(&start, limits).unwrap()).0
    };
    assert_eq!(run("{ transfer: [source] }"), "1048576:0");
    assert_eq!(run("undefined"), "limit Heap");
}

fn fuel_of(build: &str, clone: &str) -> u64 {
    let source = format!(
        "let source; export function setup() {{ {build} }}
         export function main() {{ {clone}; return 'cloned'; }}"
    );
    let mut realm = loaded(&source, Limits::default());
    assert!(setup(&mut realm));
    let got = reading(&mut realm);
    assert_eq!(got.0, "cloned", "{source}");
    got.1
}

/// The stated prices: a byte of buffer copied costs `price::BYTE`, a
/// transferred buffer costs the same at any size, and a value met again
/// costs its visit and its property and no record.
#[test]
fn seeded_fuel_is_the_stated_function_of_what_a_clone_visits_and_copies() {
    let buffer = |n: usize| {
        fuel_of(
            &format!("source = new ArrayBuffer({n});"),
            "structuredClone(source)",
        )
    };
    let base = buffer(0);
    for n in [1usize, 512, 4096] {
        assert_eq!(buffer(n) - base, (n * price::BYTE) as u64, "{n} bytes");
    }
    let moved = |n: usize| {
        fuel_of(
            &format!("source = new ArrayBuffer({n});"),
            "structuredClone(source, { transfer: [source] })",
        )
    };
    assert_eq!(moved(1), moved(100_000));
    assert!(moved(100_000) < buffer(100_000));
    // Each further reference to one object costs the value asked for and the
    // property that holds it, and what the lookup and the definition charge
    // on their own account.
    let references = |n: usize| {
        let fields: Vec<String> = (0..n).map(|i| format!("k{i}: o")).collect();
        fuel_of(
            &format!("const o = {{}}; source = {{ {} }};", fields.join(", ")),
            "structuredClone(source)",
        )
    };
    let floor = (price::VALUE + price::PROPERTY) as u64;
    for n in 2..8 {
        let step = references(n + 1) - references(n);
        assert!(step >= floor, "{n} references: {step}");
    }
    // The seed: a distinct object in place of each reference costs a record
    // more for each.
    let distinct = fuel_of(
        "source = { k0: {}, k1: {}, k2: {} };",
        "structuredClone(source)",
    );
    assert!(distinct - references(3) >= 2 * price::RECORD as u64);
}
