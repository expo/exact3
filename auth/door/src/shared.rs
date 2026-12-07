//! The credential store as every session over it shares it (LLP 1172.009 E7, E15). The
//! committed login is the record itself: its revision is persisted with it, a sign-in or a
//! sign-out raises it and a refresh keeps it, and every write holds the store's lease,
//! whichever handle or process writes it. A partition's commit and a request's hand-off to its carrier read that revision
//! under the same lease and hold the lease while they go on ([`Committed`]). A sign-out
//! through any handle over the same backing store, in this process or another, therefore
//! waits for them or stops them. A host wraps its store once in a [`SharedStore`] and hands
//! that one value to every door in the process; it holds the process's one open sign-in, so
//! two doors over it never run two at once.
use exact_auth_oauth::Refreshed;
use exact_auth_oauth::{committed_revision, AuthError, Commit, Refresh, RefreshCompletion};
use exact_auth_oauth::{TokenResponse, TokenTransport};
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

/// A refresh of the committed login, run against the backing store from any thread.
pub(crate) trait Rotation: Send + Sync {
    fn run(
        &self,
        refresh: &Refresh,
        transport: &dyn TokenTransport,
    ) -> Result<Refreshed, AuthError>;
}

/// Refreshes over the backing store, and the answers it did not take. An answer the store
/// would not take is kept here, whatever became of the door that asked, holding its flight,
/// and the next refresh over the store commits it before it prepares another.
struct Rotating<B> {
    backend: Arc<B>,
    pending: Arc<Mutex<Vec<RefreshCompletion>>>,
}

impl<B: LeasedBackend + 'static> Rotation for Rotating<B> {
    fn run(
        &self,
        refresh: &Refresh,
        transport: &dyn TokenTransport,
    ) -> Result<Refreshed, AuthError> {
        let pending = std::mem::take(&mut *self.pending());
        if pending.is_empty() {
            return self.keep(refresh.run(&*self.backend, &Dyn(transport)));
        }
        let mut done = Ok(Refreshed::Superseded);
        for completion in pending {
            done = self.keep(completion.commit(&*self.backend));
        }
        done
    }
}

impl<B> Rotating<B> {
    fn pending(&self) -> MutexGuard<'_, Vec<RefreshCompletion>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What `commit` did, keeping an answer the store did not take for the next refresh.
    fn keep(&self, commit: Commit) -> Result<Refreshed, AuthError> {
        match commit {
            Commit::Done(done) => done,
            Commit::Again(error, completion) => {
                if unstored(error) {
                    self.pending().push(completion);
                }
                Err(error)
            }
        }
    }
}

/// Whether `error` says the store did not take a write that it may take later.
fn unstored(error: AuthError) -> bool {
    matches!(
        error,
        AuthError::StorageBusy
            | AuthError::Storage
            | AuthError::StorageUnavailable
            | AuthError::StorageIndeterminate
            | AuthError::Locked
    )
}

/// A transport as a trait object.
struct Dyn<'a>(&'a dyn TokenTransport);

impl TokenTransport for Dyn<'_> {
    fn exchange(&self, endpoint: &url::Url, form: &str) -> Result<TokenResponse, AuthError> {
        self.0.exchange(endpoint, form)
    }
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
    /// Refresh answers the store did not take, to commit at the next refresh over it.
    pending: Arc<Mutex<Vec<RefreshCompletion>>>,
}

impl<B> SharedStore<B> {
    pub fn new(backend: B) -> Self {
        let logins = Arc::default();
        let backend = Arc::new(backend);
        let pending = Arc::default();
        Self {
            backend,
            logins,
            pending,
        }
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

    /// The committed login's refresh, as a host's thread runs it.
    pub(crate) fn rotation(&self) -> Arc<dyn Rotation> {
        Arc::new(Rotating {
            backend: self.backend.clone(),
            pending: self.pending.clone(),
        })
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

    fn try_flight(&self, name: &str) -> Result<exact_secrets::Flight, SecretError> {
        self.backend.try_flight(name)
    }
}
