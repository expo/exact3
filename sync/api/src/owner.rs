use std::collections::hash_map::DefaultHasher;
use std::convert::Infallible;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::sync::Arc;

use crate::{
    Batch, Edit, Handle, Inadmissible, Installation, Intent, Limits, NotInstalled, NotSaved, Poll,
    Start, Stored, ViewRow, Write,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrongPeer;

pub type Saved = (Handle, Option<Vec<u8>>);

/// The saved and decided action numbers in the owner's current head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeadRead {
    pub last_saved: u64,
    pub frontier: u64,
    pub strict_frontier: u64,
}

/// A collection's stateless client logic. An owner supplies its current typed records.
pub trait Core {
    fn open(stored: &Stored, incarnation: u64) -> Result<(), WrongPeer>;
    fn certify(
        stored: &Stored,
        durable: bool,
        incarnation: u64,
        installation: Installation,
        limits: Limits,
    ) -> Result<(u64, Option<Batch>), WrongPeer>;
    fn act(
        stored: &Stored,
        intent: &Intent,
        edits: &[Edit],
        limits: Limits,
    ) -> Result<(Batch, Saved), NotSaved>;
    fn dismiss(stored: &Stored, handle: Handle, edits: &[Edit]) -> Option<Batch>;
    fn install(stored: &Stored, reply: &[u8], limits: Limits) -> Result<Batch, NotInstalled>;
    fn poll(stored: &Stored, handle: Handle) -> Poll;
    fn writes(stored: &Stored) -> Vec<Write>;
    /// The whole folded view of a holding that keeps every row in memory.
    fn window(stored: &Stored, limits: Limits) -> Vec<ViewRow>;

    /// At most `limit` rows of the folded view in key order from `start`.
    fn read(stored: &Stored, start: Start<'_>, limit: usize, limits: Limits) -> Vec<ViewRow> {
        if limit == 0 {
            return Vec::new();
        }
        let rows = Self::window(stored, limits);
        let first = match start {
            Start::Low => 0,
            Start::At(key) => rows.partition_point(|row| row.key.as_slice() < key),
            Start::After(key) => rows.partition_point(|row| row.key.as_slice() <= key),
        };
        rows.into_iter().skip(first).take(limit).collect()
    }

    fn request(stored: &Stored, limits: Limits) -> Vec<u8>;
}

/// Runs one core call. An observer invokes the supplied call exactly once and
/// returns its answer unchanged.
pub trait CoreCalls: Clone {
    fn run<T>(&self, call: impl FnOnce() -> T) -> T;
}

#[derive(Clone, Copy)]
pub struct DirectCoreCalls;

