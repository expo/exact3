//! Each changed version leaves one rule of LLP 1203.000 unkept or exercises an allowed choice.

use exact_sync_conformance::check::{Failure, HistorySource, Passed};
use exact_sync_conformance::wire::Limits;

#[path = "../build/changes.rs"]
mod changes;

type Holder = fn(&[Limits], u64, usize) -> Result<Passed, Box<Failure>>;
const SEED: u64 = 1;
const REFUSAL_BUDGET: usize = 60_000;
const ALLOWED_BUDGET: usize = 6_000;

#[allow(dead_code)]
mod changed {
    use super::Holder;
    use exact_sync_conformance::check::hold_at;

    include!(concat!(env!("OUT_DIR"), "/changed.rs"));

    #[test]
    fn seeded_allowed_stop_takes_the_other_state() {
        use exact_sync_conformance::check::{apply, Wire};
        use exact_sync_conformance::history::Call;
        use exact_sync_conformance::wire::{self, Limits, Request};
        use exact_sync_reference::Server;

        let limits = Limits::APART;
        let incarnation = 1;
        let installation = [0; 16];
        let op = wire::op(wire::ADD, b"k", Some(b""));
        let chain0 = wire::chain0(&installation, incarnation);
        let chain1 = wire::chain_next(&chain0, &op);
        let request = Request {
            incarnation,
            installation,
            base: 0,
            acknowledged: 0,
            first: 1,
            chain: chain1,
            ops: vec![op],
        };
        let poll = Call::Request(
            Request {
                first: 2,
                ops: vec![],
                ..request.clone()
            }
            .encode(),
        );
        let stop = Call::StopRequest(request.encode(), 2);

        let mut unchanged = <Server as Wire>::start(incarnation, limits, 0);
        unchanged.register(installation);
        let mut absent = unchanged.clone();
        let mut whole = unchanged.clone();
        whole.request(&request.encode());
        whole.restart();
        absent.restart();
        let absent_reply = apply(&mut absent, &poll, limits);
        let whole_reply = apply(&mut whole, &poll, limits);
        assert_ne!(
            absent_reply, whole_reply,
            "the poll distinguishes both states"
        );

        let mut allowed =
            <control_stop_made_when_even::Server as Wire>::start(incarnation, limits, 0);
        allowed.register(installation);
        apply(&mut unchanged, &stop, limits);
        apply(&mut allowed, &stop, limits);
        assert_eq!(apply(&mut unchanged, &poll, limits), absent_reply);
        assert_eq!(apply(&mut allowed, &poll, limits), whole_reply);
    }
}

#[test]
fn seeded_inventory_in_order() {
    let names: Vec<_> = changed::ALL.iter().map(|&(name, ..)| name).collect();
    assert_eq!(
        names,
        [
            "row4-removed",
            "rows5-6-swapped",
            "cmp-row3-ack-ge-first",
            "limit-row8-kept-is-run",
            "kept-verdict-above-ack-dropped",
            "floor-moved-on-add-of-removed",
            "resp-base-is-position",
            "add-title-check-removed",
            "position-twice-per-decision",
            "register-again-resets",
            "start-position-one-below",
            "cmp-row7-ge-max",
            "other-last-answers-0",
            "stop-leading-part-kept",
            "stop-other-row-without-position",
            "stop-restart-forgets-verdicts",
            "eight-installations",
            "truncate-key-at-nul",
            "byte-sized-gone-count",
            "title-counted-in-characters",
            "body-counted-in-characters",
            "control-stop-made-when-even",
        ]
    );
}

#[test]
fn seeded_changed_versions() {
    let mut unexpected = Vec::new();
    let expected_calls = Limits::CONFORMANCE.map(|limits| (limits, ALLOWED_BUDGET));
    for &(name, sentence, allowed, hold) in changed::ALL {
        let (limits, budget) = if allowed {
            (&Limits::CONFORMANCE, ALLOWED_BUDGET)
        } else {
            // The unequal small limits expose mix-ups while keeping replay for shortening cheap.
            (&[Limits::APART, Limits::SEARCH, Limits::V1], REFUSAL_BUDGET)
        };
        match hold(limits, SEED, budget) {
            Ok(passed) if allowed && passed.calls == expected_calls && passed.most_held > 1 => {
                println!("{name}: passed {expected_calls:?}");
            }
            Err(failure)
                if !allowed
                    && !failure.shortened.is_empty()
                    && !failure.field.starts_with("panic") =>
            {
                if let Some((history, call, field)) = match name {
                    "eight-installations" => Some(("ninth-installation", 10, "tag")),
                    "truncate-key-at-nul" => Some(("distinct-key-with-nul", 2, "other.result")),
                    "byte-sized-gone-count" => Some(("256th-removal", 514, "kind")),
                    "title-counted-in-characters" => {
                        Some(("title-of-33-two-byte-characters", 1, "other.result"))
                    }
                    "body-counted-in-characters" => {
                        Some(("append-of-129-two-byte-characters", 2, "other.result"))
                    }
                    _ => None,
                } {
                    assert_eq!(failure.source, HistorySource::Handwritten(history));
                    assert_eq!(failure.calls_until, call);
                    assert_eq!(failure.field, field);
                }
                println!(
                    "{name}: refused at {:?}, {}, call {}; replay has {} calls; first differing field `{}`",
                    failure.limits, failure.source, failure.calls_until, failure.shortened.len(), failure.field
                );
            }
            Ok(passed) => unexpected.push(format!("{name} ({sentence}): {passed:?}")),
            Err(failure) => unexpected.push(format!("{name} ({sentence}): {}", failure.decoded)),
        }
    }
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
}

#[test]
fn seeded_anchors_reject_missing_and_duplicate_text() {
    let source = include_str!("../../reference/src/lib.rs");
    let change = &changes::CHANGES[0];
    assert!(!change.allowed, "{}", change.sentence);
    let (old, _) = change.edits[0];
    change.apply(source).unwrap();
    for (body, count) in [
        (source.replacen(old, "", 1), 0),
        (format!("{source}{old}"), 2),
    ] {
        let error = change.apply(&body).unwrap_err();
        assert!(
            error.starts_with(change.name) && error.ends_with(&format!("found {count}")),
            "{error}"
        );
    }
}

/// Prints shortened histories selected by name.
#[test]
#[ignore]
fn print_refusals() {
    let pick = std::env::var("SYNC_CHECK_SHOW_NAME").unwrap_or_default();
    for &(name, _, _, hold) in changed::ALL
        .iter()
        .filter(|(name, ..)| name.contains(&pick))
    {
        if let Err(failure) = hold(&Limits::CONFORMANCE, SEED, REFUSAL_BUDGET) {
            println!(
                "### {name} at {:?}, {}: {} calls\n{}",
                failure.limits,
                failure.source,
                failure.shortened.len(),
                failure.decoded
            );
        }
    }
}
