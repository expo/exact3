#[path = "fixture.rs"]
mod fixture;

use crate::Writer;
use exact_sync_api::Availability;
use fixture::{native, partition, root};

#[test]
fn grant_reopen_replaces_its_identifier() {
    let root = root();
    let mut writer =
        Writer::<_, ()>::launch(native(), &root.path().join("notes"), partition(1)).unwrap();
    let mut seen = vec![writer.grant.lease().id];
    for _ in 0..2 {
        writer.grant.lease().engine = None;
        assert!(writer.recover().is_none());
        assert_eq!(writer.availability(), Availability::Ready);
        let id = writer.grant.lease().id;
        assert!(
            !seen.contains(&id),
            "a reopened grant must have a new identifier"
        );
        seen.push(id);
    }
    println!("grant identifiers {seen:?}");
}

#[path = "store.rs"]
mod store;

use std::rc::Rc;

use crate::{Posted, Reply, Work};
use exact_store_api::{Durability, Refusal};
use exact_sync_api::{Edit, Edited};
use store::{Call, Observed};

fn certify(writer: &mut Writer<'_, impl exact_store_api::StoreDirectory, ()>) {
    writer.post(Posted {
        capability: (),
        work: Work::Certify,
    });
    assert!(matches!(
        writer.step().unwrap().reply,
        Reply::Certified(Availability::Ready)
    ));
}

fn post_edit(writer: &mut Writer<'_, impl exact_store_api::StoreDirectory, ()>) {
    writer.post(Posted {
        capability: (),
        work: Work::Edit(vec![Edit {
            key: b"draft".to_vec(),
            value: Some(b"value".to_vec()),
        }]),
    });
}

#[test]
fn idle_steps_pay_debt_from_a_busy_commit() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    while writer.owed() {
        assert!(writer.step().is_none());
    }
    observed.take_calls();

    observed
        .refuse_commits
        .borrow_mut()
        .extend([Refusal::Busy, Refusal::Busy]);
    observed
        .maintain_replies
        .replace(Some([false, false].into()));
    writer.post(Posted {
        capability: (),
        work: Work::Certify,
    });
    assert!(writer.step().is_none());
    assert!(writer.step().is_none());
    assert!(matches!(
        writer.step().unwrap().reply,
        Reply::Certified(Availability::Busy)
    ));
    assert_eq!(writer.availability(), Availability::Opened);
    assert_eq!(writer.failure(), None);
    let calls: Vec<_> = observed
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, Call::Commit(_) | Call::Maintain | Call::Open(_)))
        .collect();
    let commit = Call::Commit(Durability::Strict);
    assert_eq!(calls, [commit, Call::Maintain, commit]);
    assert!(writer.owed());

    assert!(writer.step().is_none());
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(!writer.owed());
    certify(&mut writer);
}

#[test]
fn a_busy_preparation_read_after_two_busy_commits_is_retried_once() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    certify(&mut writer);
    observed.take_calls();
    observed
        .refuse_commits
        .borrow_mut()
        .extend([Refusal::Busy, Refusal::Busy]);
    observed
        .maintain_replies
        .replace(Some([false, false].into()));
    post_edit(&mut writer);
    let commit = Call::Commit(Durability::Strict);
    for expected in [commit, Call::Maintain, commit, Call::Maintain] {
        let answer = writer.step();
        if let Some(answer) = answer {
            assert!(matches!(answer.reply, Reply::Edited(Edited::Busy)));
        }
        assert_eq!(observed.take_calls().last(), Some(&expected));
    }
    assert!(!writer.owed());

    observed.fail_get.set(Some(Refusal::Busy));
    post_edit(&mut writer);
    assert!(writer.step().is_none());
    assert!(writer.active());
    assert_eq!(observed.take_calls(), [Call::Get]);
    assert!(matches!(
        writer.step().unwrap().reply,
        Reply::Edited(Edited::Edited)
    ));
    assert_eq!(
        observed.take_calls(),
        [Call::Get, Call::GetMany, Call::Range, commit]
    );
    assert!(!writer.active());
}

#[test]
fn busy_commit_reapplies_when_the_last_allowed_slice_pays_the_debt() {
    use crate::BUSY_COMMIT_SLICE_LIMIT;

    let root = root();
    let observed = Rc::new(Observed::default());
    let mut writer = Writer::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    observed.take_calls();
    let mut replies = [true; BUSY_COMMIT_SLICE_LIMIT];
    replies[BUSY_COMMIT_SLICE_LIMIT - 1] = false;
    observed.maintain_replies.replace(Some(replies.into()));
    observed
        .refuse_commits
        .borrow_mut()
        .push_back(Refusal::Busy);
    writer.post(Posted {
        capability: (),
        work: Work::Certify,
    });
    assert!(writer.step().is_none());
    assert_eq!(
        observed.take_calls().last(),
        Some(&Call::Commit(Durability::Strict))
    );
    for _ in replies {
        assert!(writer.step().is_none());
        assert_eq!(observed.take_calls(), [Call::Maintain]);
    }
    assert!(!writer.owed());
    assert!(writer.active());
    assert!(matches!(
        writer.step().unwrap().reply,
        Reply::Certified(Availability::Ready)
    ));
}

#[test]
fn a_later_open_refusal_cannot_clear_retirement() {
    use exact_collection_api::Refusal as CollectionRefusal;

    let root = root();
    let observed = Rc::new(Observed::default());
    let writer = Writer::<_, ()>::launch(
        observed.directory(native()),
        &root.path().join("notes"),
        partition(1),
    )
    .unwrap();
    let mut lease = writer.grant.lease();
    lease.engine = None;
    let epoch = writer.epoch();
    observed.refuse_open.set(Some(Refusal::Superseded {
        requested: epoch,
        recorded: epoch + 1,
    }));
    assert_eq!(lease.reopen(), Err(CollectionRefusal::LostAuthority));
    assert!(lease.retired);

    observed.refuse_open.set(Some(Refusal::Full));
    assert_eq!(lease.reopen(), Err(CollectionRefusal::Full));
    assert!(lease.retired);
}
