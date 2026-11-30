use std::{path::Path, rc::Rc};

use exact_store_api::{Durability, Refusal, StoreDirectory};
use exact_sync_api::{Availability, Dismissed, Edited, Handle, Installed, Poll, Written};
use exact_sync_client::notes;
use exact_sync_reference::{Limits, Server};
use exact_sync_writer::{Held, Posted, Reply, Work, Writer};

use super::{
    native, partition, recovery::draft, road::add, root, step, Call, LostCommit, Observed,
};

const ATTEMPT: [Call; 4] = [
    Call::Get,
    Call::GetMany,
    Call::Range,
    Call::Commit(Durability::Strict),
];
const FIRST: Handle = Handle {
    installation: [1; 16],
    number: 1,
};

fn launch<D: StoreDirectory>(
    directory: D,
    path: &Path,
) -> (Writer<'static, super::Directory<D>, usize>, Rc<Observed>) {
    let observed = Rc::new(Observed::default());
    let writer = Writer::launch(observed.directory(directory), path, partition(1)).unwrap();
    observed.take_calls();
    (writer, observed)
}

fn post<D: StoreDirectory>(writer: &mut Writer<'_, D, usize>, capability: usize, work: Work) {
    writer.post(Posted { capability, work });
}

fn write(title: &[u8]) -> Work {
    Work::Write {
        intent: add(title),
        edits: vec![draft(title)],
    }
}

fn ready<D: StoreDirectory>(writer: &mut Writer<'_, D, usize>, observed: &Observed) {
    assert!(matches!(
        step(writer, 0, Work::Certify),
        Reply::Certified(Availability::Ready)
    ));
    observed.take_calls();
}

fn busy(observed: &Observed, slices: &[bool]) {
    observed
        .refuse_commits
        .borrow_mut()
        .push_back(Refusal::Busy);
    observed
        .maintain_replies
        .replace(Some(slices.iter().copied().collect()));
}

fn first_busy_step<D: StoreDirectory>(writer: &mut Writer<'_, D, usize>) {
    assert!(
        writer.step().is_none(),
        "first busy attempt answered its capability"
    );
    assert!(writer.active(), "busy post was not kept active");
}

fn authority_without_reopen<D: StoreDirectory>(directory: D) {
    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    busy(&observed, &[false]);
    post(&mut writer, 1, write(b"once"));
    first_busy_step(&mut writer);
    let first = observed.take_calls();
    assert!(writer.recover().is_none());
    assert!(writer.active());
    assert!(
        observed.take_calls().is_empty(),
        "recovery touched an active call"
    );
    assert!(writer.step().is_none());
    assert_eq!(writer.step().unwrap().capability, 1);
    assert!(
        !first
            .into_iter()
            .chain(observed.take_calls())
            .any(|call| matches!(call, Call::Open(_) | Call::OpenNext)),
        "busy retry reopened the directory"
    );
    assert_eq!(writer.availability(), Availability::Ready);
    assert_eq!(writer.failure(), None);
}

fn same_image_and_batch<D: StoreDirectory>(directory: D) {
    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    let mut server = Server::start(1, Limits::V1, 0);
    server.register(FIRST.installation);
    step(&mut writer, 1, write(&[b'x'; 65]));
    let reply = server.request(&writer.request().unwrap());
    step(&mut writer, 2, Work::Install(reply));
    step(&mut writer, 3, write(b"pending"));
    let before = writer.writes().unwrap();
    let request = writer.request();
    let revision = writer.revision();
    assert_eq!(writer.poll(FIRST), Some(Ok(Poll::Refused(1))));
    assert_eq!(writer.waiting(), Some(1));

    observed.snapshot_commits.set(true);
    busy(&observed, &[false]);
    let intent = add(b"candidate");
    let (operation, key) = notes::encode_saved(&intent).unwrap();
    let handle = Handle { number: 3, ..FIRST };
    post(
        &mut writer,
        4,
        Work::Write {
            intent,
            edits: vec![draft(b"new device draft")],
        },
    );
    first_busy_step(&mut writer);
    assert_eq!(writer.writes(), Some(before.clone()));
    assert_eq!(writer.request(), request);
    assert_eq!(writer.revision(), revision);
    assert_eq!(writer.poll(handle), Some(Ok(Poll::NotSaved)));
    assert_eq!(writer.poll(FIRST), Some(Ok(Poll::Refused(1))));
    assert!(writer.step().is_none());

    let answer = writer.step().unwrap();
    assert_eq!(answer.capability, 4);
    assert_eq!(writer.revision(), revision + 1);
    assert!(
        matches!(answer.reply, Reply::Written(Written::Saved { handle: saved, key: issued }) if saved == handle && issued == key)
    );
    let after = writer.writes().unwrap();
    assert_eq!(&after[..before.len()], before);
    assert_eq!(after.last().unwrap().operation, operation);
    let commits = observed.commits.borrow();
    let [(first, before), (second, after)] = commits.as_slice() else {
        panic!("expected two strict attempts, got {}", commits.len());
    };
    assert_eq!(before, after, "busy changed stored bytes");
    assert_eq!(first, second, "retry changed the proposed batch");
    assert!(image_contains(
        &observed.committed_image.borrow(),
        b"new device draft"
    ));
}

