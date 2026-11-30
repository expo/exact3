#[path = "support/admission_seeds.rs"]
mod admission_seeds;

use exact_sync_api::{
    Batch, Core, Edit, Handle, Installation, Intent, Limits, NotInstalled, NotSaved, Poll,
    RowChanges, Saved, Stored, ViewRow, Write, WrongPeer,
};
use exact_sync_search::{
    plain::Plain,
    search::{replay, search},
    wire,
    world::{Event, Fate, Menu, World},
};

struct Changed<const BUG: u8>;

const EMPTY: u8 = 1;
const DISMISS: u8 = 2;
const FAR_POLL: u8 = 3;
const FOREIGN_ZERO: u8 = 4;
const BASE: u8 = 5;
const REASON: u8 = 6;
const ACT_EDITS: u8 = 7;
const DISMISS_EDITS: u8 = 8;
const FLUSHED_LAST: u8 = 9;
const RESTORED_POLL: u8 = 10;
const RESTORED_ROWS: u8 = 11;
const RESTORED_ROLLBACK: u8 = 12;
const RESTORED_STALL: u8 = 13;

const KEY: &[u8] = "abcdefghijklmérable".as_bytes();

impl<const BUG: u8> Core for Changed<BUG> {
    fn open(stored: &Stored, incarnation: u64) -> Result<(), WrongPeer> {
        Plain::<0>::open(stored, incarnation)
    }

    fn certify(
        stored: &Stored,
        durable: bool,
        incarnation: u64,
        installation: Installation,
        limits: Limits,
    ) -> Result<(u64, Option<Batch>), WrongPeer> {
        let (mut last, batch) =
            Plain::<0>::certify(stored, durable, incarnation, installation, limits)?;
        if BUG == FLUSHED_LAST
            && durable
            && stored
                .head
                .as_ref()
                .is_some_and(|head| head.strict_frontier < head.frontier)
        {
            last += 1;
        }
        Ok((last, batch))
    }

    fn act(
        stored: &Stored,
        intent: &Intent,
        edits: &[Edit],
        limits: Limits,
    ) -> Result<(Batch, Saved), NotSaved> {
        let (mut batch, saved) = Plain::<0>::act(stored, intent, edits, limits)?;
        if BUG == ACT_EDITS {
            first_wins(&mut batch.device_only);
        }
        Ok((batch, saved))
    }

    fn dismiss(stored: &Stored, handle: Handle, edits: &[Edit]) -> Option<Batch> {
        let mut batch = Plain::<0>::dismiss(stored, handle, edits)?;
        if BUG == DISMISS && !edits.is_empty() {
            return None;
        }
        if BUG == DISMISS_EDITS {
            first_wins(&mut batch.device_only);
        }
        Some(batch)
    }

    fn install(stored: &Stored, bytes: &[u8], limits: Limits) -> Result<Batch, NotInstalled> {
        if BUG == REASON && bytes == [3, 3] {
            return Err(NotInstalled::WrongPeer);
        }
        let mut batch = Plain::<0>::install(stored, bytes, limits)?;
        if BUG == RESTORED_STALL && stored.confirmed.contains_key(KEY) {
            return Err(NotInstalled::NothingNew);
        }
        if BUG == RESTORED_ROLLBACK && stored.position == 1 && batch.position == Some((1, 2)) {
            if let RowChanges::Edit(edits) = &batch.confirmed {
                if edits.iter().any(|edit| edit.key == KEY) {
                    batch.position = Some((1, 0));
                }
            }
        }
        if BUG == RESTORED_ROWS {
            if let RowChanges::Edit(edits) = &mut batch.confirmed {
                for edit in edits {
                    if edit.key == KEY {
                        edit.value = Some(wire::encode_row(b"invented", b""));
                    }
                }
            }
        }
        Ok(batch)
    }

    fn poll(stored: &Stored, handle: Handle) -> Poll {
        let head = stored.head.as_ref().unwrap();
        if BUG == FAR_POLL
            && handle.installation == head.installation
            && handle.number > stored.last_saved() + 1
        {
            return Poll::Pending;
        }
        if BUG == FOREIGN_ZERO && handle.installation != head.installation && handle.number == 0 {
            return Poll::NotSaved;
        }
        if BUG == RESTORED_POLL && stored.confirmed.contains_key(KEY) {
            return Poll::Settled;
        }
        Plain::<0>::poll(stored, handle)
    }

    fn writes(stored: &Stored) -> Vec<Write> {
        Plain::<0>::writes(stored)
    }

    fn window(stored: &Stored, limits: Limits) -> Vec<ViewRow> {
        if BUG == EMPTY && stored.head.is_none() {
            return vec![ViewRow {
                key: b"invented".to_vec(),
                row: wire::encode_row(b"x", b""),
                pending: false,
            }];
        }
        Plain::<0>::window(stored, limits)
    }

    fn request(stored: &Stored, limits: Limits) -> Vec<u8> {
        let bytes = Plain::<0>::request(stored, limits);
        if BUG == BASE {
            let mut request = wire::decode_request(&bytes, limits.run).unwrap();
            request.base = 0;
            return wire::encode_request(&request);
        }
        bytes
    }
}

