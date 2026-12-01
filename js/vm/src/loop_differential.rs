//! The run loop against its general path (LLP 1189 §12.4, I1.9), over what
//! the loop answers or completes itself: computed reads, `in` and adds of
//! string and symbol keys on ordinary objects and instances, computed reads
//! and `in` on arrays, maps, sets and built-in functions, reads by a
//! receiver's kind, an absent named read, `instanceof`, string equality,
//! `typeof`, ToInt32, each fused sequence, and the forms of fuel schedule 11.
//!
//! A case is a short sequence of calls of one module. It runs on the loop as
//! built and on its general path in the same build (`Realm::general_loop`,
//! with every remembered answer refused: one instruction a run, no fused
//! word, no string step and no remembered read or add). The reference shares
//! no implementation with what it checks: it tests and stores a computed key
//! by the general property path, not by the keyed helpers the loop's misses
//! take, and names a type, takes ToInt32 and prices a comparison by its own
//! code (`reference`). Each case runs in a fresh realm and
//! in one warmed by an earlier call, on an ordinary object and on a host
//! record whose fields are unread, with the lifetime fuel counter at zero,
//! mid-range and its maximum, and with a snapshot, a restore or a fork
//! between two calls. Each call runs whole, then at every fuel budget up to
//! one past its cost, then at every heap limit from zero upward: one run
//! for each span of limits within which every reservation answers alike,
//! and, while the call collects, one for each limit that moves the
//! collector's mark reserve. Both must give
//! the same answer or refusal, budget spent, lifetime counter, charge,
//! retirement and image, and at a limit the same frames and registers as
//! they stood before retirement cleared them.
//!
//! A build without debug assertions seeds nothing. Its reference is the
//! general path as that build has it, one word a run: the loop's plain and
//! fused words complete and remembered answers stand, and no string step,
//! constant, read or computed key is answered in the loop. That build
//! compiles the loop's text in `dispatch`, not as a function (`run_loop!`),
//! and must compute the readings pinned here, as the build with debug
//! assertions must (`both_builds_compute_the_pinned_readings`).
//!
//! The ordinary pass runs `SAMPLE` generated cases and one case for each
//! finding the check was written against; the hourly pass
//! (`EXACT_JS_LOOP_DIFFERENTIAL=<cases>`, `--ignored`) runs more.
use super::*;
use exact_js_syntax::{Mode, Options};
use exact_js_vm_api::{
    CallOutcome, Host, HostArg, HostValue, JsRealm, Limits, RequestId, SessionInputs, Shape, Value,
};

/// The general path's own implementations of what the run loop now
/// shares with it, as they stood before: the reference runs these, so a
/// fault in a shared helper shows as a difference.
#[cfg(debug_assertions)]
pub(super) mod reference {
    use crate::{HandleKind as K, Realm, V};
    use exact_js_vm_api::bytecode::Op;

    pub(crate) fn type_name(r: &Realm, v: V) -> &'static str {
        if v.native().is_some() || v.typed_id().is_some() {
            "function"
        } else if v.as_bool().is_some() {
            "boolean"
        } else if v.as_number().is_some() {
            "number"
        } else if v == V::UNDEFINED {
            "undefined"
        } else {
            match v.reference() {
                Some((K::String, _)) => "string",
                Some((K::BigInt, _)) => "bigint",
                Some((K::Proxy, _)) if r.proxy_flags(v) & 1 != 0 => "function",
                Some((K::Closure | K::Class | K::NativeFn | K::BuiltinFn | K::BoundFn, _)) => {
                    "function"
                }
                Some((K::Symbol, _)) => "symbol",
                _ => "object",
            }
        }
    }

    pub(crate) fn bitwise(op: Op, x: f64, y: f64) -> V {
        let word = |v: f64| (v.trunc() % 4294967296.) as i64 as i32;
        let (i, j) = (word(x), word(y));
        match op {
            Op::BitAnd => V::int(i & j),
            Op::BitOr => V::int(i | j),
            Op::BitXor => V::int(i ^ j),
            Op::Shl => V::int(i << (j & 31)),
            Op::Shr => V::int(i >> (j & 31)),
            _ => V::number(((i as u32) >> (j & 31)) as f64),
        }
    }
}

struct Quiet;
impl Host for Quiet {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        unreachable!()
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        unreachable!()
    }
}

#[path = "loop_cases.rs"]
mod cases;
use cases::*;