fn strict_frontier<D: StoreDirectory>(directory: D) {
    use exact_sync_api::decode_head;

    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    let mut server = Server::start(1, Limits::V1, 0);
    server.register(FIRST.installation);
    step(&mut writer, 1, write(b"accepted"));
    let reply = server.request(&writer.request().unwrap());
    assert!(matches!(
        step(&mut writer, 2, Work::Install(reply)),
        Reply::Installed(Installed::Installed)
    ));
    assert_eq!(writer.waiting(), Some(0));
    observed.take_calls();
    let last_request = writer.request();
    let revision = writer.revision();

    observed.snapshot_commits.set(true);
    busy(&observed, &[false]);
    post(&mut writer, 3, Work::Edit(vec![draft(b"strict retry")]));
    first_busy_step(&mut writer);
    assert_eq!(writer.availability(), Availability::Ready);
    assert_eq!(writer.request(), last_request);
    assert_eq!(writer.revision(), revision);
    assert_eq!(writer.failure(), None);
    assert!(writer.step().is_none());
    assert!(matches!(
        writer.step().unwrap().reply,
        Reply::Edited(Edited::Edited)
    ));
    assert_ne!(writer.request(), last_request);
    let commits = observed.commits.borrow();
    let [(first, before), (_, after_busy)] = commits.as_slice() else {
        panic!("expected two attempts");
    };
    let held_head = |image: &super::Image| {
        image
            .iter()
            .filter_map(|(_, bytes)| decode_head(bytes).ok())
            .find(|head| head.incarnation == 1 && head.installation == FIRST.installation)
            .unwrap()
    };
    let old = held_head(before);
    assert_eq!((old.frontier, old.strict_frontier), (1, 0));
    assert_eq!(held_head(after_busy), old);
    let new = first
        .entries()
        .filter_map(|(_, bytes)| decode_head(bytes?).ok())
        .find(|head| head.incarnation == 1 && head.installation == FIRST.installation)
        .unwrap();
    assert_eq!((new.frontier, new.strict_frontier), (1, 1));
}

fn image_contains(image: &super::Image, bytes: &[u8]) -> bool {
    image
        .iter()
        .any(|(_, value)| value.windows(bytes.len()).any(|chunk| chunk == bytes))
}

