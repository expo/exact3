use std::fmt::Debug;

use exact_sync_api::{
    Availability, Dismissed, Edit, Edited, Installed, Limits, Port, Session, Stopped, Written,
};
use exact_sync_client::ReferenceClient;
use exact_sync_search::{store::Fate, wire};

use super::road_driver::{
    add, add_at, assert_reads, caller_operation, draft, handle, refused_add, server, RoadStore,
    INCARNATION, INSTALLATION, LIMITS,
};

pub(super) const CHECK_LIMITS: Limits = Limits {
    pending: 64,
    ..LIMITS
};

pub(super) trait ChangedStore: RoadStore + Default {
    fn lose_next(&self, fate: Fate);
}

fn open<P: Port<Error: Debug + PartialEq>>(port: P) -> Session<ReferenceClient, P> {
    let mut host = Session::open(port, INCARNATION, INSTALLATION, CHECK_LIMITS);
    assert_eq!(host.certify(), Availability::Ready);
    host
}

fn wrong_peer_reply() -> Vec<u8> {
    wire::encode_response(&wire::Response {
        kind: wire::WHOLE,
        incarnation: INCARNATION + 1,
        installation: INSTALLATION,
        base: 0,
        position: 0,
        frontier: 0,
        acknowledged: 0,
        chain: wire::chain0(&INSTALLATION, INCARNATION + 1),
        images: vec![],
        outcomes: vec![],
    })
}

pub(super) fn latest_reply_sets_stop_reason<S: ChangedStore>() {
    let original = S::default();
    let mut origin = open(original.port());
    assert!(matches!(origin.write(&add(), &[]), Written::Saved { .. }));
    let copied = server().request(&origin.request().unwrap());
    let wrong = wrong_peer_reply();

    let reasons = [false, true].map(|copied_first| {
        let target = S::default();
        let mut host = open(target.port());
        let replies = [
            (wrong.as_slice(), Installed::WrongPeer),
            (copied.as_slice(), Installed::CopiedStore),
        ];
        let before = target.contents();
        [usize::from(copied_first), usize::from(!copied_first)].map(|index| {
            let (reply, answer) = &replies[index];
            assert_eq!(host.install(reply), *answer);
            assert_eq!(target.contents(), before);
            assert_eq!(host.request(), None);
            host.stopped()
        })
    });
    assert_eq!(
        reasons,
        [
            [Stopped::WrongPeer, Stopped::CopiedStore],
            [Stopped::CopiedStore, Stopped::WrongPeer],
        ],
        "latest reply must set the stop reason in either order"
    );
}

pub(super) fn write_and_dismiss_apply_edits_in_caller_order<S: ChangedStore>() {
    let store = S::default();
    let mut host = open(store.port());
    let write_edits = [draft(1), draft(2)];
    assert_eq!(
        host.write(&refused_add(1), &write_edits),
        Written::Saved {
            handle: handle(1),
            key: caller_operation(&refused_add(1)).0,
        }
    );
    let write_last = &write_edits[1];
    let after_write = store.contents().device_only.get(&write_last.key).cloned();
    let reply = server().request(&host.request().unwrap());
    assert_eq!(host.install(&reply), Installed::Installed);
    assert!(store.contents().stored.kept.contains_key(&1));

    let dismiss_edits = [draft(3), draft(4)];
    assert_eq!(
        host.dismiss(handle(1), &dismiss_edits),
        Dismissed::Dismissed
    );
    let dismiss_last = &dismiss_edits[1];
    let after = store.contents();
    assert_eq!(
        [
            after_write.as_ref(),
            after.device_only.get(&dismiss_last.key)
        ],
        [write_last.value.as_ref(), dismiss_last.value.as_ref()],
        "write and dismissal must store the caller's second edit"
    );
    assert!(after.stored.kept.is_empty());
}

