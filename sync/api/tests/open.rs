use exact_sync_api::{
    Batch, CallError, Commit, Core, Edit, Fork, Handle, Head, Installation, Intent, Limits,
    NotInstalled, NotSaved, Owner, Poll, Port, Saved, Stored, ViewRow, Write, WrongPeer,
};

#[derive(Clone, Debug)]
struct Memory {
    fail: bool,
    loads: usize,
    form: Stored,
}

impl Port for Memory {
    type Error = ();

    fn load(&mut self) -> Result<(Stored, bool), Self::Error> {
        self.loads += 1;
        if self.fail {
            return Err(());
        }
        Ok((self.form.clone(), self.form.head.is_some()))
    }

    fn commit(&mut self, batch: &Batch) -> Commit<Self::Error> {
        assert!(!batch.device_only.is_empty(), "open commits nothing");
        Commit::Failed(())
    }
}

impl Fork for Memory {
    fn fork(&self) -> Self {
        self.clone()
    }
}

struct CheckPeer;

impl Core for CheckPeer {
    fn open(_: &Stored, incarnation: u64) -> Result<(), WrongPeer> {
        if incarnation != 1 {
            return Err(WrongPeer);
        }
        Ok(())
    }

    fn certify(
        stored: &Stored,
        durable: bool,
        _: u64,
        _: Installation,
        _: Limits,
    ) -> Result<(u64, Option<Batch>), WrongPeer> {
        assert!(durable);
        Ok((stored.last_saved(), None))
    }
    fn act(_: &Stored, _: &Intent, _: &[Edit], _: Limits) -> Result<(Batch, Saved), NotSaved> {
        unreachable!()
    }
    fn dismiss(_: &Stored, _: Handle, _: &[Edit]) -> Option<Batch> {
        unreachable!()
    }
    fn install(_: &Stored, _: &[u8], _: Limits) -> Result<Batch, NotInstalled> {
        unreachable!()
    }
    fn poll(_: &Stored, _: Handle) -> Poll {
        unreachable!()
    }
    fn writes(_: &Stored) -> Vec<Write> {
        unreachable!()
    }
    fn window(_: &Stored, _: Limits) -> Vec<ViewRow> {
        unreachable!()
    }
    fn request(_: &Stored, _: Limits) -> Vec<u8> {
        unreachable!()
    }
}

const LIMITS: Limits = Limits {
    run: 1,
    kept: 1,
    rows: 1,
    gone: 1,
    pending: 1,
};

#[test]
fn a_refused_open_returns_the_loaded_port() {
    let port = Memory {
        fail: false,
        loads: 0,
        form: Stored::default(),
    };
    let Err((mut port, CallError::Refused(WrongPeer))) =
        Owner::<CheckPeer, _>::open(port, 2, [0; 16], LIMITS)
    else {
        panic!("wrong peer open must return its port")
    };
    assert_eq!(port.loads, 1);
    port.fail = true;
    let Err((mut port, CallError::Store(()))) =
        Owner::<CheckPeer, _>::open(port, 1, [0; 16], LIMITS)
    else {
        panic!("failed load must return its port")
    };
    assert_eq!(port.loads, 2);
    port.fail = false;
    let reopened = Owner::<CheckPeer, _>::open(port, 1, [0; 16], LIMITS).unwrap();
    assert_eq!(reopened.into_port().loads, 3);
}

#[test]
fn owner_with_a_cloneable_port_is_not_cloneable() {
    trait AmbiguousIfClone<Tag> {
        fn witness() {}
    }
    impl<T> AmbiguousIfClone<()> for T {}
    impl<T: Clone> AmbiguousIfClone<u8> for T {}
    <Owner<CheckPeer, Memory> as AmbiguousIfClone<_>>::witness();
}

#[test]
fn identity_includes_authority_certification_and_limits() {
    let installation = [8; 16];
    let port = Memory {
        fail: false,
        loads: 0,
        form: Stored {
            head: Some(Head {
                incarnation: 1,
                installation,
                last_saved: 0,
                frontier: 0,
                strict_frontier: 0,
                frontier_chain: [0; 32],
            }),
            ..Stored::default()
        },
    };
    let open = |limits| Owner::<CheckPeer, _>::open(port.fork(), 1, installation, limits).unwrap();
    let mut live = open(LIMITS);
    let mut fenced = open(LIMITS);
    let uncertified = open(LIMITS);
    let mut wider = open(Limits { rows: 2, ..LIMITS });
    for owner in [&mut live, &mut fenced, &mut wider] {
        assert_eq!(owner.certify(), Ok(0));
    }
    assert_eq!(live.identity(), fenced.identity());
    assert_eq!(
        fenced.edit(&[Edit {
            key: b"k".to_vec(),
            value: Some(b"v".to_vec()),
        }]),
        Err(CallError::Store(()))
    );
    assert_eq!(fenced.edit(&[]), Err(CallError::LostAuthority));
    assert_ne!(live.identity(), fenced.identity(), "lost authority");
    assert_ne!(live.identity(), uncertified.identity(), "certification");
    assert_ne!(live.identity(), wider.identity(), "limits");
    assert_eq!(live.into_port().form, fenced.into_port().form);
}

#[test]
fn identity_debug_omits_records() {
    let port = Memory {
        fail: false,
        loads: 0,
        form: Stored {
            position: 931257,
            confirmed: [(b"sample key".to_vec(), b"sample value".to_vec())].into(),
            ..Stored::default()
        },
    };
    let owner = Owner::<CheckPeer, _>::open(port, 1, [8; 16], LIMITS).unwrap();
    let identity = owner.identity();
    assert_eq!(format!("{identity:?}"), "OwnerIdentity");

    use std::hash::{Hash, Hasher};
    #[derive(Default)]
    struct Bytes(Vec<u8>);
    impl Hasher for Bytes {
        fn finish(&self) -> u64 {
            0
        }

        fn write(&mut self, bytes: &[u8]) {
            self.0.extend_from_slice(bytes);
        }
    }
    let mut bytes = Bytes::default();
    identity.hash(&mut bytes);
    assert_eq!(bytes.0.len(), 8, "hash exposes only a digest");
}