impl CoreCalls for DirectCoreCalls {
    #[inline]
    fn run<T>(&self, call: impl FnOnce() -> T) -> T {
        call()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commit<E> {
    Applied,
    /// The store cannot hold this batch. No records changed, and an identical retry
    /// against the same store state would also be refused. The port remains usable.
    Refused,
    /// The store asks for maintenance before another attempt. No record changed,
    /// and the port and owner's authority stand.
    Busy,
    Failed(E),
    Unknown,
}

/// The collection's store. A failed commit leaves every record as it was. An applied
/// commit follows `Stored::apply` and applies device-only edits in the supplied order.
/// Whole replacements define the complete confirmed row set. An applied replacement
/// removes every stored confirmed row the batch omits.
/// Owners check `Stored::admit` before committing. `Refused` reports a storage bound
/// or an unrepresentable key in an admitted batch.
///
/// A port belongs to one opener. Once another opener commits to that store
/// after this port acquired it, all subsequent loads on this port fail.
pub trait Port {
    type Error;

    fn load(&mut self) -> Result<(Stored, bool), Self::Error>;
    fn commit(&mut self, batch: &Batch) -> Commit<Self::Error>;
}

pub trait Fork: Port {
    /// Returns an independent port. The ports share no mutable state, so later
    /// calls on either port cannot change what the other loads or answers.
    fn fork(&self) -> Self;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallError<E, R = Infallible> {
    LostAuthority,
    Uncertified,
    /// The port lost the result. An act carries its issued number and any new row key.
    Unknown {
        number: Option<u64>,
        key: Option<Vec<u8>>,
    },
    Store(E),
    Refused(R),
    /// The logic proposed a batch outside the port contract. The port was never called.
    InvalidBatch(Inadmissible),
    /// The port preserved the store, and this owner can still be used.
    TooLarge,
    /// The port declined the commit without writing or fencing the owner.
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotKept;

/// An owner holds an exclusive port and the form it opened, advanced only by applied
/// commits. Shared immutable records allow a hostless search to fork a simulated owner.
pub struct Owner<C, P, O = DirectCoreCalls> {
    port: P,
    stored: Arc<Stored>,
    incarnation: u64,
    installation: Installation,
    limits: Limits,
    durable: bool,
    certified: bool,
    lost: bool,
    core: PhantomData<fn() -> C>,
    calls: O,
}

impl<C, P: Port, O: CoreCalls> Owner<C, P, O> {
    pub fn fork(&self) -> Self
    where
        P: Fork,
    {
        Self {
            port: self.port.fork(),
            stored: self.stored.clone(),
            calls: self.calls.clone(),
            ..*self
        }
    }
}

impl<C: Core, P: Port> Owner<C, P> {
    /// Returns the port with the error if loading or checking the incarnation fails.
    pub fn open(
        port: P,
        incarnation: u64,
        installation: Installation,
        limits: Limits,
    ) -> Result<Self, (P, CallError<P::Error, WrongPeer>)> {
        Self::open_observed(port, incarnation, installation, limits, DirectCoreCalls)
    }
}

impl<C: Core, P: Port, O: CoreCalls> Owner<C, P, O> {
    /// Opens an owner whose logic calls run through the supplied observer.
    pub fn open_observed(
        mut port: P,
        incarnation: u64,
        installation: Installation,
        limits: Limits,
        calls: O,
    ) -> Result<Self, (P, CallError<P::Error, WrongPeer>)> {
        let (stored, durable) = match port.load() {
            Ok(loaded) => loaded,
            Err(error) => return Err((port, CallError::Store(error))),
        };
        if let Err(error) = calls.run(|| C::open(&stored, incarnation)) {
            return Err((port, CallError::Refused(error)));
        }
        Ok(Self {
            port,
            stored: Arc::new(stored),
            incarnation,
            installation,
            limits,
            durable,
            certified: false,
            lost: false,
            core: PhantomData,
            calls,
        })
    }

    pub fn into_port(self) -> P {
        self.port
    }

    /// The owner's records and answers' context, for comparing owners by value.
    pub fn identity(&self) -> OwnerIdentity {
        OwnerIdentity(IdentityRecords {
            stored: self.stored.clone(),
            incarnation: self.incarnation,
            installation: self.installation,
            limits: self.limits,
            durable: self.durable,
            certified: self.certified,
            lost: self.lost,
        })
    }

    /// The loaded head's scalars, or `None` before the first head exists.
    pub fn head_read(&self) -> Option<HeadRead> {
        self.stored.head.as_ref().map(|head| HeadRead {
            last_saved: head.last_saved,
            frontier: head.frontier,
            strict_frontier: head.strict_frontier,
        })
    }

    pub(crate) fn saved_handle(&self, number: u64) -> Option<Handle> {
        self.stored.head.as_ref().map(|head| Handle {
            installation: head.installation,
            number,
        })
    }

    /// The whole folded view of the loaded in-memory holding, before or after certification.
    pub fn first_view(&self) -> Result<Vec<ViewRow>, CallError<P::Error>> {
        self.check(false)?;
        Ok(self.calls.run(|| C::window(&self.stored, self.limits)))
    }

    pub fn certify(&mut self) -> Result<u64, CallError<P::Error, WrongPeer>> {
        self.certify_with_commit().map(|(last, _)| last)
    }

    pub(crate) fn certify_with_commit(
        &mut self,
    ) -> Result<(u64, bool), CallError<P::Error, WrongPeer>> {
        self.check(false)?;
        if self.certified {
            return Ok((self.stored.last_saved(), false));
        }
        let (last, batch) = self
            .calls
            .run(|| {
                C::certify(
                    &self.stored,
                    self.durable,
                    self.incarnation,
                    self.installation,
                    self.limits,
                )
            })
            .map_err(CallError::Refused)?;
        if let Some(batch) = &batch {
            self.commit(batch)?;
        }
        self.certified = true;
        Ok((last, batch.is_some()))
    }

    pub fn act(
        &mut self,
        intent: &Intent,
        edits: &[Edit],
    ) -> Result<Saved, CallError<P::Error, NotSaved>> {
        self.check(true)?;
        let (batch, (handle, key)) = self
            .calls
            .run(|| C::act(&self.stored, intent, edits, self.limits))
            .map_err(CallError::Refused)?;
        match self.commit(&batch) {
            Ok(()) => Ok((handle, key)),
            Err(CallError::Unknown { .. }) => Err(CallError::Unknown {
                number: Some(handle.number),
                key,
            }),
            Err(error) => Err(error),
        }
    }

    pub fn dismiss(
        &mut self,
        handle: Handle,
        edits: &[Edit],
    ) -> Result<(), CallError<P::Error, NotKept>> {
        self.check(true)?;
        let batch = self
            .calls
            .run(|| C::dismiss(&self.stored, handle, edits))
            .ok_or(CallError::Refused(NotKept))?;
        self.commit(&batch)
    }

    pub fn install(&mut self, reply: &[u8]) -> Result<(), CallError<P::Error, NotInstalled>> {
        self.check(true)?;
        let batch = self
            .calls
            .run(|| C::install(&self.stored, reply, self.limits))
            .map_err(CallError::Refused)?;
        self.commit(&batch)
    }

    pub fn edit(&mut self, edits: &[Edit]) -> Result<(), CallError<P::Error>> {
        self.check(true)?;
        if edits.is_empty() {
            return Ok(());
        }
        self.commit(&Batch {
            strict: true,
            head: self.stored.head_for_strict_batch(),
            device_only: edits.to_vec(),
            ..Batch::default()
        })
    }

    pub fn poll(&self, handle: Handle) -> Result<Poll, CallError<P::Error>> {
        self.check(true)?;
        Ok(self.calls.run(|| C::poll(&self.stored, handle)))
    }

    pub fn writes(&self) -> Result<Vec<Write>, CallError<P::Error>> {
        self.check(true)?;
        Ok(self.calls.run(|| C::writes(&self.stored)))
    }

    /// The whole folded view of the certified in-memory holding.
    pub fn window(&self) -> Result<Vec<ViewRow>, CallError<P::Error>> {
        self.check(true)?;
        Ok(self.calls.run(|| C::window(&self.stored, self.limits)))
    }

    /// A slice of the loaded or certified view while this owner has authority.
    pub fn read(
        &self,
        start: Start<'_>,
        limit: usize,
    ) -> Result<Vec<ViewRow>, CallError<P::Error>> {
        self.check(false)?;
        Ok(self
            .calls
            .run(|| C::read(&self.stored, start, limit, self.limits)))
    }

    pub fn request(&self) -> Result<Vec<u8>, CallError<P::Error>> {
        self.check(true)?;
        Ok(self.calls.run(|| C::request(&self.stored, self.limits)))
    }

    fn check<R>(&self, needs_certification: bool) -> Result<(), CallError<P::Error, R>> {
        if self.lost {
            Err(CallError::LostAuthority)
        } else if needs_certification && !self.certified {
            Err(CallError::Uncertified)
        } else {
            Ok(())
        }
    }

    fn commit<R>(&mut self, batch: &Batch) -> Result<(), CallError<P::Error, R>> {
        self.stored
            .admit(batch, self.limits)
            .map_err(CallError::InvalidBatch)?;
        match self.port.commit(batch) {
            Commit::Applied => {
                Arc::make_mut(&mut self.stored).apply_in_place(batch);
                Ok(())
            }
            Commit::Refused => Err(CallError::TooLarge),
            Commit::Busy => Err(CallError::Busy),
            Commit::Failed(error) => {
                self.lost = true;
                Err(CallError::Store(error))
            }
            Commit::Unknown => {
                self.lost = true;
                Err(CallError::Unknown {
                    number: None,
                    key: None,
                })
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct OwnerIdentity(IdentityRecords);

#[derive(Clone, PartialEq, Eq, Hash)]
struct IdentityRecords {
    stored: Arc<Stored>,
    incarnation: u64,
    installation: Installation,
    limits: Limits,
    durable: bool,
    certified: bool,
    lost: bool,
}

impl Hash for OwnerIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // A caller-supplied hasher receives only the digest of the opaque identity.
        let mut digest = DefaultHasher::new();
        self.0.hash(&mut digest);
        state.write_u64(digest.finish());
    }
}

impl std::fmt::Debug for OwnerIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OwnerIdentity")
    }
}
