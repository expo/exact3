//! Seeded defect witness for `capability-door-and-transactional-refusal-android` (`LLP 1207` D7):
//! verifies on the Android hybrid shipping session that stale HTTP completions, mismatched or
//! replayed flight settlements, and refused inputs on covered or stale targets are rejected
//! without mutating scene state, revision, or queued effects — and refuses seeded runs that
//! admit a completion, flight ticket, or refused turn on the live session.

mod wire;

use exact_android::{FixedMeasure, FlightState, PendingHttp, Session};
use exact_engine_api::{FailureKind, SafeAreaInsets, Viewport};
use std::path::PathBuf;
use wire::{Mirror, PRESSABLE};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn notes_plan() -> Vec<u8> {
    let path = repo().join("apps/notes/app.contract");
    contract::compile_path(&path)
        .expect("compile apps/notes")
        .encode()
}

fn notes_data(file: &str) -> Vec<u8> {
    std::fs::read(repo().join("apps/notes/data").join(file)).unwrap()
}

fn viewport() -> Viewport {
    Viewport {
        width: 393.0,
        height: 851.0,
        font: 16.0,
    }
}

fn delta_header(bytes: &[u8]) -> (u64, u32) {
    assert!(bytes.len() >= 13, "delta frame shorter than header");
    let rev = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
    let gen = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    (rev, gen)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SeedFault {
    None,
    AdmitHttpCompletion,
    AdmitFlightSettlement,
    BypassCoveredRefusal,
}

#[derive(Clone, Debug)]
struct DoorObservation {
    aborted_detail_id: bool,
    stale_http_complete_accepted: bool,
    stale_http_fail_accepted: bool,
    duplicate_http_complete_accepted: bool,
    stale_http_deltas: usize,
    stale_http_revision_changed: bool,
    stale_flight_ack_accepted: bool,
    replayed_flight_ack_accepted: bool,
    refused_covered_accepted: bool,
    refused_covered_deltas: usize,
    refused_covered_requests: usize,
    refused_covered_revision_changed: bool,
    refused_stale_gen_accepted: bool,
    refused_stale_gen_deltas: usize,
    refused_stale_gen_requests: usize,
}

fn verify_door_and_refusal(obs: &DoorObservation) -> Result<(), String> {
    if !obs.aborted_detail_id {
        return Err("aborted detail request was not retired on Back".into());
    }
    if obs.stale_http_complete_accepted
        || obs.stale_http_fail_accepted
        || obs.duplicate_http_complete_accepted
        || obs.stale_http_deltas > 0
        || obs.stale_http_revision_changed
    {
        return Err(format!(
            "stale HTTP completion was admitted (complete={}, fail={}, duplicate={}, deltas={}, rev_changed={})",
            obs.stale_http_complete_accepted,
            obs.stale_http_fail_accepted,
            obs.duplicate_http_complete_accepted,
            obs.stale_http_deltas,
            obs.stale_http_revision_changed
        ));
    }
    if obs.stale_flight_ack_accepted || obs.replayed_flight_ack_accepted {
        return Err(format!(
            "stale flight settlement was admitted (mismatched={}, replayed={})",
            obs.stale_flight_ack_accepted, obs.replayed_flight_ack_accepted
        ));
    }
    if obs.refused_covered_accepted
        || obs.refused_covered_deltas > 0
        || obs.refused_covered_requests > 0
        || obs.refused_covered_revision_changed
        || obs.refused_stale_gen_accepted
        || obs.refused_stale_gen_deltas > 0
        || obs.refused_stale_gen_requests > 0
    {
        return Err(format!(
            "refused turn left changed state or effects (covered_accepted={}, covered_deltas={}, covered_requests={}, covered_rev_changed={}, stale_gen_accepted={}, stale_gen_deltas={}, stale_gen_requests={})",
            obs.refused_covered_accepted,
            obs.refused_covered_deltas,
            obs.refused_covered_requests,
            obs.refused_covered_revision_changed,
            obs.refused_stale_gen_accepted,
            obs.refused_stale_gen_deltas,
            obs.refused_stale_gen_requests
        ));
    }
    Ok(())
}

fn pressable_for(mirror: &Mirror, test_id: &str) -> u32 {
    let mut at = mirror
        .any_by_test_id(test_id)
        .into_iter()
        .next()
        .expect("test_id present");
    loop {
        let node = &mirror.nodes[&at];
        if node.flags & PRESSABLE != 0 {
            return at;
        }
        at = node.parent;
    }
}

fn pump_deltas(session: &mut Session, mirror: &mut Mirror) -> usize {
    let mut count = 0;
    while let Some(bytes) = session.take_and_acknowledge_delta() {
        let copy = bytes.to_vec();
        mirror.apply(&copy);
        count += 1;
    }
    assert_eq!(session.last_error(), "", "unexpected session error");
    count
}

fn one_request(requests: Vec<PendingHttp>) -> PendingHttp {
    assert_eq!(requests.len(), 1, "expected 1 HTTP request: {requests:?}");
    requests.into_iter().next().unwrap()
}

fn observe_live_android_session(fault: SeedFault) -> DoorObservation {
    let plan = notes_plan();
    let mut session = Session::boot(
        &plan,
        1,
        viewport(),
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .expect("boot apps/notes");
    let mut mirror = Mirror::default();

    // 1. Flight capability door: hold initial loan, reject mismatched seq/rev/gen, then reject replay.
    let initial = session.take_delta().expect("initial delta").to_vec();
    let (rev0, gen0) = delta_header(&initial);
    let seq0 = session.in_flight_seq();
    mirror.apply(&initial);
    let stale_flight_ack_accepted = if fault == SeedFault::AdmitFlightSettlement {
        session.acknowledge_delta(seq0, rev0, gen0)
    } else {
        session.acknowledge_delta(seq0 + 1, rev0, gen0)
            || session.acknowledge_delta(seq0, rev0 + 1, gen0)
            || session.acknowledge_delta(seq0, rev0, gen0 + 1)
            || session.refuse_delta(seq0 + 1, rev0, gen0)
    };
    if fault != SeedFault::AdmitFlightSettlement {
        assert!(session.flight_state().is_in_flight());
        assert!(session.acknowledge_delta(seq0, rev0, gen0));
    }
    assert_eq!(session.flight_state(), FlightState::Idle);
    let replayed_flight_ack_accepted = session.acknowledge_delta(seq0, rev0, gen0);

    // 2. Complete the initial list fetch and push detail for row-2.
    let list_req = one_request(session.take_http_requests());
    let json = vec![("content-type".into(), "application/json".into())];
    assert!(session.complete_http(list_req.id, 200, json.clone(), notes_data("notes.json"), 1));
    assert!(pump_deltas(&mut session, &mut mirror) >= 1);
    let row1 = pressable_for(&mirror, "row-1");
    let row2 = pressable_for(&mirror, "row-2");
    assert!(session.press(mirror.revision, row2, mirror.nodes[&row2].generation, 2));
    assert!(pump_deltas(&mut session, &mut mirror) >= 1);
    let detail_req = one_request(session.take_http_requests());
    assert_eq!(detail_req.url, "https://notes.example/notes/2");

    // 3. Refused turn door while detail covers list: covered row-1 and stale generation must not commit.
    let rev_before_covered = mirror.revision;
    if fault == SeedFault::BypassCoveredRefusal {
        assert!(session.back(3));
        assert!(pump_deltas(&mut session, &mut mirror) >= 1);
        let _ = session.take_aborted_http();
    }
    let refused_covered_accepted =
        session.press(mirror.revision, row1, mirror.nodes[&row1].generation, 4);
    let refused_covered_deltas = pump_deltas(&mut session, &mut mirror);
    let refused_covered_requests = session.take_http_requests().len();
    let refused_covered_revision_changed = mirror.revision != rev_before_covered;

    let stale_gen = mirror.nodes[&row1].generation.wrapping_add(99);
    let refused_stale_gen_accepted = session.press(mirror.revision, row1, stale_gen, 5);
    let refused_stale_gen_deltas = pump_deltas(&mut session, &mut mirror);
    let refused_stale_gen_requests = session.take_http_requests().len();

    // 4. Stale HTTP completion door: Back retires detail_req; replaying it or list_req must fail closed.
    let aborted_detail_id = match fault {
        SeedFault::AdmitHttpCompletion | SeedFault::BypassCoveredRefusal => true,
        SeedFault::None | SeedFault::AdmitFlightSettlement => {
            assert!(session.back(6));
            let _ = pump_deltas(&mut session, &mut mirror);
            session.take_aborted_http().contains(&detail_req.id)
        }
    };
    let rev_before_stale_http = mirror.revision;
    let stale_http_complete_accepted = session.complete_http(
        detail_req.id,
        200,
        json.clone(),
        notes_data("note-2.json"),
        7,
    );
    let stale_http_fail_accepted = session.fail_http_with(
        detail_req.id,
        FailureKind::Network,
        "stale transport error".into(),
        8,
    );
    let duplicate_http_complete_accepted =
        session.complete_http(list_req.id, 200, json, notes_data("notes-saved.json"), 9);
    let stale_http_deltas = pump_deltas(&mut session, &mut mirror);
    let stale_http_revision_changed = mirror.revision != rev_before_stale_http;

    DoorObservation {
        aborted_detail_id,
        stale_http_complete_accepted,
        stale_http_fail_accepted,
        duplicate_http_complete_accepted,
        stale_http_deltas,
        stale_http_revision_changed,
        stale_flight_ack_accepted,
        replayed_flight_ack_accepted,
        refused_covered_accepted,
        refused_covered_deltas,
        refused_covered_requests,
        refused_covered_revision_changed,
        refused_stale_gen_accepted,
        refused_stale_gen_deltas,
        refused_stale_gen_requests,
    }
}

#[test]
fn android_capability_door_and_transactional_refusal_refuse_seeds() {
    let clean = observe_live_android_session(SeedFault::None);
    verify_door_and_refusal(&clean)
        .expect("live Android session must satisfy capability door and transactional refusal");

    // Seed 1: admitting an HTTP completion on the live session without retiring it fails the check.
    let http_err = verify_door_and_refusal(&observe_live_android_session(
        SeedFault::AdmitHttpCompletion,
    ))
    .unwrap_err();
    assert!(
        http_err.contains("stale HTTP completion was admitted"),
        "{http_err}"
    );

    // Seed 2: admitting a flight settlement on the stale-ticket check fails the check.
    let flight_err = verify_door_and_refusal(&observe_live_android_session(
        SeedFault::AdmitFlightSettlement,
    ))
    .unwrap_err();
    assert!(
        flight_err.contains("stale flight settlement was admitted"),
        "{flight_err}"
    );

    // Seed 3: bypassing covered-route refusal leaves changed state and outbound HTTP effects.
    let diagnostic = verify_door_and_refusal(&observe_live_android_session(
        SeedFault::BypassCoveredRefusal,
    ))
    .unwrap_err();
    assert!(
        diagnostic.contains("refused turn left changed state or effects"),
        "{diagnostic}"
    );
    eprintln!("seed refused: android-stale-completion-and-refused-turn :: {diagnostic}");
}
