use std::rc::Rc;

use exact_collection::Engine;
use exact_collection_api::{Refusal as CollectionRefusal, Value};
use exact_store_api::{Refusal as StoreRefusal, StoreDirectory, MAX_BATCH_BYTES};
use exact_sync_api::{Availability, CallError, Edit, Edited, Failure, NotSaved, Written};
use exact_sync_device::Error;
use exact_sync_writer::{Reply, Work, Writer};

use super::{
    native, partition,
    recovery::{draft, stored_draft},
    road::add,
    root, step, Observed, CATALOG,
};

#[test]
fn two_device_only_points_on_one_key_use_the_last() {
    let root = root();
    let path = root.path().join("notes");
    let mut writer = Writer::launch(native(), &path, partition(1)).unwrap();
    assert!(matches!(
        step(&mut writer, 0, Work::Certify),
        Reply::Certified(Availability::Ready)
    ));
    assert!(matches!(
        step(
            &mut writer,
            1,
            Work::Edit(vec![draft(b"first"), draft(b"last")])
        ),
        Reply::Edited(Edited::Edited)
    ));
    assert!(writer.step().is_none());
    let epoch = writer.epoch();
    drop(writer);
    let engine =
        Engine::new_with_local_collections(&CATALOG, native().open(&path, epoch).unwrap()).unwrap();
    assert_eq!(
        stored_draft(&engine),
        Some(vec![
            Value::Bytes(b"draft".to_vec()),
            Value::Bytes(b"last".to_vec())
        ])
    );
}

fn write(title: &[u8], edits: Vec<Edit>) -> Work {
    Work::Write {
        intent: add(title),
        edits,
    }
}

#[test]
fn definite_write_refusals_answer_once_with_their_capability() {
    let root = root();
    let path = root.path().join("notes");
    let observed = Rc::new(Observed::default());
    let mut config = partition(1);
    config.limits.pending = 1;
    let mut writer = Writer::launch(observed.directory(native()), &path, config).unwrap();
    assert!(matches!(
        step(&mut writer, 0, Work::Certify),
        Reply::Certified(Availability::Ready)
    ));

    for (capability, work, expected) in [
        (
            1,
            write(&[0xff], vec![draft(b"invalid")]),
            Written::NotSaved(NotSaved::NotAnOperation),
        ),
        (
            2,
            write(b"large batch", vec![draft(&vec![1; MAX_BATCH_BYTES])]),
            Written::TooLarge,
        ),
        (
            3,
            write(b"store failure", vec![draft(b"failed")]),
            Written::StoreFailed(Failure::Commit(CallError::Store(Error::Collection(
                CollectionRefusal::Full,
            )))),
        ),
    ] {
        if capability == 3 {
            observed.fail_get.set(Some(StoreRefusal::Full));
        }
        let Reply::Written(answer) = step(&mut writer, capability, work) else {
            panic!("write {capability} should have a definite answer");
        };
        assert_eq!(answer, expected);
        assert!(writer.recover().is_none());
        assert!(writer.step().is_none());
        assert_eq!(writer.held(), None);
        assert_eq!(writer.writes(), Some(vec![]));
    }
    assert!(
        matches!(step(&mut writer, 4, write(b"saved", vec![])), Reply::Written(Written::Saved { handle, .. }) if handle.number == 1)
    );
    assert!(matches!(
        step(&mut writer, 5, write(b"too many", vec![draft(b"backlog")])),
        Reply::Written(Written::NotSaved(NotSaved::Full))
    ));
    assert!(writer.recover().is_none());
    assert!(writer.step().is_none());
    assert_eq!(writer.waiting(), Some(1));
    let epoch = writer.epoch();
    drop(writer);
    let engine =
        Engine::new_with_local_collections(&CATALOG, native().open(&path, epoch).unwrap()).unwrap();
    assert_eq!(stored_draft(&engine), None);
}