fn each_kind<D: StoreDirectory>(directory: D) {
    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    observed.snapshot_commits.set(true);
    let mut server = Server::start(1, Limits::V1, 0);
    server.register(FIRST.installation);
    for kind in 0..5 {
        let work = match kind {
            0 => Work::Certify,
            1 => write(b"written draft"),
            2 => {
                let handle = Handle { number: 2, ..FIRST };
                step(&mut writer, 1, write(&[b'x'; 65]));
                let reply = server.request(&writer.request().unwrap());
                step(&mut writer, 2, Work::Install(reply));
                assert_eq!(writer.poll(handle), Some(Ok(Poll::Refused(1))));
                Work::Dismiss {
                    handle,
                    edits: vec![draft(b"dismissed draft")],
                }
            }
            3 => Work::Edit(vec![draft(b"edited draft")]),
            _ => {
                server.other(&notes::operation(0, b"remote", Some(b"installed")).unwrap());
                Work::Install(server.request(&writer.request().unwrap()))
            }
        };
        let availability = writer.availability();
        let revision = writer.revision();
        observed.take_calls();
        observed.commits.borrow_mut().clear();
        busy(&observed, &[false]);
        post(&mut writer, 20 + kind, work);
        first_busy_step(&mut writer);
        assert_eq!(writer.availability(), availability);
        assert_eq!(writer.revision(), revision);
        assert_eq!(writer.failure(), None);
        assert_eq!(writer.held(), None);
        assert!(writer.step().is_none());
        assert!(writer.active());
        let answer = writer.step().unwrap();
        assert!(!writer.active());
        assert_eq!(answer.capability, 20 + kind);
        assert!(matches!(
            (kind, answer.reply),
            (0, Reply::Certified(Availability::Ready))
                | (1, Reply::Written(Written::Saved { .. }))
                | (2, Reply::Dismissed(Dismissed::Dismissed))
                | (3, Reply::Edited(Edited::Edited))
                | (4, Reply::Installed(Installed::Installed))
        ));
        assert_eq!(writer.revision(), revision + 1);
        let commits = observed.commits.borrow();
        let [(first, _), (second, _)] = commits.as_slice() else {
            panic!("expected two attempts for kind {kind}");
        };
        assert_eq!(
            first, second,
            "retry changed the proposed batch for kind {kind}"
        );
        if let Some(expected_draft) = [
            None,
            Some(b"written draft".as_slice()),
            Some(b"dismissed draft"),
            Some(b"edited draft"),
            None,
        ][kind]
        {
            assert!(image_contains(
                &observed.committed_image.borrow(),
                expected_draft
            ));
        }
        observed.maintain_replies.replace(None);
        assert!(writer.step().is_none());
    }
}

fn one_unit<D: StoreDirectory>(directory: D) {
    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    for slices in [0, 1, 3] {
        if slices == 0 {
            observed.maintain_replies.replace(Some([false].into()));
            assert!(writer.step().is_none());
            assert!(!writer.owed());
            observed.take_calls();
            observed.fail_get.set(Some(Refusal::Busy));
        } else {
            busy(
                &observed,
                &vec![true; slices - 1]
                    .into_iter()
                    .chain([false])
                    .collect::<Vec<_>>(),
            );
        }
        post(&mut writer, 1, write(b"once"));
        first_busy_step(&mut writer);
        let expected = if slices == 0 {
            &[Call::Get][..]
        } else {
            &ATTEMPT
        };
        assert_eq!(observed.take_calls(), expected);
        for _ in 0..slices {
            assert!(writer.step().is_none());
            assert_eq!(observed.take_calls(), [Call::Maintain]);
        }
        assert_eq!(writer.step().unwrap().capability, 1);
        assert_eq!(observed.take_calls(), ATTEMPT);
    }
}

fn busy_twice<D: StoreDirectory>(directory: D) {
    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    busy(&observed, &[false]);
    observed
        .refuse_commits
        .borrow_mut()
        .push_back(Refusal::Busy);
    let revision = writer.revision();
    post(&mut writer, 1, write(b"busy twice"));
    first_busy_step(&mut writer);
    assert!(writer.step().is_none());
    let answer = writer.step().unwrap();
    assert_eq!(answer.capability, 1);
    assert!(matches!(answer.reply, Reply::Written(Written::Busy)));
    assert_eq!(writer.revision(), revision);
    assert_eq!(writer.availability(), Availability::Ready);
    assert_eq!(writer.waiting(), Some(0));
    assert_eq!(writer.poll(FIRST), Some(Ok(Poll::NotSaved)));
    observed.take_calls();
    assert!(matches!(
        step(&mut writer, 2, write(b"next")),
        Reply::Written(Written::Saved { handle: FIRST, .. })
    ));
    assert_eq!(observed.take_calls(), ATTEMPT);
}

