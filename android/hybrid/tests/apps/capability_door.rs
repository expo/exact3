//! An invalid ticket, request or view target leaves the Android session unchanged.
//! Each control substitutes a live capability at the same boundary (LLP 1207 D7).

use super::{check_refusal, data, occluded, one, refused_without_effect, Phone};
use exact_android::{FlightState, Session};

fn settle(session: &mut Session, ticket: (u64, u64, u32), acknowledge: bool) -> Result<(), String> {
    let before = session.flight_state();
    let (seq, revision, generation) = ticket;
    let accepted = if acknowledge {
        session.acknowledge_delta(seq, revision, generation)
    } else {
        session.refuse_delta(seq, revision, generation)
    };
    let after = session.flight_state();
    if accepted || before != after {
        return Err(format!(
            "stale settlement {ticket:?} accepted={accepted}, flight {before:?} -> {after:?}"
        ));
    }
    Ok(())
}

fn reply(session: &mut Session, id: u64, file: &str) -> bool {
    session.complete_http(
        id,
        200,
        vec![("content-type".into(), "application/json".into())],
        data("notes", file),
        1,
    )
}

#[test]
fn a_mismatched_ticket_cannot_settle_the_active_publication() {
    let mut phone = Phone::boot("notes").unwrap();
    let list = one(phone.requests());
    let session = &mut phone.session;
    assert!(reply(session, list.id, "notes.json"));
    let delta = session.take_delta().unwrap();
    let rev = u64::from_le_bytes(delta[..8].try_into().unwrap());
    let generation = u32::from_le_bytes(delta[8..12].try_into().unwrap());
    let seq = session.in_flight_seq();
    assert!(session.flight_state().is_in_flight());
    for wrong in [
        (seq + 1, rev, generation),
        (seq, rev + 1, generation),
        (seq, rev, generation + 1),
    ] {
        settle(session, wrong, true).unwrap();
        settle(session, wrong, false).unwrap();
    }

    let live = (seq, rev, generation);
    let error = settle(session, live, true).unwrap_err();
    assert!(error.contains("accepted=true"), "{error}");
    assert_eq!(session.flight_state(), FlightState::Idle);
    settle(session, live, true).unwrap();
    settle(session, live, false).unwrap();
}

#[test]
fn back_retires_the_old_request_even_when_the_same_detail_reopens() {
    let mut phone = Phone::boot("notes").unwrap();
    let list = one(phone.requests());
    phone.reply(&list, "notes.json");
    phone.press("row-2").unwrap();
    let retired = one(phone.requests());
    assert_eq!(retired.url, "https://notes.example/notes/2");
    assert!(phone.session.back(1));
    assert!(!phone.pump().is_empty());
    assert_eq!(phone.session.take_aborted_http(), [retired.id]);
    assert!(phone.requests().is_empty());

    phone.press("row-2").unwrap();
    let live = one(phone.requests());
    assert_eq!(retired.url, live.url);
    assert_ne!(retired.id, live.id);
    check_refusal(&mut phone, |p| {
        reply(&mut p.session, retired.id, "note-2.json")
    })
    .unwrap();
    check_refusal(&mut phone, |p| p.session.fail_http(retired.id, 1)).unwrap();
    check_refusal(&mut phone, |p| {
        reply(&mut p.session, list.id, "notes-saved.json")
    })
    .unwrap();

    let error = check_refusal(&mut phone, |p| {
        reply(&mut p.session, live.id, "note-2.json")
    })
    .unwrap_err();
    assert!(error.contains("accepted=true"), "{error}");
    assert!(phone.node("title").is_some());
}

#[test]
fn a_refused_press_cannot_publish_a_scene_or_start_a_request() {
    let mut phone = Phone::boot("notes").unwrap();
    let list = one(phone.requests());
    phone.reply(&list, "notes.json");
    let row = phone.pressable("row-1").unwrap();
    let generation = phone.mirror.nodes[&row].generation;
    let revision = phone.mirror.revision;
    // A covering route would hide an error in the generation or revision check.
    assert!(!phone.mirror.occluded(row));
    check_refusal(&mut phone, |p| {
        p.session.press(revision, row, generation + 1, 1)
    })
    .unwrap();
    check_refusal(&mut phone, |p| {
        p.session.press(revision + 1, row, generation, 1)
    })
    .unwrap();

    phone.press("row-2").unwrap();
    let detail = one(phone.requests());
    occluded(&phone.mirror, &["row-1"]).unwrap();
    refused_without_effect(&mut phone, row).unwrap();

    assert!(phone.session.back(1));
    phone.pump();
    assert_eq!(phone.session.take_aborted_http(), [detail.id]);
    assert!(phone.requests().is_empty());
    let live = phone.pressable("row-1").unwrap();
    assert!(!phone.mirror.occluded(live));
    let diagnostic = refused_without_effect(&mut phone, live).unwrap_err();
    assert!(diagnostic.contains("accepted=true"), "{diagnostic}");
    assert!(diagnostic.contains("requests=1,"), "{diagnostic}");
    assert!(phone.node("row-1").is_none());
    eprintln!("seed refused: android-stale-completion-and-refused-turn :: {diagnostic}");
}
