use std::{cell::Cell, rc::Rc};

use exact_collection_api::Refusal;
use exact_store_memory::{Directories, Memory};
use exact_sync_api::{
    Availability, Dismissed, Edit, Edited, Failure, Handle, Installed, Intent, Port, Session,
    Written,
};
use exact_sync_client::ReferenceClient;
use exact_sync_device::{DevicePort, Error};
use exact_sync_search::store::Fate;
use exact_sync_search::wire;

use crate::{
    faults::FaultStore,
    support::{
        memory, memory_device, open_memory, server, snapshot, CollectionOn, Device, BINDING,
        INCARNATION, INSTALLATION, LIMITS,
    },
};

type Host = Session<ReferenceClient, Device<FaultStore<Memory>>>;

fn start<P: Port>(port: P) -> Session<ReferenceClient, P>
where
    P::Error: std::fmt::Debug + PartialEq,
{
    let mut host = Session::open(port, INCARNATION, INSTALLATION, LIMITS);
    assert_eq!(host.availability(), Availability::Opened);
    assert_eq!(host.certify(), Availability::Ready);
    host
}

fn first(dirs: &Rc<Directories>) -> (Host, Rc<Cell<Fate>>, Rc<Cell<bool>>) {
    let dirs = Rc::clone(dirs);
    let fate = Rc::new(Cell::new(Fate::Returned));
    let paused = Rc::new(Cell::new(false));
    let read_paused = Rc::clone(&paused);
    let next_fate = Rc::clone(&fate);
    let collection = CollectionOn::new(FaultStore {
        store: memory(&dirs, 1),
        fate: Rc::clone(&fate),
    })
    .with_opener(move || {
        if read_paused.get() {
            return Err(Refusal::Busy);
        }
        Ok(FaultStore {
            store: open_memory(&dirs, 1)?,
            fate: Rc::clone(&next_fate),
        })
    });
    (
        start(DevicePort::new(collection, BINDING, LIMITS)),
        fate,
        paused,
    )
}

fn draft(byte: u8) -> Edit {
    Edit {
        key: b"draft".to_vec(),
        value: Some(vec![byte]),
    }
}

fn add(title: &[u8]) -> Intent {
    Intent::Add {
        key: title.to_vec(),
        title: title.to_vec(),
    }
}

fn assert_superseded(dirs: &Rc<Directories>, first: &mut Host, paused: &Cell<bool>) {
    assert_eq!(
        first.failure(),
        Some(&Failure::Load(Error::Collection(Refusal::Busy)))
    );
    let observer = memory(dirs, 2);
    let before = snapshot(&observer);
    paused.set(false);
    for _ in 0..2 {
        assert_eq!(first.recover(), Availability::Unsettled);
        assert_eq!(
            first.failure(),
            Some(&Failure::Load(Error::Collection(Refusal::LostAuthority)))
        );
        assert_eq!(first.settled(), None);
        assert_eq!(first.window(), None);
        assert_eq!(first.request(), None);
        assert_eq!(
            first.write(&add(b"third"), &[]),
            Written::Unavailable(Availability::Unsettled)
        );
        assert_eq!(snapshot(&observer), before);
    }
}

fn assert_second_draft(dirs: &Rc<Directories>) {
    assert_eq!(
        memory_device(dirs, 2)
            .into_inner()
            .drafts(&[b"draft".to_vec()].into()),
        [(b"draft".to_vec(), vec![2])].into()
    );
}

#[test]
fn session_device_handoff_write() {
    let dirs = Rc::new(Directories::default());
    let (mut first, fate, paused) = first(&dirs);
    fate.set(Fate::NotAppliedLost);
    paused.set(true);
    assert_eq!(
        first.write(&add(b"first"), &[draft(1)]),
        Written::Unsettled { number: 1 }
    );

    let mut second = start(memory_device(&dirs, 2));
    let key = b"second".to_vec();
    assert_eq!(
        second.write(&add(b"second"), &[draft(2)]),
        Written::Saved {
            handle: Handle {
                installation: INSTALLATION,
                number: 1
            },
            key: Some(key.clone()),
        }
    );
    drop(second);
    assert_superseded(&dirs, &mut first, &paused);
    let (stored, _) = memory_device(&dirs, 2).load().unwrap();
    assert_eq!(
        stored.pending,
        [(1, wire::encode_op(0, &key, Some(b"second")).unwrap())].into()
    );
    assert_second_draft(&dirs);
}

#[test]
fn session_device_handoff_dismiss() {
    let dirs = Rc::new(Directories::default());
    let (mut first, fate, paused) = first(&dirs);
    let Written::Saved { handle, .. } = first.write(
        &Intent::Replace {
            key: b"missing".to_vec(),
            title: b"title".to_vec(),
        },
        &[],
    ) else {
        panic!("the server decides the operation");
    };
    let reply = server().request(&first.request().unwrap());
    assert_eq!(first.install(&reply), Installed::Installed);
    assert_eq!(first.writes().unwrap()[0].refused, Some(2));

    fate.set(Fate::NotAppliedLost);
    paused.set(true);
    assert_eq!(first.dismiss(handle, &[draft(1)]), Dismissed::Unsettled);
    let mut second = start(memory_device(&dirs, 2));
    assert_eq!(second.dismiss(handle, &[draft(2)]), Dismissed::Dismissed);
    drop(second);

    assert_superseded(&dirs, &mut first, &paused);
    let (stored, _) = memory_device(&dirs, 2).load().unwrap();
    assert!(stored.kept.is_empty());
    assert_eq!(stored.frontier(), 1);
    assert_second_draft(&dirs);
}

#[test]
fn session_device_handoff_edit() {
    let dirs = Rc::new(Directories::default());
    let (mut first, fate, paused) = first(&dirs);
    fate.set(Fate::AppliedLost);
    paused.set(true);
    assert_eq!(first.edit(&[draft(1)]), Edited::Unsettled);

    let port = memory_device(&dirs, 2);
    assert_eq!(
        port.into_inner().drafts(&[b"draft".to_vec()].into()),
        [(b"draft".to_vec(), vec![1])].into()
    );
    let mut second = start(memory_device(&dirs, 2));
    assert_eq!(second.edit(&[draft(2)]), Edited::Edited);
    drop(second);

    assert_superseded(&dirs, &mut first, &paused);
    assert_second_draft(&dirs);
}

#[test]
fn session_device_recovers_a_lost_save_at_its_own_epoch() {
    let dirs = Rc::new(Directories::default());
    let (mut host, fate, _) = first(&dirs);
    fate.set(Fate::AppliedLost);
    assert_eq!(
        host.write(&add(b"first"), &[draft(1)]),
        Written::Saved {
            handle: Handle {
                installation: INSTALLATION,
                number: 1
            },
            key: Some(b"first".to_vec()),
        }
    );
    assert_eq!(host.availability(), Availability::Ready);
}
