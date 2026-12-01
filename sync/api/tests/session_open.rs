use std::cell::Cell;

use exact_sync_api::{
    Availability, Batch, CallError, Commit, Core, Edit, Failure, Handle, Head, Inadmissible,
    Installation, Installed, Intent, Limits, NotInstalled, NotSaved, Owner, Poll, Port, RowChanges,
    Saved, Session, Start, Stopped, Stored, ViewRow, Write, Written, WrongPeer,
};

const INSTALLATION: Installation = [1; 16];
const LIMITS: Limits = Limits {
    run: 1,
    kept: 1,
    rows: 1,
    gone: 1,
    pending: 1,
};

struct Store {
    image: Stored,
    bad_first_load: bool,
    failed_certifications: u8,
    unknown_at: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
enum Fault {
    Load,
    Commit,
}

impl Port for Store {
    type Error = Fault;

    fn load(&mut self) -> Result<(Stored, bool), Fault> {
        if std::mem::take(&mut self.bad_first_load) {
            return Err(Fault::Load);
        }
        Ok((self.image.clone(), self.image.head.is_some()))
    }

    fn commit(&mut self, batch: &Batch) -> Commit<Fault> {
        if let Some(left) = self.failed_certifications.checked_sub(1) {
            self.failed_certifications = left;
            return Commit::Failed(Fault::Commit);
        }
        self.image.apply_in_place(batch);
        if batch
            .position
            .is_some_and(|(_, next)| self.unknown_at == Some(next))
        {
            self.unknown_at = None;
            self.bad_first_load = true;
            return Commit::Unknown;
        }
        Commit::Applied
    }
}

thread_local! {
    static INSTALL_CALLS: Cell<u32> = const { Cell::new(0) };
}

struct TestCore;

impl Core for TestCore {
    fn open(stored: &Stored, incarnation: u64) -> Result<(), WrongPeer> {
        match &stored.head {
            Some(head) if head.incarnation != incarnation => Err(WrongPeer),
            _ => Ok(()),
        }
    }

    fn certify(
        stored: &Stored,
        durable: bool,
        incarnation: u64,
        installation: Installation,
        _: Limits,
    ) -> Result<(u64, Option<Batch>), WrongPeer> {
        Self::open(stored, incarnation)?;
        Ok((
            0,
            (!durable).then_some(Batch {
                strict: true,
                head: Some(Head {
                    incarnation,
                    installation,
                    last_saved: 0,
                    frontier: 0,
                    strict_frontier: 0,
                    frontier_chain: [0; 32],
                }),
                ..Batch::default()
            }),
        ))
    }

    fn act(_: &Stored, intent: &Intent, _: &[Edit], _: Limits) -> Result<(Batch, Saved), NotSaved> {
        match intent {
            Intent::Add { .. } => Err(NotSaved::NotAnOperation),
            Intent::Replace { .. } => Err(NotSaved::Full),
            Intent::Remove { .. } => Ok((
                Batch {
                    position: Some((0, 0)),
                    ..Batch::default()
                },
                (
                    Handle {
                        installation: INSTALLATION,
                        number: 1,
                    },
                    None,
                ),
            )),
            Intent::Append { .. } => unreachable!(),
        }
    }

    fn dismiss(_: &Stored, _: Handle, _: &[Edit]) -> Option<Batch> {
        None
    }

    fn install(stored: &Stored, reply: &[u8], _: Limits) -> Result<Batch, NotInstalled> {
        let next = match reply {
            b"advance" => 2,
            b"again" => 3,
            _ => return Err(NotInstalled::NotAReply),
        };
        INSTALL_CALLS.set(INSTALL_CALLS.get() + 1);
        if stored.position >= next {
            return Err(NotInstalled::NothingNew);
        }
        Ok(Batch {
            position: Some((stored.position, next)),
            confirmed: RowChanges::Edit(vec![Edit {
                key: b"b".to_vec(),
                value: Some(vec![next as u8]),
            }]),
            ..Batch::default()
        })
    }

    fn poll(_: &Stored, _: Handle) -> Poll {
        Poll::NotSaved
    }

    fn writes(_: &Stored) -> Vec<Write> {
        vec![]
    }