/// What a call leaves: the answer or refusal, the budget it spent, the
/// lifetime counter, the charge, retirement, the frames and registers at a
/// limit, and the image of a realm that is not retired.
#[derive(Debug, PartialEq)]
struct Reading {
    answer: String,
    spent: u64,
    counter: u64,
    charge: usize,
    retired: bool,
    cut: Option<(Vec<(u32, u32)>, Vec<u64>)>,
    image: Option<[u8; 32]>,
}

/// What one call of a case asked of the heap: the charge it started at,
/// each charge a reservation asked for (again after its collection), the
/// collections it ran and whether any filled its mark stack.
struct Charges {
    before: usize,
    asked: Vec<usize>,
    collections: (u32, bool),
}

/// A budget or heap limit for one call of a case.
#[derive(Clone, Copy, Debug)]
enum Limit {
    Fuel(u64),
    Heap(usize),
}

/// The compiled module, and the assembled one: `main` makes an object of
/// layout `["x"]`, then answers `"x" in` it (statement 0), reads the
/// absent name `"missing"` of it at one site (statement 2) or reads `"x"`
/// of it (any other) as a number, with no initializer to make a prototype.
fn compiled() -> [VerifiedBytecode; 2] {
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Function, Op::*};
    let m = exact_js_syntax::parse(SOURCE, Mode::Module, &Options::default()).unwrap();
    let wire = exact_js_compile::compile_artifact(&m).unwrap().encode();
    // Branch targets are byte offsets, known once the code is laid out.
    let assemble = |read: u32, absent: u32, end: u32| {
        let mut main = Function::new("main", 9);
        main.sites = 1;
        let mut at = vec![];
        for (op, args) in [
            (NewObject, &[4, 1][..]),
            (LoadConst, &[5, 0]),
            (LoadInt, &[6, 0]),
            (StrictEq, &[8, 0, 6]),
            (JumpIfFalse, &[8, read]),
            (HasProperty, &[6, 5, 4]),
            (Jump, &[end]),
            (LoadInt, &[6, 2]),
            (StrictEq, &[8, 0, 6]),
            (JumpIfTrue, &[8, absent]),
            (GetElem, &[6, 4, 5]),
            (Jump, &[end]),
            (GetProp, &[6, 4, 1, 0]),
            (ToNumber, &[6, 6]),
            (Return, &[6]),
        ] {
            at.push(main.emit(op, args));
        }
        (main, at)
    };
    let (_, at) = assemble(0, 0, 0);
    let (main, _) = assemble(at[7], at[12], at[13]);
    let mut artifact = BytecodeArtifact::new(vec![main]);
    artifact.constants.push(Constant::String(b"x".to_vec()));
    artifact
        .constants
        .push(Constant::String(b"missing".to_vec()));
    artifact.shapes.push(vec![0]);
    [
        Realm::verify_bytecode(&wire).unwrap(),
        Realm::verify_bytecode(&artifact.encode()).unwrap(),
    ]
}

fn reference(r: &mut Realm) {
    #[cfg(debug_assertions)]
    r.refuse_remembered();
    r.general_loop = true;
}

/// Makes `r` one side of a case: the reference, or the loop as built,
/// seeded with `seed`.
fn side(r: &mut Realm, general: bool, seed: u8) {
    if general {
        reference(r);
    } else {
        r.loop_seed = seed;
    }
}

fn realm(code: &VerifiedBytecode, general: bool, counter: u64, seed: u8) -> Realm {
    let mut r = Realm::new(Limits::default(), SessionInputs::default());
    side(&mut r, general, seed);
    r.load(code.clone()).unwrap();
    r.state.fuel = counter;
    r
}

fn image(r: &Realm) -> Option<[u8; 32]> {
    if r.is_retired() {
        return None;
    }
    let snapshot = r.snapshot().unwrap_or_else(|e| panic!("{e:?}"));
    Some(Realm::encode_snapshot(&snapshot).digest)
}