fn bound<D: StoreDirectory>(directory: D) {
    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    busy(&observed, &[true; 28]);
    post(&mut writer, 1, write(b"busy"));
    first_busy_step(&mut writer);
    assert_eq!(observed.take_calls(), ATTEMPT);
    for _ in 1..28 {
        assert!(writer.step().is_none());
        assert_eq!(observed.take_calls(), [Call::Maintain]);
    }
    let answer = writer.step().unwrap();
    assert_eq!(answer.capability, 1);
    assert!(matches!(answer.reply, Reply::Written(Written::Busy)));
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(writer.owed());
    observed.refuse_maintain.set(Some(Refusal::Full));
    assert!(writer.step().is_none());
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(writer.owed());
    assert_eq!(writer.tending(), Some(Refusal::Full));

    observed
        .maintain_replies
        .replace(Some([true, false].into()));
    for owed in [true, false] {
        assert!(writer.step().is_none());
        assert_eq!(observed.take_calls(), [Call::Maintain]);
        assert_eq!(writer.owed(), owed);
        assert_eq!(writer.tending(), None);
    }
}

fn full_slice<D: StoreDirectory>(directory: D) {
    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    busy(&observed, &[false]);
    post(&mut writer, 1, write(b"full"));
    first_busy_step(&mut writer);
    observed.take_calls();
    observed.refuse_maintain.set(Some(Refusal::Full));
    let answer = writer.step().unwrap();
    assert_eq!(answer.capability, 1);
    assert!(matches!(answer.reply, Reply::Written(Written::Busy)));
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(writer.owed());
    assert_eq!(writer.tending(), Some(Refusal::Full));
    assert_eq!(writer.waiting(), Some(0));
}

fn failed_slice<D: StoreDirectory>(directory: D, superseded: bool) {
    use exact_collection_api::Refusal as CollectionRefusal;
    use exact_sync_api::{CallError, Failure};
    use exact_sync_device::Error;

    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    busy(&observed, &[false]);
    post(&mut writer, 1, write(b"absent"));
    first_busy_step(&mut writer);
    observed.take_calls();
    observed.fail_maintain.set(true);
    if superseded {
        observed.refuse_open.set(Some(Refusal::Superseded {
            requested: writer.epoch(),
            recorded: writer.epoch() + 1,
        }));
    }
    let answer = writer.step().expect("failed active slice must answer");
    assert_eq!(answer.capability, 1);
    assert!(matches!(
        answer.reply,
        Reply::Written(Written::StoreFailed(Failure::Commit(CallError::Store(
            Error::Collection(CollectionRefusal::HostFailure)
        ))))
    ));
    let calls = observed.take_calls();
    assert_eq!(
        calls.get(..2),
        Some([Call::Maintain, Call::Open(writer.epoch())].as_slice()),
        "a fenced slice must run recovery immediately"
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| matches!(call, Call::Open(_) | Call::OpenNext))
            .count(),
        1
    );
    assert_eq!(writer.retired(), superseded);
    if superseded {
        assert_eq!(
            writer.failure(),
            Some(Failure::Load(Error::Collection(
                CollectionRefusal::LostAuthority
            )))
        );
    } else {
        assert_eq!(writer.availability(), Availability::Ready);
        assert_eq!(writer.waiting(), Some(0));
        assert_eq!(writer.poll(FIRST), Some(Ok(Poll::NotSaved)));
    }
    assert_eq!(writer.held(), None);
    assert!(writer.step().is_none());
    assert!(writer.recover().is_none());
}

fn fenced_certification<D: StoreDirectory>(directory: D) {
    use exact_collection_api::Refusal as CollectionRefusal;
    use exact_sync_api::{CallError, Failure};
    use exact_sync_device::Error;

    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    busy(&observed, &[false]);
    post(&mut writer, 1, Work::Certify);
    first_busy_step(&mut writer);
    observed.take_calls();

    observed.fail_maintain.set(true);
    let answer = writer.step().expect("fenced certification must answer");
    assert_eq!(answer.capability, 1);
    assert!(matches!(
        answer.reply,
        Reply::Certified(Availability::Failed(cause)) if *cause == Failure::Certify(
            CallError::Store(Error::Collection(CollectionRefusal::HostFailure))
        )
    ));
    let calls = observed.take_calls();
    assert_eq!(
        calls.get(..2),
        Some([Call::Maintain, Call::Open(writer.epoch())].as_slice())
    );
    assert!(
        !calls.iter().any(|call| matches!(call, Call::Commit(_))),
        "recovery committed the refused certification"
    );
    assert_eq!(writer.availability(), Availability::Opened);
    assert!(!writer.active());
    assert_eq!(writer.held(), None);
    assert!(matches!(
        step(&mut writer, 2, Work::Certify),
        Reply::Certified(Availability::Ready)
    ));
}

