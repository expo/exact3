//! A collection wherever one may run (LLP 1189): each generated program of
//! `support/schedule_forms.rs`, as fuel schedules 10, 11 and 12
//! compile it, answers with a collection forced before every allocation and
//! reservation as it does with none forced, and reads through no reclaimed
//! handle. A forced realm issues no reclaimed handle again, so such a read
//! is counted whatever was allocated after it. Development builds only: the
//! forcing is theirs. Unoptimized, a program takes seconds, so one program
//! in 97 runs unless `EXACT_JS_COLLECT_STRIDE` names another stride; with
//! `EXACT_JS_COLLECT_STRIDE=1` under the optimized development profile
//! (`CARGO_PROFILE_HOST_DEV_DEBUG_ASSERTIONS=true cargo test --profile
//! host-dev`) every program runs in about four minutes.
#[path = "support/schedule_forms.rs"]
mod schedule_forms;

#[cfg(debug_assertions)]
use schedule_forms::{answers, call, compiled, dispatches, loaded, programs};

/// The findings of forcing collections in `source` under `schedule`: none
/// when the forced run answers as the unforced one and reads nothing
/// reclaimed.
#[cfg(debug_assertions)]
fn forced(source: &str, schedule: u32) -> Option<String> {
    let bytes = compiled(source, schedule);
    let plain = answers(&bytes);
    let mut realm = loaded(&bytes, Default::default());
    realm.collect_at_every_reservation();
    let forced = [call(&mut realm), call(&mut realm)];
    let reclaimed = realm.reclaimed_reads();
    (forced != plain || reclaimed != 0).then(|| {
        format!("schedule {schedule}: {reclaimed} reclaimed reads; unforced {plain:?}, forced {forced:?}\n{source}")
    })
}

#[cfg(debug_assertions)]
#[test]
fn a_forced_collection_changes_no_answer_and_nothing_reclaimed_is_read() {
    let stride = std::env::var("EXACT_JS_COLLECT_STRIDE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(97);
    let programs = programs();
    let mut findings = Vec::new();
    for source in programs.iter().step_by(stride) {
        for schedule in [10, 11, 12] {
            findings.extend(forced(source, schedule));
        }
    }
    assert!(
        findings.is_empty(),
        "{} of {} programs:\n{}",
        findings.len(),
        programs.len().div_ceil(stride),
        findings.join("\n---\n")
    );
}

/// A throw delegated through `yield*` reaches the catch of the generator
/// delegating, whose frame is rebuilt between.
#[cfg(debug_assertions)]
#[test]
fn a_delegated_throw_reaches_its_catch_across_a_collection() {
    let source = r#"
function* inner() { throw {x: 17}; }
function* outer() { try { yield* inner(); } catch (e) { return e.x; } }
export function main() { return String(outer().next().value); }"#;
    for schedule in [10, 11, 12] {
        assert_eq!(forced(source, schedule), None);
        assert_eq!(answers(&compiled(source, schedule))[0], "17");
    }
}

/// `Reflect.construct` through a subclass whose parent is a bound class,
/// with a new target whose `prototype` read detaches the parent and
/// allocates: the class, its constructor and the bound arguments are held
/// until the constructor has run. The parent is linked by a helper, so no
/// register of the caller holds it.
#[cfg(debug_assertions)]
#[test]
fn a_constructor_chain_keeps_what_it_holds_across_a_prototype_getter() {
    let source = r#"
class A {}
function link(Sub) {
    Object.setPrototypeOf(Sub, (class { constructor(x) { return x; } }).bind(null, { secret: 42 }));
}
function target(Sub) {
    return new Proxy(function () {}, { get(t, k) {
        if (k !== 'prototype') return t[k];
        Object.setPrototypeOf(Sub, null);
        const filler = [{}, {}];
        return filler.length ? Object.prototype : null;
    } });
}
export function main() {
    class Sub extends A {}
    link(Sub);
    return String(Reflect.construct(Sub, [], target(Sub)).secret);
}"#;
    for schedule in [10, 11, 12] {
        assert_eq!(forced(source, schedule), None);
        assert_eq!(answers(&compiled(source, schedule))[0], "42");
    }
}

/// The dispatch programs: a getter or a proxy trap that cuts links and
/// allocates at each point a dispatch reads `prototype`, `constructor` or a
/// bound target. Each answers under schedule 10 as under 11, and forced as
/// unforced, and reads through no reclaimed handle; the cuts are reached.
/// One program in 31 runs unless `EXACT_JS_COLLECT_STRIDE` names another
/// stride, as above.
#[cfg(debug_assertions)]
#[test]
fn a_dispatch_keeps_what_it_holds_across_getters_and_traps() {
    let stride = std::env::var("EXACT_JS_COLLECT_STRIDE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(31);
    let programs: Vec<String> = dispatches().into_iter().step_by(stride).collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(16));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let findings = std::sync::Mutex::new(Vec::new());
    let cuts = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(source) = programs.get(n) else { break };
                let plain = [10, 11, 12].map(|schedule| answers(&compiled(source, schedule)));
                if plain[1..].iter().any(|answer| answer != &plain[0]) {
                    let found = format!("schedules differ: {plain:?}\n{source}");
                    findings.lock().unwrap().push(found);
                }
                if plain[1][0].contains("cut") {
                    cuts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                for schedule in [10, 11, 12] {
                    findings.lock().unwrap().extend(forced(source, schedule));
                }
            });
        }
    });
    let findings = findings.into_inner().unwrap();
    let cuts = cuts.into_inner();
    println!(
        "{} programs, {cuts} cut a link, {} findings",
        programs.len(),
        findings.len()
    );
    assert!(cuts * 2 > programs.len());
    assert!(
        findings.is_empty(),
        "{} of {} programs:\n{}",
        findings.len(),
        programs.len(),
        findings.join("\n---\n")
    );
}