fn call(
    r: &mut Realm,
    (statement, n): (u32, u32),
    record: bool,
    limit: Option<Limit>,
    imaged: bool,
) -> Reading {
    let limits = r.state.limits;
    match limit {
        Some(Limit::Fuel(fuel)) => r.state.limits.call_fuel = fuel,
        Some(Limit::Heap(bytes)) => r.state.limits.heap_bytes = bytes,
        None => {}
    }
    r.cut = None;
    r.collections.set((0, false));
    let row = Value::record(vec![Value::Number(5.)]);
    let outcome = r.start_call(
        "main",
        &[
            Value::Number(f64::from(statement)),
            Value::Number(f64::from(n)),
            row,
            Value::Number(f64::from(u8::from(record))),
        ],
        &[
            Shape::Number,
            Shape::Number,
            Shape::Record(vec![("x".into(), Shape::Number)]),
            Shape::Number,
        ],
        &Shape::Number,
        &mut Quiet,
    );
    let spent = r.state.limits.call_fuel - r.remaining;
    r.state.limits = limits;
    let answer = match outcome {
        CallOutcome::Settled(Ok(v)) => format!("{v:?}"),
        other => format!("{other:?}"),
    };
    Reading {
        answer,
        spent,
        counter: r.state.fuel,
        charge: r.charged(),
        retired: r.is_retired(),
        cut: r.cut.take(),
        image: if imaged { image(r) } else { None },
    }
}

/// Runs `case` on one side, every call whole but call `limited`, which runs
/// under `limit`, and stops after it. Answers each call's reading, and the
/// image at the boundary.
fn run(
    code: &[VerifiedBytecode; 2],
    case: &Case,
    general: bool,
    limited: Option<(usize, Limit)>,
) -> (Vec<Reading>, Vec<Charges>) {
    let mut r = realm(
        &code[usize::from(case.assembled)],
        general,
        case.counter,
        case.seed,
    );
    let mut readings = vec![];
    let mut charges = vec![];
    if !case.assembled {
        let first = if case.warm { WARM } else { INSTALL };
        readings.push(call(
            &mut r,
            (first, 1),
            case.record,
            None,
            limited.is_none(),
        ));
    }
    for (i, &statement) in case.calls.iter().enumerate() {
        let limit = limited.filter(|&(at, _)| at == i).map(|(_, limit)| limit);
        r.asked.clear();
        let before = r.charged();
        // A call before the limited one is the whole run's, whose image
        // is compared once.
        let imaged = limited.is_none() || limit.is_some();
        readings.push(call(&mut r, statement, case.record, limit, imaged));
        charges.push(Charges {
            before,
            asked: std::mem::take(&mut r.asked),
            collections: r.collections.get(),
        });
        if r.is_retired() || limit.is_some() {
            break;
        }
        if case.boundary.1 != i {
            continue;
        }
        let snapshot = match case.boundary.0 {
            Boundary::None => continue,
            _ => r.snapshot().unwrap_or_else(|e| panic!("{e:?}")),
        };
        match case.boundary.0 {
            Boundary::Restore => {
                let encoded = Realm::encode_snapshot(&snapshot);
                r = Realm::from_checkpoint(&encoded, Limits::default()).unwrap();
            }
            Boundary::Fork => r = Realm::fork(&snapshot).unwrap(),
            _ => {}
        }
        side(&mut r, general, case.seed);
    }
    (readings, charges)
}