fn first_wins(edits: &mut Vec<Edit>) {
    let mut seen = std::collections::BTreeSet::new();
    edits.retain(|edit| seen.insert(edit.key.clone()));
}

fn refused<const BUG: u8>(name: &str, depth: usize, promise: &str, detail: &str) {
    let result = search::<Changed<BUG>>(&Menu::named(name), depth, None);
    let found = result
        .found
        .as_ref()
        .unwrap_or_else(|| panic!("seed {BUG} escaped on {name}\n{result}"));
    assert_eq!(found.refusal.promise, promise, "{result}");
    assert!(found.refusal.detail.contains(detail), "{result}");
}

#[test]
fn reads_first_view_even_before_the_first_certify() {
    refused::<EMPTY>("small", 1, "P6", "first_view()");
}

#[test]
fn judges_dismiss_that_refuses_to_remove_a_kept_action() {
    refused::<DISMISS>("lean", 7, "P2", "kept = true");
}

#[test]
fn reads_far_and_foreign_zero_handles() {
    refused::<FAR_POLL>("small", 2, "P4", "poll(2)");
    refused::<FOREIGN_ZERO>("small", 2, "P4", "poll(0 of another installation)");
}

#[test]
fn reads_the_base_of_a_request() {
    refused::<BASE>("lean", 7, "§5.7", "base");
}

#[test]
fn judges_refusal_packet_reason_three() {
    refused::<REASON>("altered", 6, "P11", "RefusedByServer(3)");
}

#[test]
fn judges_repeated_edits_in_order() {
    refused::<ACT_EDITS>("small", 3, "P3", "act did not apply");
    refused::<DISMISS_EDITS>("lean", 7, "P3", "dismiss did not apply");
}

#[test]
fn judges_the_saved_number_after_a_durable_flush() {
    let menu = Menu::small();
    let history = [
        Event::Open { durable: false },
        Event::Certify(Fate::Returned),
        Event::Act {
            intent: 0,
            fate: Fate::Returned,
        },
        Event::Take,
        Event::Deliver(0),
        Event::Install {
            reply: 0,
            fate: Fate::Returned,
        },
        Event::Act {
            intent: 0,
            fate: Fate::NotAppliedLost,
        },
        Event::Stop,
        Event::Flush,
        Event::Open { durable: true },
        Event::Certify(Fate::Returned),
    ];
    let control = replay::<Plain<0>>(&menu, &history);
    assert!(
        !control.contains("REFUSED") && !control.contains("not enabled"),
        "{control}"
    );
    let refusal = replay::<Changed<FLUSHED_LAST>>(&menu, &history);
    assert!(
        refusal.contains("REFUSED by P2: certify returned L = 2; the store holds L = 1"),
        "{refusal}"
    );
}

fn restored_menu() -> Menu {
    let mut menu = Menu::altered();
    menu.progress = false;
    menu.others = vec![wire::encode_op(0, KEY, Some(b"real")).unwrap()];
    menu
}

fn restored_history() -> [Event; 9] {
    [
        Event::Open { durable: false },
        Event::Certify(Fate::Returned),
        Event::Other(0),
        Event::Take,
        Event::Deliver(0),
        Event::Alter { reply: 0, how: 11 },
        Event::DropReply(0),
        Event::Alter { reply: 0, how: 11 },
        Event::Install {
            reply: 1,
            fate: Fate::Returned,
        },
    ]
}

#[test]
fn changed_back_reply_is_judged_under_p4_and_p7() {
    let mut menu = restored_menu();
    let history = restored_history();
    let mut world = World::<Plain<0>>::new(&menu);
    let mut original = None;
    for (i, event) in history.into_iter().enumerate() {
        world = world.step(&menu, event, &mut None).unwrap().unwrap();
        if i == 4 {
            original = Some(world.reply(0).unwrap().to_vec());
        }
        if i == 7 {
            assert_eq!(world.reply(1), original.as_deref());
        }
    }
    let refusal = replay::<Changed<RESTORED_POLL>>(&menu, &history);
    assert!(refusal.contains("REFUSED by P4:"), "{refusal}");

    // The server history independently detects the wrong row under P7.
    menu.install_rows = false;
    let refusal = replay::<Changed<RESTORED_ROWS>>(&menu, &history);
    assert!(refusal.contains("REFUSED by P7:"), "{refusal}");
    assert!(refusal.contains("abcdefghijklmé…"), "{refusal}");
}

const INSTALL_FIRST: Event = Event::Install {
    reply: 0,
    fate: Fate::Returned,
};
const INSTALL_SECOND: Event = Event::Install {
    reply: 1,
    fate: Fate::Returned,
};

fn second_reply_menu() -> Menu {
    let mut menu = restored_menu();
    menu.others = [
        wire::encode_op(0, b"a", Some(b"first")),
        wire::encode_op(0, KEY, Some(b"real")),
        wire::encode_op(2, KEY, None),
    ]
    .map(Option::unwrap)
    .into();
    menu
}