pub(super) fn waiting_counts_five_and_sixty_four_undecided_actions<S: ChangedStore>() {
    let store = S::default();
    let mut host = open(store.port());
    let mut waiting = Vec::new();
    for number in 1..=64 {
        assert_eq!(
            host.write(&add_at(INSTALLATION, number), &[]),
            Written::Saved {
                handle: handle(number),
                key: Some(wire::note_key(&INSTALLATION, number)),
            }
        );
        if [5, 64].contains(&number) {
            let pending = store.contents().stored.pending.len() as u64;
            assert_eq!(pending, number);
            waiting.push(host.waiting());
        }
    }
    assert_eq!(waiting, [Some(5), Some(64)]);
}

pub(super) fn five_edits_reach_the_store_on_return_and_replay<S: ChangedStore>() {
    let edits: Vec<_> = (1..=5)
        .map(|value| Edit {
            key: vec![value],
            value: Some(vec![value * 2]),
        })
        .collect();
    let expected: exact_sync_api::Rows = edits
        .iter()
        .map(|edit| (edit.key.clone(), edit.value.clone().unwrap()))
        .collect();
    let rows = [Fate::Returned, Fate::NotAppliedLost, Fate::AppliedLost].map(|fate| {
        let store = S::default();
        let mut host = open(store.port());
        store.lose_next(fate);
        assert_eq!(host.edit(&edits), Edited::Edited, "{fate:?}");
        store.contents().device_only
    });
    assert_eq!(
        rows,
        std::array::from_fn(|_| expected.clone()),
        "returned and replayed edits must store all five caller values"
    );
}

pub(super) fn nothing_new_keeps_the_ports_pending_count<S: ChangedStore>() {
    let store = S::default();
    let mut host = open(store.port());
    let unchanged = server().request(&host.request().unwrap());
    assert!(matches!(host.write(&add(), &[]), Written::Saved { .. }));
    assert_eq!(host.install(&unchanged), Installed::NothingNew);
    let pending = store.contents().stored.pending.len() as u64;
    assert_eq!(pending, 1);
    assert_eq!(host.waiting(), Some(pending));
}

pub(super) fn wrong_peer_keeps_stored_writes_visible<S: ChangedStore>() {
    let store = S::default();
    let mut host = open(store.port());
    assert!(matches!(
        host.write(&refused_add(1), &[]),
        Written::Saved { .. }
    ));
    let reply = server().request(&host.request().unwrap());
    assert_eq!(host.install(&reply), Installed::Installed);
    assert!(matches!(
        host.write(&add_at(INSTALLATION, 2), &[]),
        Written::Saved { .. }
    ));
    assert_eq!(host.install(&wrong_peer_reply()), Installed::WrongPeer);
    let before = store.contents();
    assert_eq!(before.stored.kept.len(), 1);
    assert_eq!(before.stored.pending.len(), 1);
    assert_reads(&host, &before.stored);

    let intent = add_at(INSTALLATION, 3);
    let (key, operation) = caller_operation(&intent);
    assert_eq!(
        host.write(&intent, &[]),
        Written::Saved {
            handle: handle(3),
            key,
        }
    );
    let after = store.contents();
    assert_eq!(after.stored.pending.get(&3), Some(&operation));
    assert_reads(&host, &after.stored);
}

macro_rules! changed_session_checks {
    ($store:ty) => {
        #[test]
        fn latest_reply_sets_stop_reason() {
            super::session_changed::latest_reply_sets_stop_reason::<$store>();
        }
        #[test]
        fn write_and_dismiss_apply_edits_in_caller_order() {
            super::session_changed::write_and_dismiss_apply_edits_in_caller_order::<$store>();
        }
        #[test]
        fn waiting_counts_five_and_sixty_four_undecided_actions() {
            super::session_changed::waiting_counts_five_and_sixty_four_undecided_actions::<$store>(
            );
        }
        #[test]
        fn five_edits_reach_the_store_on_return_and_replay() {
            super::session_changed::five_edits_reach_the_store_on_return_and_replay::<$store>();
        }
        #[test]
        fn nothing_new_keeps_the_ports_pending_count() {
            super::session_changed::nothing_new_keeps_the_ports_pending_count::<$store>();
        }
        #[test]
        fn wrong_peer_keeps_stored_writes_visible() {
            super::session_changed::wrong_peer_keeps_stored_writes_visible::<$store>();
        }
    };
}
pub(super) use changed_session_checks;