/// The first difference between the two sides of `case`, at any limit.
/// The heap limits run from zero upward, each step to the next charge a
/// reservation of either side asked for, before or after its collection,
/// and, while either side's call runs a collection at the limit, to the
/// next limit that changes the collector's mark reserve: between two steps
/// every reservation answers alike and every collection marks with the
/// same reserve, so each step stands for every limit up to the next.
fn difference(code: &[VerifiedBytecode; 2], case: &Case) -> Option<String> {
    let compare = |limited: Option<(usize, Limit)>| {
        let (got, got_charges) = run(code, case, false, limited);
        let (want, want_charges) = run(code, case, true, limited);
        if got == want {
            return Ok((want, got_charges, want_charges));
        }
        let at = got.iter().zip(&want).position(|(a, b)| a != b);
        let at = at.unwrap_or(got.len().min(want.len()));
        Err(format!(
            "{case:?} under {limited:?}, reading {at}:\n loop    {:?}\n general {:?}",
            got.get(at),
            want.get(at)
        ))
    };
    let (whole, _, want_charges) = match compare(None) {
        Ok(whole) => whole,
        Err(found) => return Some(found),
    };
    // A stressed realm collects at every reservation and leaves every
    // computed key to the general path: its whole runs are compared.
    if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        return None;
    }
    let offset = usize::from(!case.assembled);
    let trace = std::env::var_os("EXACT_JS_LOOP_DIFFERENTIAL_TRACE").is_some();
    for i in 0..want_charges.len() {
        let cost = whole[offset + i].spent;
        for fuel in 0..=cost + 1 {
            if let Err(found) = compare(Some((i, Limit::Fuel(fuel)))) {
                return Some(found);
            }
        }
        let (mut bytes, mut steps) = (0, 0);
        loop {
            let (_, got, want) = match compare(Some((i, Limit::Heap(bytes)))) {
                Ok(charges) => charges,
                Err(found) => return Some(found),
            };
            steps += 1;
            let calls: Vec<&Charges> = [&got, &want]
                .into_iter()
                .filter_map(|charges| charges.get(i))
                .collect();
            let asked = calls.iter().flat_map(|c| c.asked.iter().copied());
            // The mark reserve matters while a collection runs, and only to
            // one that fills its mark stack: one that does not marks alike
            // under any larger reserve.
            let filled = std::env::var_os("EXACT_JS_LOOP_DIFFERENTIAL_EVERY_RESERVE").is_none();
            let collects = calls
                .iter()
                .any(|c| c.collections.0 > 0 && (c.collections.1 || !filled));
            let marked = (collects && gc::mark_reserve(bytes) < gc::mark_reserve(usize::MAX))
                .then(|| (bytes / 256 + 1) * 256);
            match asked.chain(marked).filter(|&w| w > bytes).min() {
                Some(next) => bytes = next,
                None => break,
            }
        }
        if trace {
            let start = want_charges[i].before;
            eprintln!("call {i}: {cost} fuel, from charge {start}, {steps} heap limits");
        }
    }
    None
}

const SAMPLE: usize = 4;

fn case(calls: &[(u32, u32)], warm: bool, record: bool, counter: u64) -> Case {
    Case {
        assembled: false,
        calls: calls.to_vec(),
        warm,
        record,
        counter,
        boundary: (Boundary::None, 0),
        seed: 0,
    }
}

/// Runs one case, and refuses a difference.
fn holds(name: &str, case: Case) {
    let code = compiled();
    if std::env::var_os("EXACT_JS_LOOP_DIFFERENTIAL_TRACE").is_some() {
        eprintln!("{name}");
    }
    let start = std::time::Instant::now();
    let found = difference(&code, &case);
    eprintln!("{name}: {:?}", start.elapsed());
    assert!(found.is_none(), "{name}: {}", found.unwrap_or_default());
}

/// A computed add on a receiver whose fields fill its record, at every
/// heap limit: the store's overflow record and the key's root.
#[test]
fn an_add_matches_the_general_path() {
    holds("add", case(&[(4, 1), (4, 2)], true, false, 0));
}

/// `in` and a computed read on a host record whose field is unread, after
/// the same key on an ordinary object of the record's shape.
#[test]
fn a_host_record_matches_the_general_path() {
    holds("in on a record", case(&[(2, 2)], true, true, 0));
    holds("read on a record", case(&[(3, 2)], true, true, 0));
}

/// A remembered add of one symbol, and of a string made at run time, on
/// successive objects whose fields fill their record, then a read and `in`
/// of the key on each, at every fuel cut and heap limit.
#[test]
fn a_symbol_add_matches_the_general_path() {
    holds("symbol add", case(&[(14, 1), (14, 2)], true, false, 0));
    holds("made add", case(&[(15, 1), (15, 2)], false, false, 0));
}

/// The general path roots a symbol key through its store: an add that drops
/// the root is refused at a heap limit.
#[test]
fn seeded_a_symbol_add_without_its_root_is_refused() {
    let mut dropped = case(&[(14, 1), (14, 2)], true, false, 0);
    dropped.seed = 2;
    assert!(difference(&compiled(), &dropped).is_some());
}

/// Computed reads and `in` of string and symbol keys on arrays (an index
/// and `length` among them), maps, sets and a built-in function, and of
/// symbols on ordinary objects and instances, own, inherited and absent.
#[test]
fn every_receiver_kind_matches_the_general_path() {
    holds("kind keys", case(&[(16, 1)], true, false, 0));
    holds("symbol keys", case(&[(17, 1), (17, 1)], false, false, 0));
}

