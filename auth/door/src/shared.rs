//! The credential store as every session over it shares it (LLP 1172.009 E7, E15). The
//! committed login is the record itself: its revision is persisted with it and rises at every
//! write of the login, and every write holds the store's lease, whichever handle or process
//! writes it. A partition's commit and a request's hand-off to its carrier read that revision
//! under the same lease and hold the lease while they go on ([`Committed`]). A sign-out
//! through any handle over the same backing store, in this process or another, therefore
//! waits for them or stops them. A host wraps its store once in a [`SharedStore`] and hands
//! that one value to every door in the process; it holds the process's one open sign-in, so
//! two doors over it never run two at once.
use exact_auth_oauth::committed_revision;
use exact_secrets::{CredentialLease, LeasedBackend, SecretError, TypedBackend};
use std::sync::{Arc, Mutex, MutexGuard};

/// Why a hold of the committed login did not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unheld {
    /// The login was written since: its revision moved.
    Moved,
    /// Another holder has the lease.
    Busy,
    /// The record cannot be read.
    Unreadable,
}

/// The committed login, read under the store's lease from any thread.
pub trait Committed: Send + Sync {
    /// Run `then` holding the store's lease, when the committed login's revision is still
    /// `revision`. With `wait`, wait for another holder's lease as the store bounds it.
    fn holding(&self, revision: u64, wait: bool, then: &mut dyn FnMut()) -> Result<(), Unheld>;
}

/// The backing store, as a [`Committed`].
struct Backing<B>(Arc<B>);

impl<B: LeasedBackend + 'static> Committed for Backing<B> {
    fn holding(&self, revision: u64, wait: bool, then: &mut dyn FnMut()) -> Result<(), Unheld> {
        match wait {
            true => hold(self.0.lease(), revision, then),
            false => hold(self.0.try_lease(), revision, then),
        }
    }
}

fn hold(
    lease: Result<impl CredentialLease, SecretError>,
    revision: u64,
    then: &mut dyn FnMut(),
) -> Result<(), Unheld> {
    let lease = lease.map_err(|error| match error {
        SecretError::Busy => Unheld::Busy,
        _ => Unheld::Unreadable,
    })?;
    match committed_revision(&lease) {
        Ok(committed) if committed == revision => then(),
        Ok(_) => return Err(Unheld::Moved),
        Err(_) => return Err(Unheld::Unreadable),
    }
    drop(lease);
    Ok(())
}

/// The process's one open sign-in over a store.
#[derive(Debug, Default)]
pub(crate) struct Logins {
    sign_in: Mutex<Option<Reservation>>,
}

/// The open sign-in: its door, its attempt and the login revision it began under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Reservation {
    door: u128,
    attempt: u64,
    revision: u64,
}

impl Logins {
    fn reserved(&self) -> MutexGuard<'_, Option<Reservation>> {
        self.sign_in.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Take the store's one open sign-in for `door`'s `attempt`, under the committed login's
    /// `revision`. False while another door's sign-in is open under that login or a later
    /// one; one opened under an older login was revoked with it, and this one replaces it.
    pub(crate) fn reserve(&self, door: u128, attempt: u64, revision: u64) -> bool {
        let mut reserved = self.reserved();
        if reserved.is_some_and(|open| open.door != door && open.revision >= revision) {
            return false;
        }
        *reserved = Some(Reservation {
            door,
            attempt,
            revision,
        });
        true
    }

    /// Release `door`'s open sign-in, if it holds it.
    pub(crate) fn release(&self, door: u128) {
        let mut reserved = self.reserved();
        if reserved.is_some_and(|open| open.door == door) {
            *reserved = None;
        }
    }

    /// The login revision `door`'s `attempt` began under, while it is the open sign-in.
    pub(crate) fn admits(&self, door: u128, attempt: u64) -> Option<u64> {
        let open = (*self.reserved())?;
        ((open.door, open.attempt) == (door, attempt)).then_some(open.revision)
    }
}

/// A credential store shared by every session over it in this process.
pub struct SharedStore<B> {
    backend: Arc<B>,
    logins: Arc<Logins>,
}

impl<B> SharedStore<B> {
    pub fn new(backend: B) -> Self {
        let logins = Arc::default();
        let backend = Arc::new(backend);
        Self { backend, logins }
    }

    /// The store itself.
    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub(crate) fn logins(&self) -> &Arc<Logins> {
        &self.logins
    }
}

impl<B: LeasedBackend + 'static> SharedStore<B> {
    /// The committed login as a partition's writer, a request's hand-off and a token exchange
    /// read it, on any thread.
    pub fn committed(&self) -> Arc<dyn Committed> {
        Arc::new(Backing(self.backend.clone()))
    }
}

impl<B: TypedBackend> TypedBackend for SharedStore<B> {
    fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError> {
        self.backend.read_typed(name)
    }

    fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        self.backend.write_typed(name, value)
    }
}

impl<B: LeasedBackend> LeasedBackend for SharedStore<B> {
    fn lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        self.backend.lease()
    }

    fn try_lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        self.backend.try_lease()
    }
}
