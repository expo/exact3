//! One host's certified session over a synced collection (LLP 1203.000 §6.1).

use std::sync::Arc;

use crate::{
    CallError, Core, Edit, Handle, Inadmissible, Installation, Intent, Limits, NotInstalled,
    NotKept, NotSaved, Owner, Poll, Port, Start, ViewRow, Write, WrongPeer,
};

const WRONG_PEER_REASON: u8 = 2; // LLP 1203.000 §5.2 refusal packet.

/// The step that failed and the cause returned by the owner or port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure<E> {
    Load(E),
    WrongPeer,
    Certify(CallError<E, WrongPeer>),
    Commit(CallError<E>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Availability<E> {
    /// The port loaded and the stored view is available before certification.
    Opened,
    /// A certification attempt was refused as busy. Availability remains opened.
    Busy,
    /// The current owner is certified.
    Ready,
    /// A commit lost its result and the call is still awaiting recovery.
    Unsettled,
    /// The latest store step failed, with no pending call to settle.
    Failed(Arc<Failure<E>>),
}

impl<E> Clone for Availability<E> {
    fn clone(&self) -> Self {
        match self {
            Self::Opened => Self::Opened,
            Self::Busy => Self::Busy,
            Self::Ready => Self::Ready,
            Self::Unsettled => Self::Unsettled,
            Self::Failed(cause) => Self::Failed(Arc::clone(cause)),
        }
    }
}

/// The reply's stop reason. A stopped session suppresses requests and still serves local calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    No,
    WrongPeer,
    CopiedStore,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Written<E> {
    Saved {
        handle: Handle,
        key: Option<Vec<u8>>,
    },
    NotSaved(NotSaved),
    NotApplied,
    TooLarge,
    Busy,
    InvalidBatch(Inadmissible),
    StoreFailed(Failure<E>),
    Unsettled {
        number: u64,
    },
    Unavailable(Availability<E>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dismissed<E> {
    Dismissed,
    NotKept,
    NotApplied,
    TooLarge,
    Busy,
    InvalidBatch(Inadmissible),
    StoreFailed(Failure<E>),
    Unsettled,
    Unavailable(Availability<E>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edited<E> {
    Edited,
    TooLarge,
    Busy,
    InvalidBatch(Inadmissible),
    StoreFailed(Failure<E>),
    Unsettled,
    Unavailable(Availability<E>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installed<E> {
    Installed,
    NothingNew,
    NotAReply,
    RefusedByServer(u8),
    WrongPeer,
    CopiedStore,
    TooLarge,
    Busy,
    InvalidBatch(Inadmissible),
    StoreFailed(Failure<E>),
    Unsettled,
    /// The store is certified again and its reads describe the installed state.
    Reopened,
    Unavailable(Availability<E>),
}

pub(crate) enum InstallEffect {
    Progress,
    Idle,
    Retry,
    Stop(Stopped),
}

impl<E> Installed<E> {
    pub(crate) fn effect(&self) -> InstallEffect {
        match self {
            Self::Installed | Self::Reopened => InstallEffect::Progress,
            Self::NothingNew => InstallEffect::Idle,
            Self::WrongPeer | Self::RefusedByServer(WRONG_PEER_REASON) => {
                InstallEffect::Stop(Stopped::WrongPeer)
            }
            Self::CopiedStore => InstallEffect::Stop(Stopped::CopiedStore),
            Self::NotAReply
            | Self::RefusedByServer(_)
            | Self::TooLarge
            | Self::Busy
            | Self::InvalidBatch(_)
            | Self::StoreFailed(_)
            | Self::Unsettled
            | Self::Unavailable(_) => InstallEffect::Retry,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settlement<E> {
    Write(Written<E>),
    Dismiss(Dismissed<E>),
    Edit(Edited<E>),
}

enum Pending {
    Write { number: u64, key: Option<Vec<u8>> },
    Dismiss(Handle),
    Edit(Vec<Edit>),
    Install,
}

enum Store<C, P> {
    Closed(P),
    Opened(Owner<C, P>),
    Ready(Owner<C, P>),
}

/// One host's lifetime driving a store. The host carries the request and reply bytes.
pub struct Session<C: Core, P: Port> {
    store: Option<Store<C, P>>,
    incarnation: u64,
    installation: Installation,
    limits: Limits,
    revision: u64,
    pending: Option<Pending>,
    settled: Option<Settlement<P::Error>>,
    failure: Option<Arc<Failure<P::Error>>>,
    stopped: Stopped,
    recovery_busy: bool,
}

impl<C: Core, P: Port> Session<C, P> {
    /// Loads the stored view. Call `certify` before serving writes or exchanges.
    pub fn open(port: P, incarnation: u64, installation: Installation, limits: Limits) -> Self {
        let mut session = Self {
            store: Some(Store::Closed(port)),
            incarnation,
            installation,
            limits,
            revision: 0,
            pending: None,
            settled: None,
            failure: None,
            stopped: Stopped::No,
            recovery_busy: false,
        };
        session.load();
        session
    }

    pub fn availability(&self) -> Availability<P::Error> {
        if self.pending.is_some() {
            return Availability::Unsettled;
        }
        match &self.store {
            Some(Store::Ready(_)) => Availability::Ready,
            Some(Store::Opened(_)) => Availability::Opened,
            _ => Availability::Failed(Arc::clone(
                self.failure.as_ref().expect("closed store has a cause"),
            )),
        }
    }

    /// The cause of the current failure or paused recovery.
    pub fn failure(&self) -> Option<&Failure<P::Error>> {
        self.failure.as_deref()
    }

    /// Certifies the image loaded by `open`. A busy attempt leaves the loaded
    /// owner available for another attempt. Use `recover` after a failure.
    pub fn certify(&mut self) -> Availability<P::Error> {
        if self.pending.is_none() && matches!(self.store, Some(Store::Opened(_))) {
            let revision = self.revision();
            if matches!(self.certify_opened(), Err(CallError::Busy)) {
                return Availability::Busy;
            }
            self.recovery_busy = false;
            if self.revision() == revision {
                self.advance();
            }
        }
        self.availability()
    }

    pub fn stopped(&self) -> Stopped {
        self.stopped
    }

    /// Opens and certifies the store, then settles any pending call. If recovery
    /// was refused as busy, continues with the owner that kept its authority.
    pub fn recover(&mut self) -> Availability<P::Error> {
        let last = if std::mem::take(&mut self.recovery_busy) {
            match &self.store {
                Some(Store::Ready(owner)) => owner.head_read().map(|head| head.last_saved),
                _ => self.resume_certification(),
            }
        } else {
            self.reopen()
        };
        if let Some(last) = last {
            if let Some(pending) = self.pending.take() {
                self.settled = self.settle(pending, last);
            }
        }
        self.availability()
    }

    /// Starts recovery with a fresh load after a host operation fenced the port.
    pub fn recover_after_fence(&mut self) -> Availability<P::Error> {
        self.recovery_busy = false;
        self.recover()
    }

    /// Reloads the port after fencing and leaves the new owner uncertified.
    pub fn reload_after_fence(&mut self) -> Availability<P::Error> {
        self.load();
        self.availability()
    }

    /// The last recovery round stopped at a definitely declined certification or
    /// replay. Its live port can be tended before another recovery round.
    pub fn recovery_busy(&self) -> bool {
        self.recovery_busy
    }

    /// The outcome of the last call deferred to recovery, until another call is deferred.
    /// A recovered install is visible through the reads.
    pub fn settled(&self) -> Option<&Settlement<P::Error>> {
        self.settled.as_ref()
    }

    /// Saves an action and the device-only edits in one batch.
    ///
    /// | Owner answer | Session answer |
    /// | --- | --- |
    /// | Saved | `Saved` with the issued handle and key |
    /// | Refused | `NotSaved` with the owner's reason |
    /// | Busy | `Busy`, with the owner and session unchanged |
    /// | TooLarge, InvalidBatch | `TooLarge`, `InvalidBatch` respectively, with the owner retained |
    /// | Store, LostAuthority, Uncertified | Reopen once, then return `StoreFailed` with the commit cause |
    /// | Unknown with number and optional key | Reopen. `Saved` with the handle and key if certified L ≥ number, `NotApplied` if L is below it, or `Unsettled` if reopening fails |
    ///
    /// Without a certified owner, returns `Unavailable` without calling the port.
    pub fn write(&mut self, intent: &Intent, edits: &[Edit]) -> Written<P::Error> {
        let Some(owner) = self.begin_call() else {
            return Written::Unavailable(self.availability());
        };
        match owner.act(intent, edits) {
            Ok((handle, key)) => {
                self.advance();
                Written::Saved { handle, key }
            }
            Err(CallError::Refused(reason)) => Written::NotSaved(reason),
            Err(CallError::TooLarge) => Written::TooLarge,
            Err(CallError::Busy) => Written::Busy,
            Err(CallError::InvalidBatch(reason)) => Written::InvalidBatch(reason),
            Err(CallError::Unknown {
                number: Some(number),
                key,
            }) => match self.after_unknown(Pending::Write { number, key }) {
                Some(Settlement::Write(answer)) => answer,
                _ => Written::Unsettled { number },
            },
            Err(CallError::Unknown { number: None, .. }) => unreachable!("act supplies its number"),
            Err(
                error @ (CallError::Store(_) | CallError::LostAuthority | CallError::Uncertified),
            ) => Written::StoreFailed(self.after_failure(error)),
        }
    }

    /// Dismisses a kept refusal and applies the edits in one batch.
    ///
    /// | Owner answer | Session answer |
    /// | --- | --- |
    /// | Success | `Dismissed` |
    /// | Refused | `NotKept` |
    /// | Busy | `Busy`, with the owner and session unchanged |
    /// | TooLarge, InvalidBatch | `TooLarge`, `InvalidBatch` respectively, with the owner retained |
    /// | Store, LostAuthority, Uncertified | Reopen once, then return `StoreFailed` with the commit cause |
    /// | Unknown | Reopen. `Dismissed` if the refusal is gone, `NotApplied` if still kept, or `Unsettled` if reopening fails |
    ///
    /// Without a certified owner, returns `Unavailable` without calling the port.
    pub fn dismiss(&mut self, handle: Handle, edits: &[Edit]) -> Dismissed<P::Error> {
        let Some(owner) = self.begin_call() else {
            return Dismissed::Unavailable(self.availability());
        };
        match owner.dismiss(handle, edits) {
            Ok(()) => {
                self.advance();
                Dismissed::Dismissed
            }
            Err(CallError::Refused(NotKept)) => Dismissed::NotKept,
            Err(CallError::TooLarge) => Dismissed::TooLarge,
            Err(CallError::Busy) => Dismissed::Busy,
            Err(CallError::InvalidBatch(reason)) => Dismissed::InvalidBatch(reason),
            Err(CallError::Unknown { .. }) => match self.after_unknown(Pending::Dismiss(handle)) {
                Some(Settlement::Dismiss(answer)) => answer,
                _ => Dismissed::Unsettled,
            },
            Err(
                error @ (CallError::Store(_) | CallError::LostAuthority | CallError::Uncertified),
            ) => Dismissed::StoreFailed(self.after_failure(error)),
        }
    }

    /// Applies device-only edits in one batch.
    ///
    /// A lost result is settled by opening and certifying the store and committing
    /// the same edits again in one strict batch. The session admits no other app
    /// call between attempts. The edits are unconditional and the last edit for
    /// each key decides its value, so replay produces the same rows whether the
    /// lost batch applied or was absent (LLP 1203.000 §3.3).
    ///
    /// | Owner answer | Session answer |
    /// | --- | --- |
    /// | Success | `Edited` |
    /// | Refused | Uninhabited |
    /// | Busy | `Busy`, with the owner and session unchanged |
    /// | TooLarge, InvalidBatch | `TooLarge`, `InvalidBatch` respectively, with the owner retained |
    /// | Store, LostAuthority, Uncertified | Reopen once, then return `StoreFailed` with the commit cause |
    /// | Unknown | Reopen once and replay once. Return `Edited` only on acknowledgment, or `Unsettled` with the edits held for `recover()` |
    ///
    /// Without a certified owner, returns `Unavailable` without calling the port.
    pub fn edit(&mut self, edits: &[Edit]) -> Edited<P::Error> {
        let Some(owner) = self.begin_call() else {
            return Edited::Unavailable(self.availability());
        };
        match owner.edit(edits) {
            Ok(()) => {
                if !edits.is_empty() {
                    self.advance();
                }
                Edited::Edited
            }
            Err(CallError::Refused(never)) => match never {},
            Err(CallError::TooLarge) => Edited::TooLarge,
            Err(CallError::Busy) => Edited::Busy,
            Err(CallError::InvalidBatch(reason)) => Edited::InvalidBatch(reason),
            Err(CallError::Unknown { .. }) => {
                match self.after_unknown(Pending::Edit(edits.to_vec())) {
                    Some(Settlement::Edit(answer)) => answer,
                    _ => Edited::Unsettled,
                }
            }
            Err(error) => Edited::StoreFailed(self.after_failure(error)),
        }
    }

    /// The whole folded view of the loaded or certified in-memory holding.
    pub fn window(&self) -> Option<Vec<ViewRow>> {
        self.view_owner()
            .map(|owner| ready_answer(owner.first_view()))
    }

    /// A slice of the loaded or certified view, available when no call is held.
    pub fn read(&self, start: Start<'_>, limit: usize) -> Option<Vec<ViewRow>> {
        self.view_owner()
            .map(|owner| ready_answer(owner.read(start, limit)))
    }

    fn view_owner(&self) -> Option<&Owner<C, P>> {
        if self.pending.is_some() {
            return None;
        }
        match &self.store {
            Some(Store::Opened(owner) | Store::Ready(owner)) => Some(owner),
            _ => None,
        }
    }

    /// Pending actions and kept refusals in number order, available while certified.
    pub fn writes(&self) -> Option<Vec<Write>> {
        self.ready().map(|owner| ready_answer(owner.writes()))
    }

    /// The number of saved actions without an installed decision, available while certified.
    pub fn waiting(&self) -> Option<u64> {
        let head = self
            .ready()?
            .head_read()
            .expect("certified store has a head");
        Some(head.last_saved - head.frontier)
    }

    /// Reads the action's status. An opened owner answers `Uncertified`.
    pub fn poll(&self, handle: Handle) -> Option<Result<Poll, CallError<P::Error>>> {
        if self.pending.is_some() {
            return None;
        }
        match &self.store {
            Some(Store::Opened(owner) | Store::Ready(owner)) => Some(owner.poll(handle)),
            _ => None,
        }
    }

    /// The next request when certified and still exchanging replies.
    pub fn request(&self) -> Option<Vec<u8>> {
        if self.stopped != Stopped::No {
            return None;
        }
        self.ready().map(|owner| ready_answer(owner.request()))
    }

    /// Installs a transported reply.
    ///
    /// | Owner answer | Session answer |
    /// | --- | --- |
    /// | Success | `Installed` |
    /// | NothingNew, NotAReply | `NothingNew`, `NotAReply` respectively |
    /// | WrongPeer | `WrongPeer`, stopping requests |
    /// | RefusedByServer | `RefusedByServer` with the same reason, stopping requests for reason 2 |
    /// | CopiedStore | `CopiedStore`, stopping requests |
    /// | Busy | `Busy`, with the owner and session unchanged |
    /// | TooLarge, InvalidBatch | `TooLarge`, `InvalidBatch` respectively, with the owner retained |
    /// | Store, LostAuthority, Uncertified | Reopen once, then return `StoreFailed` with the commit cause |
    /// | Unknown | Reopen. `Reopened` on certification, or `Unsettled` if reopening fails |
    ///
    /// Without a certified owner, returns `Unavailable` without calling the port.
    pub fn install(&mut self, reply: &[u8]) -> Installed<P::Error> {
        let installed = self.install_reply(reply);
        if let InstallEffect::Stop(reason) = installed.effect() {
            self.stop(reason);
        }
        installed
    }

    fn install_reply(&mut self, reply: &[u8]) -> Installed<P::Error> {
        let Some(owner) = self.begin_call() else {
            return Installed::Unavailable(self.availability());
        };
        match owner.install(reply) {
            Ok(()) => {
                self.advance();
                Installed::Installed
            }
            Err(CallError::Refused(reason)) => match reason {
                NotInstalled::NothingNew => Installed::NothingNew,
                NotInstalled::NotAReply => Installed::NotAReply,
                NotInstalled::WrongPeer => Installed::WrongPeer,
                NotInstalled::CopiedStore => Installed::CopiedStore,
                NotInstalled::RefusedByServer(reason) => Installed::RefusedByServer(reason),
            },
            Err(CallError::TooLarge) => Installed::TooLarge,
            Err(CallError::Busy) => Installed::Busy,
            Err(CallError::InvalidBatch(reason)) => Installed::InvalidBatch(reason),
            Err(CallError::Unknown { .. }) => {
                self.after_unknown(Pending::Install);
                match self.availability() {
                    Availability::Ready => Installed::Reopened,
                    _ => Installed::Unsettled,
                }
            }
            Err(
                error @ (CallError::Store(_) | CallError::LostAuthority | CallError::Uncertified),
            ) => Installed::StoreFailed(self.after_failure(error)),
        }
    }

    /// Raised by each acknowledged commit, load attempt, certification that changes
    /// availability, and change to the stop reason.
    /// A commit whose result was lost is published with the reopening that sees it.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn ready(&self) -> Option<&Owner<C, P>> {
        if self.pending.is_some() {
            return None;
        }
        match &self.store {
            Some(Store::Ready(owner)) => Some(owner),
            _ => None,
        }
    }

    fn begin_call(&mut self) -> Option<&mut Owner<C, P>> {
        if self.pending.is_some() {
            return None;
        }
        match &mut self.store {
            Some(Store::Ready(owner)) => Some(owner),
            _ => None,
        }
    }

    fn advance(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("session revision exhausted");
    }

    fn stop(&mut self, reason: Stopped) {
        if self.stopped != reason {
            self.stopped = reason;
            self.advance();
        }
    }

    fn load(&mut self) {
        self.recovery_busy = false;
        self.advance();
        let port = self.take_port();
        match Owner::<C, _>::open(port, self.incarnation, self.installation, self.limits) {
            Ok(owner) => {
                self.failure = None;
                self.store = Some(Store::Opened(owner));
            }
            Err((port, error)) => {
                let cause = match error {
                    CallError::Store(error) => Failure::Load(error),
                    CallError::Refused(WrongPeer) => Failure::WrongPeer,
                    _ => unreachable!("open only loads and checks the peer"),
                };
                self.close(port, cause);
            }
        }
    }

    fn take_port(&mut self) -> P {
        match self.store.take().expect("session holds its port") {
            Store::Opened(owner) | Store::Ready(owner) => owner.into_port(),
            Store::Closed(port) => port,
        }
    }

    fn close(&mut self, port: P, cause: Failure<P::Error>) {
        self.store = Some(Store::Closed(port));
        self.failure = Some(Arc::new(cause));
    }

    fn certify_opened(&mut self) -> Result<Option<u64>, CallError<P::Error, WrongPeer>> {
        if !matches!(self.store, Some(Store::Opened(_))) {
            return Ok(None);
        }
        let Some(Store::Opened(mut owner)) = self.store.take() else {
            unreachable!();
        };
        match owner.certify_with_commit() {
            Ok((last, committed)) => {
                if committed {
                    self.advance();
                }
                self.store = Some(Store::Ready(owner));
                Ok(Some(last))
            }
            Err(CallError::Busy) => {
                self.store = Some(Store::Opened(owner));
                Err(CallError::Busy)
            }
            Err(error) => {
                self.close(owner.into_port(), Failure::Certify(error));
                Ok(None)
            }
        }
    }

    fn reopen(&mut self) -> Option<u64> {
        self.load();
        self.resume_certification()
    }

    fn resume_certification(&mut self) -> Option<u64> {
        match self.certify_opened() {
            Ok(last) => last,
            Err(_) => {
                self.recovery_busy = true;
                None
            }
        }
    }

    fn after_failure<R>(&mut self, error: CallError<P::Error, R>) -> Failure<P::Error> {
        let cause = match error {
            CallError::Store(error) => CallError::Store(error),
            CallError::LostAuthority => CallError::LostAuthority,
            CallError::Uncertified => CallError::Uncertified,
            _ => unreachable!("the owner did not report a definite store failure"),
        };
        self.reopen();
        Failure::Commit(cause)
    }

    fn after_unknown(&mut self, pending: Pending) -> Option<Settlement<P::Error>> {
        let settled = match self.reopen() {
            Some(last) => self.settle(pending, last),
            None => {
                self.pending = Some(pending);
                None
            }
        };
        if self.pending.is_some() {
            self.settled = None;
        }
        settled
    }

    fn settle(&mut self, pending: Pending, last: u64) -> Option<Settlement<P::Error>> {
        match pending {
            Pending::Write { number, key } => Some(Settlement::Write(if last >= number {
                // The original installation may differ from the candidate for an empty store.
                Written::Saved {
                    handle: self
                        .ready()
                        .and_then(|owner| owner.saved_handle(number))
                        .expect("certified store has a head"),
                    key,
                }
            } else {
                Written::NotApplied
            })),
            Pending::Dismiss(handle) => Some(Settlement::Dismiss(match self.poll(handle) {
                Some(Ok(Poll::Refused(_))) => Dismissed::NotApplied,
                Some(Ok(Poll::Settled)) => Dismissed::Dismissed,
                _ => unreachable!("dismiss addressed a previously kept refusal"),
            })),
            Pending::Edit(edits) => self.replay_edit(edits),
            Pending::Install => None,
        }
    }

    fn replay_edit(&mut self, edits: Vec<Edit>) -> Option<Settlement<P::Error>> {
        let owner = self.begin_call().expect("replay requires certification");
        match owner.edit(&edits) {
            Ok(()) => {
                // Only a nonempty edit can lose a commit result.
                self.advance();
                Some(Settlement::Edit(Edited::Edited))
            }
            Err(error) => {
                if matches!(error, CallError::Busy) {
                    self.recovery_busy = true;
                } else {
                    let port = self.take_port();
                    self.close(port, Failure::Commit(error));
                }
                self.pending = Some(Pending::Edit(edits));
                None
            }
        }
    }
}

fn ready_answer<T, E>(answer: Result<T, CallError<E>>) -> T {
    answer.unwrap_or_else(|_| unreachable!("session holds only an owner with authority"))
}