/// `in` and a computed read on an object whose prototype is a proxy ask its
/// traps once each a miss: three of each over three iterations.
#[test]
fn a_proxy_under_a_prototype_is_asked_once() {
    let code = compiled();
    let proxied = case(&[(18, 2)], true, false, 0);
    for general in [false, true] {
        let (readings, _) = run(&code, &proxied, general, None);
        assert_eq!(readings[1].answer, "Number(30306.0)", "general {general}");
    }
    holds("proxy", proxied);
}

/// The reference asks the trap through the general property test, so a
/// keyed `in` that asks it twice is refused.
#[test]
fn seeded_a_trap_asked_twice_on_a_miss_is_refused() {
    let mut twice = case(&[(18, 2)], true, false, 0);
    twice.seed = 1;
    let found = difference(&compiled(), &twice).unwrap_or_default();
    assert!(found.contains("60306"), "{found}");
}

/// The heap sweep visits every limit that moves the mark reserve while a
/// collection fills its mark stack: a collector seeded to mark with the
/// reserve of the limit one step lower is refused.
#[test]
fn seeded_a_mark_reserve_one_step_low_is_refused() {
    let mut low = case(&[(9, 1)], true, false, 0);
    low.seed = 3;
    let found = difference(&compiled(), &low).unwrap_or_default();
    assert!(found.contains("Heap"), "{found}");
}

/// `in`, a computed read of an own slot and an absent named read at one
/// site in a realm that has made no prototype.
#[test]
fn a_fresh_realm_matches_the_general_path() {
    for (statement, name) in [(0, "in, fresh"), (1, "read, fresh"), (2, "absent, fresh")] {
        let mut fresh = case(&[(statement, 1), (statement, 1)], false, false, 0);
        fresh.assembled = true;
        holds(name, fresh);
    }
}

/// Inherited reads by a receiver's kind, inherited computed reads and
/// constructions with the lifetime counter at its maximum.
#[test]
fn a_saturated_counter_matches_the_general_path() {
    holds("kinds, saturated", case(&[(7, 2)], true, false, u64::MAX));
    holds(
        "instances, saturated",
        case(&[(13, 2)], true, false, u64::MAX),
    );
    holds(
        "fields, saturated",
        case(&[(24, 1)], false, false, u64::MAX),
    );
    holds(
        "inherited, saturated",
        case(&[(6, 2)], true, false, u64::MAX),
    );
}

/// String equality of two distinct equal strings of 128 bytes, and of one
/// string and a shorter one, at every fuel cut.
#[test]
fn string_equality_matches_the_general_path() {
    holds("strings", case(&[(9, 1)], true, false, 0));
}

/// Every fused form, ToInt32 and `typeof`, at every fuel cut.
#[test]
fn fused_words_match_the_general_path() {
    holds("fused", case(&[(12, 2)], true, false, 0));
    holds("bits", case(&[(11, 1)], false, false, 0));
    holds("types", case(&[(10, 1)], true, false, 0));
}

/// Each form of fuel schedule 11, in a realm that has run it once and in
/// one that has not, at every fuel cut and heap limit: the loop's own arms
/// (a captured variable read from the caller's registers, the argument
/// count, an unmade array's length) and the instructions it leaves to the
/// general path.
#[test]
fn schedule_11_forms_match_the_general_path() {
    std::thread::scope(|scope| {
        for (statement, name) in [
            (19, "callbacks"),
            (20, "argument counts"),
            (21, "lazy arrays"),
            (22, "spreads"),
            (23, "array loops"),
            (24, "fields"),
            (25, "generators"),
        ] {
            scope.spawn(move || {
                holds(
                    name,
                    case(&[(statement, 1), (statement, 2)], false, false, 0),
                )
            });
        }
    });
}

/// The loop's arms for an argument count and for a callback's captures are
/// held by the differential: one argument more is refused, and so is each
/// capture read from the register after its own, which throws where the
/// general path answers, so that the loop's side has no image to compare.
#[test]
fn seeded_a_wrong_schedule_11_arm_is_refused() {
    let code = compiled();
    let mut counted = case(&[(20, 1)], false, false, 0);
    counted.seed = 4;
    assert!(difference(&code, &counted).is_some());
    let answer = |general: bool| {
        let mut r = realm(&code[0], general, 0, 5);
        call(&mut r, (INSTALL, 1), false, None, false);
        call(&mut r, (19, 1), false, None, false).answer
    };
    assert!(answer(true).starts_with("Number("), "{}", answer(true));
    assert_ne!(answer(false), answer(true));
}