fn second_reply() -> Vec<Event> {
    vec![
        Event::Open { durable: false },
        Event::Certify(Fate::Returned),
        Event::Other(0),
        Event::Take,
        Event::Deliver(0),
        INSTALL_FIRST,
        Event::Edit(Fate::Returned),
        Event::DropRequest(0),
        Event::DropReply(0),
        Event::Other(1),
        Event::Take,
        Event::Deliver(0),
    ]
}

fn changed_back() -> Vec<Event> {
    let mut history = second_reply();
    history.extend([
        Event::Alter { reply: 0, how: 11 },
        Event::DropReply(0),
        Event::Alter { reply: 0, how: 11 },
        INSTALL_SECOND,
    ]);
    history
}

fn after_cut() -> Vec<Event> {
    let mut history = second_reply();
    history.extend([
        Event::Alter { reply: 0, how: 1 },
        INSTALL_SECOND,
        Event::PowerCut(0),
        Event::Open { durable: true },
        Event::Certify(Fate::Returned),
        INSTALL_FIRST,
    ]);
    history
}

#[test]
fn restored_server_bytes_keep_p8_and_p9_in_force() {
    for mut history in [changed_back(), after_cut()] {
        let mut menu = second_reply_menu();

        // Keep the wire row comparison out of the monotonicity measurement.
        menu.install_rows = false;
        let failure = replay::<Changed<RESTORED_ROLLBACK>>(&menu, &history);
        assert!(failure.contains("REFUSED by P8:"), "{failure}");

        menu.install_rows = true;
        menu.progress = true;
        history.push(Event::Other(2));
        let control = replay::<Plain<0>>(&menu, &history);
        assert!(
            !control.contains("REFUSED") && !control.contains("not enabled"),
            "{control}"
        );
        let failure = replay::<Changed<RESTORED_STALL>>(&menu, &history);
        assert!(
            failure.contains("REFUSED by P9: store at 2; server at 3"),
            "{failure}"
        );
    }
}

#[test]
fn cutting_the_changed_install_restores_p4_and_p7() {
    let mut menu = second_reply_menu();
    let history = after_cut();
    let control = replay::<Plain<0>>(&menu, &history);
    assert!(
        !control.contains("REFUSED") && !control.contains("not enabled"),
        "{control}"
    );
    let refusal = replay::<Changed<RESTORED_POLL>>(&menu, &history);
    assert!(refusal.contains("REFUSED by P4:"), "{refusal}");

    menu.install_rows = false;
    let refusal = replay::<Changed<RESTORED_ROWS>>(&menu, &history);
    assert!(refusal.contains("REFUSED by P7:"), "{refusal}");
}

#[test]
fn every_request_field_is_checked_against_the_port() {
    use exact_sync_api::{Head, Owner, Port};
    use exact_sync_search::judge::{judge_request, REQUEST_CALL};
    use exact_sync_search::store::ModelPort;

    let menu = Menu::small();
    let limits = menu.setup.limits;
    let operation = wire::encode_op(3, KEY, Some(b"x")).unwrap();
    let mut port = ModelPort::default();
    let head = Head {
        incarnation: 7,
        installation: [0xaa; 16],
        last_saved: 3,
        frontier: 1,
        strict_frontier: 1,
        frontier_chain: [0xbb; 32],
    };
    assert_eq!(
        port.commit(&Batch {
            strict: true,
            head: Some(head.clone()),
            ..Batch::default()
        }),
        exact_sync_api::Commit::Applied
    );
    let batch = Batch {
        head: Some(Head {
            frontier: 2,
            ..head
        }),
        pending: [(3, Some(operation))].into(),
        position: Some((0, 7)),
        ..Batch::default()
    };
    assert_eq!(port.commit(&batch), exact_sync_api::Commit::Applied);
    assert!(port.flush());
    let mut owner = Owner::<Plain<0>, _>::open(port, 7, [0xaa; 16], limits).unwrap();
    assert_eq!(owner.certify(), Ok(3));
    let bytes = owner.request().unwrap();
    let port = owner.into_port();
    let stored = &port.contents().stored;
    let original = judge_request(stored, 1, limits, &bytes).unwrap();

    type Change = (&'static str, fn(&mut wire::Request));
    let changes: [Change; 6] = [
        ("incarnation", |request| request.incarnation = 0),
        ("installation", |request| request.installation = [0; 16]),
        ("base", |request| request.base = 0),
        ("acknowledged", |request| request.acknowledged = 0),
        ("first number", |request| request.first = 1),
        ("chain", |request| request.chain = [0; 32]),
    ];
    for (field, change) in changes {
        let mut request = original.clone();
        change(&mut request);
        let error = judge_request(stored, 1, limits, &wire::encode_request(&request)).unwrap_err();
        assert_eq!(error.sentence, REQUEST_CALL);
        assert!(error.detail.contains(field), "{error:?}");
    }
}

#[test]
fn non_ascii_keys_survive_replay() {
    let text = replay::<Plain<0>>(&restored_menu(), &[Event::Other(0)]);
    assert!(text.contains("abcdefghijklmé…"), "{text}");
    assert!(!text.contains("REFUSED"), "{text}");
}