fn lost_retry<D: StoreDirectory>(directory: D) {
    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    busy(&observed, &[false]);
    post(&mut writer, 1, write(b"lost"));
    first_busy_step(&mut writer);
    assert!(writer.step().is_none());

    observed.lose_commit.set(Some(LostCommit { applied: true }));
    observed.fail_open.set(true);
    assert!(writer.step().is_none());
    assert!(matches!(
        writer.held(),
        Some(Held::Write { handle: FIRST, .. })
    ));
    let answer = writer
        .recover()
        .expect("recovery settles the second attempt");
    assert_eq!(answer.capability, 1);
    assert!(matches!(
        answer.reply,
        Reply::Written(Written::Saved { handle: FIRST, .. })
    ));
    assert_eq!(writer.held(), None);
    assert!(writer.recover().is_none());
}

fn order_and_reads<D: StoreDirectory>(directory: D) {
    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    busy(&observed, &[true, false]);
    post(&mut writer, 1, write(b"first"));
    first_busy_step(&mut writer);
    for (capability, title) in [(2, b"second".as_slice()), (3, b"third"), (4, b"fourth")] {
        post(&mut writer, capability, write(title));
    }
    for before_slice in [true, true, false] {
        observed.take_calls();
        assert_eq!(writer.window(), Some(vec![]));
        assert_eq!(writer.writes(), Some(vec![]));
        assert_eq!(writer.waiting(), Some(0));
        assert_eq!(writer.poll(FIRST), Some(Ok(Poll::NotSaved)));
        assert!(observed.take_calls().is_empty());
        if before_slice {
            assert!(writer.step().is_none());
            assert_eq!(observed.take_calls(), [Call::Maintain]);
        }
    }
    for capability in 1..=4 {
        let answer = writer.step().unwrap();
        assert_eq!(answer.capability, capability);
        assert!(
            matches!(answer.reply, Reply::Written(Written::Saved { handle, .. }) if handle.number == capability as u64)
        );
        assert_eq!(observed.take_calls(), ATTEMPT);
    }
}

fn plain_write<D: StoreDirectory>(directory: D) {
    let root = root();
    let (mut writer, observed) = launch(directory, &root.path().join("notes"));
    ready(&mut writer, &observed);
    assert!(matches!(
        step(&mut writer, 1, write(b"plain")),
        Reply::Written(Written::Saved { handle: FIRST, .. })
    ));
    assert_eq!(observed.take_calls(), ATTEMPT);
}

macro_rules! directory_cases {
    ($directory:expr) => {
        use super::*;

        #[test]
        fn busy_keeps_authority() {
            authority_without_reopen($directory());
        }
        #[test]
        fn busy_preserves_image_and_batch() {
            same_image_and_batch($directory());
        }
        #[test]
        fn busy_keeps_the_strict_frontier() {
            strict_frontier($directory());
        }
        #[test]
        fn busy_defers_each_kind_of_call() {
            each_kind($directory());
        }
        #[test]
        fn busy_does_one_unit_per_step() {
            one_unit($directory());
        }
        #[test]
        fn busy_twice_is_definite() {
            busy_twice($directory());
        }
        #[test]
        fn busy_stops_at_slice_bound() {
            bound($directory());
        }
        #[test]
        fn busy_full_slice_keeps_debt() {
            full_slice($directory());
        }
        #[test]
        fn busy_failed_slice_recovers_and_answers() {
            failed_slice($directory(), false);
        }
        #[test]
        fn busy_retirement_answers_the_active_call() {
            failed_slice($directory(), true);
        }
        #[test]
        fn busy_fenced_certification_leaves_the_head_unsaved() {
            fenced_certification($directory());
        }
        #[test]
        fn busy_lost_retry_is_held() {
            lost_retry($directory());
        }
        #[test]
        fn busy_reads_and_fifo() {
            order_and_reads($directory());
        }
        #[test]
        fn plain_write_cost() {
            plain_write($directory());
        }
    };
}

mod file {
    directory_cases!(native);
}

mod sqlite {
    directory_cases!(|| exact_store_sqlite::SqliteDirectory);
}