/// A remembered `prototype` read priced by the lifetime counter's
/// difference, which is nothing once the counter is at its maximum, is
/// refused.
#[test]
fn seeded_a_price_read_from_the_lifetime_counter_is_refused() {
    let mut counted = case(&[(13, 2)], false, false, u64::MAX);
    counted.seed = 6;
    let found = difference(&compiled(), &counted).unwrap_or_default();
    assert!(found.contains("reading 1"), "{found}");
}

/// A remembered read across a restore and a fork: the restored realm
/// remembers nothing, and answers as the general path does.
#[test]
fn a_boundary_matches_the_general_path() {
    for boundary in [Boundary::Snapshot, Boundary::Restore, Boundary::Fork] {
        let mut across = case(&[(6, 1), (6, 1)], true, false, u64::MAX / 2);
        across.boundary = (boundary, 0);
        holds("across", across);
    }
}

/// What the loop as built computes, as one number: every reading of the
/// sample's generated cases, each call whole and at every fuel budget up to
/// one past its cost, and of one case for each statement, whole. `seed` is
/// a defect of the loop (`Realm::loop_seed`), or 0.
fn readings(seed: u8) -> u64 {
    let mut rng = Rng(1);
    let mut cases: Vec<Case> = (0..SAMPLE).map(|_| generate(&mut rng)).collect();
    cases.extend((0..STATEMENTS).map(|s| {
        let counter = COUNTERS[s as usize % COUNTERS.len()];
        case(&[(s, 1), (s, 2)], s % 2 == 0, s % 3 == 0, counter)
    }));
    let texts: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = cases
            .iter_mut()
            .enumerate()
            .map(|(n, case)| {
                case.seed = seed;
                let case = &*case;
                scope.spawn(move || {
                    let code = compiled();
                    let (whole, _) = run(&code, case, false, None);
                    let mut text = format!("{whole:?}");
                    let first = usize::from(!case.assembled);
                    for i in 0..case.calls.len() * usize::from(n < SAMPLE) {
                        let Some(cost) = whole.get(first + i).map(|reading| reading.spent) else {
                            break;
                        };
                        for fuel in 0..=cost + 1 {
                            let (cut, _) = run(&code, case, false, Some((i, Limit::Fuel(fuel))));
                            text.push_str(&format!("{:?}", cut.last()));
                        }
                    }
                    text
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    // FNV-1a.
    texts
        .iter()
        .flat_map(|text| text.bytes())
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// The readings every build computes.
const READINGS: u64 = 0xbc12_9878_0d57_3677;

/// An optimized build compiles the run loop's text in `dispatch` and an
/// unoptimized one compiles it as `span` (`run_loop!`, LLP 1189 E1). This
/// test runs in both, and each must compute the readings pinned here: so
/// both compute the same answers, refusals, budgets, counters, charges,
/// frames and registers at a cut, and images. A realm whose every
/// reservation collects charges otherwise and is not compared.
#[test]
fn both_builds_compute_the_pinned_readings() {
    if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        return;
    }
    let computed = readings(0);
    assert_eq!(
        computed, READINGS,
        "schedule 12 selects different register windows and words, changing fuel cuts and snapshot digests (computed {computed:#018x})"
    );
}

/// The pinned readings hold the loop's arms: a loop that counts one
/// argument more computes others.
#[test]
fn seeded_a_wrong_arm_computes_other_readings() {
    if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        return;
    }
    assert_ne!(readings(4), READINGS);
}

/// Generated cases, each on its own thread.
fn generated(seed: u64, cases: usize) -> Vec<String> {
    let mut rng = Rng(seed);
    let cases: Vec<Case> = (0..cases).map(|_| generate(&mut rng)).collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(24));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found = std::sync::Mutex::new(vec![]);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let code = compiled();
                loop {
                    let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(case) = cases.get(n) else { break };
                    if let Some(difference) = difference(&code, case) {
                        let report = format!("case {n} of seed {seed}: {difference}");
                        found.lock().unwrap().push(report);
                    }
                }
            });
        }
    });
    found.into_inner().unwrap()
}

#[test]
fn generated_cases_match_the_general_path() {
    let failures = generated(1, SAMPLE);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
#[ignore = "the hourly pass"]
fn many_generated_cases_match_the_general_path() {
    let cases = std::env::var("EXACT_JS_LOOP_DIFFERENTIAL")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(600);
    let failures = generated(2, cases);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