    fn window(stored: &Stored, _: Limits) -> Vec<ViewRow> {
        stored
            .confirmed
            .iter()
            .map(|(key, row)| ViewRow {
                key: key.clone(),
                row: row.clone(),
                pending: false,
            })
            .collect()
    }

    fn request(_: &Stored, _: Limits) -> Vec<u8> {
        vec![]
    }
}

#[test]
fn failed_openings_hold_the_same_non_clone_port_until_certified() {
    let port = Store {
        image: Stored::default(),
        bad_first_load: true,
        failed_certifications: 1,
        unknown_at: None,
    };
    let mut session = Session::<TestCore, _>::open(port, 1, INSTALLATION, LIMITS);
    assert_eq!(
        session.availability(),
        Availability::Failed(Failure::Load(Fault::Load).into())
    );
    let revision = session.revision();
    assert_eq!(
        session.recover(),
        Availability::Failed(Failure::Certify(CallError::Store(Fault::Commit)).into())
    );
    assert!(session.revision() > revision);
    assert_eq!(session.window(), None);
    assert_eq!(session.waiting(), None);
    assert_eq!(session.request(), None);
    assert!(session.settled().is_none());
    let revision = session.revision();
    assert_eq!(session.recover(), Availability::Ready);
    assert_eq!(session.revision(), revision + 2);
    assert_eq!(session.window(), Some(vec![]));
    assert_eq!(session.waiting(), Some(0));
    assert_eq!(session.stopped(), Stopped::No);
}

#[test]
fn write_refusals_and_invalid_batches_preserve_authority() {
    let port = Store {
        image: Stored::default(),
        bad_first_load: false,
        failed_certifications: 0,
        unknown_at: None,
    };
    let mut session = Session::<TestCore, _>::open(port, 1, INSTALLATION, LIMITS);
    assert_eq!(session.certify(), Availability::Ready);
    let revision = session.revision();
    assert_eq!(
        session.write(
            &Intent::Add {
                key: b"a".to_vec(),
                title: vec![]
            },
            &[]
        ),
        Written::NotSaved(NotSaved::NotAnOperation)
    );
    assert_eq!(
        session.write(
            &Intent::Replace {
                key: vec![],
                title: vec![]
            },
            &[]
        ),
        Written::NotSaved(NotSaved::Full)
    );
    assert_eq!(
        session.write(&Intent::Remove { key: vec![] }, &[]),
        Written::InvalidBatch(Inadmissible::Position {
            expected: 0,
            actual: 0,
            next: 0
        })
    );
    assert_eq!(session.revision(), revision);
    assert_eq!(session.availability(), Availability::Ready);
    assert_eq!(session.waiting(), Some(0));
}

// M11: dispatch the same reply to the core a second time after success.
#[test]
fn one_install_calls_core_once() {
    let port = Store {
        image: Stored::default(),
        bad_first_load: false,
        failed_certifications: 0,
        unknown_at: None,
    };
    let mut host = Session::<TestCore, _>::open(port, 1, INSTALLATION, LIMITS);
    assert_eq!(host.certify(), Availability::Ready);
    INSTALL_CALLS.set(0);
    assert_eq!(host.install(b"advance"), Installed::Installed);
    assert_eq!(INSTALL_CALLS.get(), 1);
}

#[test]
fn owner_reads_the_action_numbers_of_its_loaded_head() {
    let mut store = Store {
        image: Stored::default(),
        bad_first_load: false,
        failed_certifications: 0,
        unknown_at: None,
    };
    let mut owner = Owner::<TestCore, _>::open(store, 1, INSTALLATION, LIMITS)
        .map_err(|(_, error)| error)
        .unwrap();
    assert_eq!(owner.head_read(), None);
    assert_eq!(owner.certify(), Ok(0));
    let head = owner.head_read().unwrap();
    assert_eq!(
        (head.last_saved, head.frontier, head.strict_frontier),
        (0, 0, 0)
    );

    store = owner.into_port();
    let head = store.image.head.as_mut().unwrap();
    head.last_saved = 3;
    head.frontier = 2;
    head.strict_frontier = 1;
    let owner = Owner::<TestCore, _>::open(store, 1, INSTALLATION, LIMITS)
        .map_err(|(_, error)| error)
        .unwrap();
    let head = owner.head_read().unwrap();
    assert_eq!(
        (head.last_saved, head.frontier, head.strict_frontier),
        (3, 2, 1)
    );
}

const VIEW_LIMITS: Limits = Limits { rows: 3, ..LIMITS };

fn view_store() -> Store {
    Store {
        image: Stored {
            head: Some(Head {
                incarnation: 1,
                installation: INSTALLATION,
                last_saved: 0,
                frontier: 0,
                strict_frontier: 0,
                frontier_chain: [0; 32],
            }),
            confirmed: [(b"a".to_vec(), vec![0]), (b"c".to_vec(), vec![0])].into(),
            position: 1,
            ..Stored::default()
        },
        bad_first_load: false,
        failed_certifications: 0,
        unknown_at: Some(3),
    }
}

fn assert_read(
    stage: &str,
    window: Option<Vec<ViewRow>>,
    read: impl Fn(Start<'_>, usize) -> Option<Vec<ViewRow>>,
) {
    for start in [
        Start::Low,
        Start::At(b"b"),
        Start::After(b"a"),
        Start::After(b"b"),
    ] {
        for limit in [0, 1, usize::MAX] {
            let expected = window.as_ref().map(|rows| {
                rows.iter()
                    .filter(|row| match start {
                        Start::Low => true,
                        Start::At(key) => row.key.as_slice() >= key,
                        Start::After(key) => row.key.as_slice() > key,
                    })
                    .take(limit)
                    .cloned()
                    .collect()
            });
            assert_eq!(
                read(start, limit),
                expected,
                "{stage}: {start:?}, limit {limit}"
            );
        }
    }
}

#[test]
fn owner_read_uses_the_loaded_and_certified_views_while_it_has_authority() {
    let open = |port| {
        Owner::<TestCore, _>::open(port, 1, INSTALLATION, VIEW_LIMITS)
            .map_err(|(_, error)| error)
            .unwrap()
    };
    let mut owner = open(view_store());
    assert_eq!(owner.window(), Err(CallError::Uncertified));
    assert_read(
        "loaded",
        Some(owner.first_view().unwrap()),
        |start, limit| Some(owner.read(start, limit).unwrap()),
    );
    assert_eq!(owner.certify(), Ok(0));
    assert_read(
        "certified",
        Some(owner.window().unwrap()),
        |start, limit| Some(owner.read(start, limit).unwrap()),
    );
    assert_eq!(owner.install(b"advance"), Ok(()));
    let installed = owner.window().unwrap();
    assert_read("installed", Some(installed.clone()), |start, limit| {
        Some(owner.read(start, limit).unwrap())
    });

    let mut owner = open(owner.into_port());
    assert_eq!(owner.first_view(), Ok(installed.clone()));
    assert_read("relaunched", Some(installed), |start, limit| {
        Some(owner.read(start, limit).unwrap())
    });
    assert_eq!(owner.certify(), Ok(0));
    assert_eq!(owner.read(Start::After(b"c"), 1), Ok(vec![]));
    assert!(matches!(
        owner.install(b"again"),
        Err(CallError::Unknown { .. })
    ));
    assert_eq!(owner.window(), Err(CallError::LostAuthority));
    assert_eq!(owner.read(Start::Low, 1), owner.window());
    assert_eq!(
        owner.read(Start::After(b"c"), 1),
        Err(CallError::LostAuthority)
    );
    assert_eq!(owner.read(Start::At(b"b"), 0), owner.first_view());
}

#[test]
fn session_read_follows_the_window_through_install_hold_and_recovery() {
    let mut session = Session::<TestCore, _>::open(view_store(), 1, INSTALLATION, VIEW_LIMITS);
    let check = |session: &Session<TestCore, Store>, stage| {
        assert_read(stage, session.window(), |start, limit| {
            session.read(start, limit)
        });
    };
    check(&session, "loaded");
    assert_eq!(session.certify(), Availability::Ready);
    check(&session, "certified");
    assert_eq!(session.install(b"advance"), Installed::Installed);
    check(&session, "installed");
    assert_eq!(session.install(b"again"), Installed::Unsettled);
    assert_eq!(session.window(), None);
    check(&session, "held");
    assert_eq!(session.recover(), Availability::Ready);
    assert_eq!(session.window().unwrap()[1].row, [3]);
    check(&session, "reopened");
}
