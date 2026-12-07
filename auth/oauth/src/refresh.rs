//! A refresh of the committed login's access token (LLP 1146 D2, LLP 1172.009 E5, E15).
//!
//! A refresh is the account's, not its caller's: it is prepared under the store's lease, sent
//! with no lease held, and its answer committed under the lease again by whoever holds the
//! request, whether or not the session that asked for it is still there. The rotated pair is
//! written to the inactive slot and the record then names it, before the old pair is dropped,
//! so a refresh token the provider rotated is kept once its answer arrived.
//!
//! The record's revision is the login's and a refresh keeps it: it moves the record's `turn`
//! instead, so a partition fenced by the revision stays open across a refresh. The commit
//! checks the record is still the one the refresh began under: a sign-out or another sign-in
//! meanwhile, through any handle and in any process, discards the answer unwritten, and a
//! refresh another session committed first leaves this one's answer unwritten too.
//!
//! One refresh of a token is out at a time across every handle over the store: preparing
//! takes the store's flight for the login, apart from its lease, so a sign-out never waits
//! for it, and a second preparation that finds the flight held sends nothing. The flight is
//! held until the answer is committed, however long that takes, and the platform lets it go
//! if its process ends first. A prepared request is sent once; its answer, bound to the login
//! it began under, is committed only over that login, and a store that cannot take the commit
//! leaves the answer with whoever holds it, to commit again. The flight is the login's: a
//! login signed in after a sign-out never waits on a flight its predecessor still holds. An
//! answer is bound to the store it began in too, by an identity the store keeps under its
//! own key, so committing it to another store writes nothing and hands it back.
use super::{
    clear_slot, encode, next_generation, read_record, retryable_storage, slot_keys, token_hash,
    write_confirmed, Deadline, Login, State, Stored, Tombstone, SESSION, VERSION,
};
use crate::transport::contains_credential;
use crate::{AuthError, AuthSessionController, TokenResponse, TokenTransport};
use exact_secrets::{CredentialLease, Flight, LeasedBackend, SecretError};
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::{form_urlencoded, Url};

/// The pauses before each commit [`Refresh::run`] makes of one answer, each under a lease
/// the store bounds: past the last, the answer goes back to the caller.
const COMMITS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(50),
    Duration::from_millis(250),
];

/// The key of the store's own identity, which every refresh's answer is bound to.
const STORE: &str = "auth.store";

/// The committed login's refresh, as a handle read it: the login it refreshes and where. It
/// holds no credential.
#[derive(Clone, PartialEq, Eq)]
pub struct Refresh {
    pub(super) endpoint: Url,
    pub(super) client_id: String,
    pub(super) login: Login,
}

/// What a refresh did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refreshed {
    /// The rotated pair is committed.
    Committed,
    /// Another refresh moved the login on first: this one's answer, if any, is not written,
    /// and the login's token is already the newer one.
    Superseded,
    /// Another refresh of the same token holds the flight: nothing was sent.
    Joined,
    /// The login was signed out or replaced: nothing was written.
    Revoked,
    /// The provider refused the refresh token: this refresh signed the account out.
    SignedOut,
}

/// A prepared refresh: its token request, sent once with no lease held, the login it began
/// under and the flight that keeps every other refresh of its token from being sent. Its
/// `Debug` prints no credential.
pub struct RefreshRequest {
    refresh: Refresh,
    store: String,
    form: String,
    flight: Flight,
}

/// A refresh's answer, bound to the login it began under and still holding its flight:
/// whoever holds it commits it, and only over that login. Its `Debug` prints no credential.
pub struct RefreshCompletion {
    refresh: Refresh,
    store: String,
    answer: Result<TokenResponse, AuthError>,
    _flight: Flight,
}

/// What committing a [`RefreshCompletion`] did.
pub enum Commit {
    /// The refresh is over: what it did, or why it failed. Its flight is let go.
    Done(Result<Refreshed, AuthError>),
    /// Nothing was written, for the error given: the store could not take the commit, or it
    /// is not the store the refresh began in. Commit the completion again; while it is
    /// held, its flight is.
    Again(AuthError, RefreshCompletion),
}

/// What preparing a refresh found.
pub enum Prepared {
    /// Send it.
    Send(RefreshRequest),
    /// Nothing to send: why.
    Done(Refreshed),
}

impl fmt::Debug for Refresh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Refresh")
            .field("endpoint", &self.endpoint.as_str())
            .field("revision", &self.login.rev)
            .field("turn", &self.login.turn)
            .finish()
    }
}

impl fmt::Debug for RefreshRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("RefreshRequest")
            .field(&self.refresh)
            .finish()
    }
}

impl fmt::Debug for RefreshCompletion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RefreshCompletion")
            .field("refresh", &self.refresh)
            .field("answered", &self.answer.as_ref().map(|_| ()))
            .finish()
    }
}

impl fmt::Debug for Commit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Done(done) => f.debug_tuple("Done").field(done).finish(),
            Self::Again(error, _) => f.debug_tuple("Again").field(error).finish(),
        }
    }
}

impl Commit {
    /// What the commit did: an answer left to commit again is its error.
    pub fn result(&self) -> Result<Refreshed, AuthError> {
        match self {
            Self::Done(done) => *done,
            Self::Again(error, _) => Err(*error),
        }
    }
}

/// How the record stands against the login a refresh began under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    Current,
    Superseded,
    Revoked,
    /// Another store than the one the refresh began in, or another login of the same
    /// account under the same revision and turn there: nothing is judged.
    Foreign,
}

impl Refresh {
    /// The login's revision, which a refresh keeps.
    pub fn revision(&self) -> u64 {
        self.login.rev
    }

    /// How many refreshes this login has committed.
    pub fn turn(&self) -> u64 {
        self.login.turn
    }

    /// Prepare, send through `transport` and commit, the lease held only while preparing and
    /// committing. A commit the store does not take is made again, a bounded number of
    /// times, and the answer then goes back to the caller in [`Commit::Again`]. Blocks on the
    /// token endpoint and the store: run it off the pumping thread.
    pub fn run(&self, backend: &impl LeasedBackend, transport: &impl TokenTransport) -> Commit {
        match self.prepare(backend) {
            Ok(Prepared::Send(request)) => request.send(transport).settle(backend),
            Ok(Prepared::Done(done)) => Commit::Done(Ok(done)),
            Err(error) => Commit::Done(Err(error)),
        }
    }

    /// Check the record under the store's lease and, when this refresh is still due and its
    /// flight is free, take the flight and make the token request.
    pub(super) fn prepare(&self, backend: &impl LeasedBackend) -> Result<Prepared, AuthError> {
        let lease = backend.lease()?;
        match standing(&read_record(&lease)?, &self.login, true) {
            Standing::Current => {}
            Standing::Superseded => return Ok(Prepared::Done(Refreshed::Superseded)),
            Standing::Revoked | Standing::Foreign => return Ok(Prepared::Done(Refreshed::Revoked)),
        }
        let flight = match backend.try_flight(&flight_name(&self.login)) {
            Err(SecretError::Busy) => return Ok(Prepared::Done(Refreshed::Joined)),
            flight => flight?,
        };
        let token = self
            .login
            .read_refresh(&lease)?
            .ok_or(AuthError::CredentialRecovery)?;
        let store = store_identity(&lease)?;
        let form = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("grant_type", "refresh_token"),
                ("refresh_token", token.as_str()),
                ("client_id", self.client_id.as_str()),
            ])
            .finish();
        let refresh = self.clone();
        Ok(Prepared::Send(RefreshRequest {
            refresh,
            store,
            form,
            flight,
        }))
    }
}

impl RefreshRequest {
    /// Send the token request through `transport`, once, holding no lease. The answer carries
    /// the moment it arrived, from which the new token's lifetime counts.
    pub fn send(self, transport: &impl TokenTransport) -> RefreshCompletion {
        let answer = transport.exchange(&self.refresh.endpoint, &self.form);
        RefreshCompletion {
            refresh: self.refresh,
            store: self.store,
            answer: answer.map(|answer| answer.received_at(unix_now().ok())),
            _flight: self.flight,
        }
    }
}

impl RefreshCompletion {
    /// Commit the answer under `backend`'s lease: the rotated pair when the record is still
    /// the login this refresh began under; nothing when it was signed out, replaced or
    /// refreshed since. A refusal of the refresh token signs the account out; any other
    /// failure writes nothing and keeps the stored refresh token. A store this refresh did
    /// not begin in is not judged at all: the completion comes back, to commit where it
    /// began.
    pub fn commit(self, backend: &impl LeasedBackend) -> Commit {
        self.commit_with(backend, standing)
    }

    /// [`Self::commit`], the record judged by `judge`.
    pub(super) fn commit_with(
        self,
        backend: &impl LeasedBackend,
        judge: impl FnOnce(&Option<Stored>, &Login, bool) -> Standing,
    ) -> Commit {
        let written = backend
            .lease()
            .map_err(AuthError::from)
            .and_then(|lease| self.write(&lease, judge));
        match written {
            Ok(done) => Commit::Done(done),
            Err(error) => Commit::Again(error, self),
        }
    }

    /// Commit [`Self::commit`]'s way, again after each pause of [`COMMITS`] while the store
    /// does not take it.
    fn settle(self, backend: &impl LeasedBackend) -> Commit {
        let mut completion = self;
        for (at, pause) in COMMITS.into_iter().enumerate() {
            std::thread::sleep(pause);
            match completion.commit(backend) {
                Commit::Again(error, again)
                    if retryable_storage(error) && at + 1 < COMMITS.len() =>
                {
                    completion = again;
                }
                done => return done,
            }
        }
        unreachable!("the last commit returns")
    }

    /// Write the answer under `lease`: `Err` when the store did not take it, or is not the
    /// store this refresh began in, or the record is another login's, and nothing was
    /// written.
    fn write(
        &self,
        lease: &impl CredentialLease,
        judge: impl FnOnce(&Option<Stored>, &Login, bool) -> Standing,
    ) -> Result<Result<Refreshed, AuthError>, AuthError> {
        let store = lease.read_credential(STORE)?;
        let stored = read_record(lease).map_err(|error| match retryable_storage(error) {
            true => error,
            false => AuthError::CorruptSession,
        });
        let login = &self.refresh.login;
        let same_store = store.as_deref() == Some(self.store.as_str());
        let done = match (judge(&stored?, login, same_store), &self.answer) {
            (Standing::Foreign, _) => return Err(AuthError::StaleGeneration),
            (Standing::Revoked, _) => Ok(Refreshed::Revoked),
            (Standing::Superseded, _) => Ok(Refreshed::Superseded),
            (Standing::Current, Err(AuthError::InvalidGrant)) => sign_out(lease, login),
            (Standing::Current, Err(error)) => Err(*error),
            (Standing::Current, Ok(answer)) => rotate(lease, login, answer),
        };
        match done {
            Err(error) if retryable_storage(error) => Err(error),
            done => Ok(done),
        }
    }
}

/// How `stored` stands against `login`, the record a refresh began under, in the store it
/// began in when `same_store`: the store is checked first, so no other store's record is
/// ever taken for this login's successor or its sign-out.
pub(super) fn standing(stored: &Option<Stored>, login: &Login, same_store: bool) -> Standing {
    if !same_store {
        return Standing::Foreign;
    }
    match stored.as_ref().and_then(Stored::login) {
        Some(current) if current == login => Standing::Current,
        Some(current) if same_login(current, login) && current.turn > login.turn => {
            Standing::Superseded
        }
        Some(current) if same_login(current, login) => Standing::Foreign,
        _ => Standing::Revoked,
    }
}

/// Whether `next` is `previous` refreshed: the same login under the same revision.
pub(super) fn same_login(previous: &Login, next: &Login) -> bool {
    previous.rev == next.rev
        && previous.issuer == next.issuer
        && previous.subject == next.subject
        && previous.access_secret == next.access_secret
        && previous.client_id == next.client_id
}

/// Write the answer's pair to the inactive slot, name it in the record, then drop the old
/// pair. A provider that does not rotate keeps the old refresh token in the new slot.
fn rotate(
    lease: &impl CredentialLease,
    login: &Login,
    answer: &TokenResponse,
) -> Result<Refreshed, AuthError> {
    let TokenResponse(tokens, received) = answer;
    if tokens.issuer != login.issuer || tokens.subject != login.subject {
        return Err(AuthError::InvalidTokenResponse);
    }
    let refresh = match tokens.refresh_token.clone() {
        Some(token) => token,
        None => login
            .read_refresh(lease)?
            .ok_or(AuthError::CredentialRecovery)?,
    };
    if contains_credential(
        &login.issuer,
        &login.subject,
        &tokens.access_token,
        Some(&refresh),
    ) {
        return Err(AuthError::InvalidTokenResponse);
    }
    let started = received.map_or_else(unix_now, Ok)?;
    // An access token that arrived expired is kept as expired: the rotated refresh token
    // beside it is the only one the provider still honours.
    let expires_at = tokens
        .expires_in
        .map(|seconds| {
            let lifetime = Deadline::Seconds(seconds).elapsed();
            lifetime
                .and_then(|lifetime| started.checked_add(lifetime))
                .filter(|deadline| *deadline <= Deadline::MAX)
                .map(Deadline::Precise)
                .ok_or(AuthError::InvalidTokenResponse)
        })
        .transpose()?;
    let next = Login {
        slot: 1 - login.slot,
        turn: login
            .turn
            .checked_add(1)
            .ok_or(AuthError::GenerationExhausted)?,
        expires_at,
        refresh_hash: Some(token_hash(&refresh)),
        ..login.clone()
    };
    let raw = encode(&next)?;
    let tag = super::access_tag(&raw, &tokens.access_token);
    let [access_key, refresh_key] = slot_keys(&next.access_secret, next.slot);
    write_confirmed(
        lease,
        &access_key,
        Some(&format!("{tag}\n{}", tokens.access_token)),
    )?;
    write_confirmed(lease, &refresh_key, Some(&refresh))?;
    write_confirmed(lease, SESSION, Some(&raw))?;
    let _ = clear_slot(lease, &login.access_secret, login.slot);
    Ok(Refreshed::Committed)
}

/// The provider refused the refresh token: the account signs out under a raised revision,
/// its credential slots cleared. The account's partition is not touched.
fn sign_out(lease: &impl CredentialLease, login: &Login) -> Result<Refreshed, AuthError> {
    let mut tombstone = Tombstone {
        v: VERSION,
        state: State::SignedOut,
        rev: next_generation(login.rev)?,
        access_secret: login.access_secret.clone(),
        cleanup: vec![0, 1],
    };
    write_confirmed(lease, SESSION, Some(&encode(&tombstone)?))?;
    let access_secret = tombstone.access_secret.clone();
    tombstone
        .cleanup
        .retain(|&slot| clear_slot(lease, &access_secret, slot).is_err());
    if tombstone.cleanup.len() < 2 {
        // A controller finishes what is left when it next reads the record.
        let _ = write_confirmed(lease, SESSION, Some(&encode(&tombstone)?));
    }
    Ok(Refreshed::SignedOut)
}

/// The name of `login`'s flight: its credential binding and its revision, so a later login
/// over the same binding never finds an earlier one's flight held.
fn flight_name(login: &Login) -> String {
    let binding = &token_hash(&login.access_secret)[..16];
    format!("auth.flight.{binding}.r{}", login.rev)
}

/// The identity of the store `lease` holds, made by the first refresh prepared over it.
fn store_identity(lease: &impl CredentialLease) -> Result<String, AuthError> {
    if let Some(identity) = lease.read_credential(STORE)? {
        return Ok(identity);
    }
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| AuthError::RandomUnavailable)?;
    let identity: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    write_confirmed(lease, STORE, Some(&identity))?;
    Ok(identity)
}

pub(super) fn unix_now() -> Result<Duration, AuthError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| AuthError::InvalidTokenResponse)
}

impl<B: LeasedBackend, T: TokenTransport> AuthSessionController<'_, B, T> {
    /// The committed login's refresh, as this controller last read the record: `None` with
    /// no login, a login that keeps no refresh token, or a store it cannot read.
    pub fn refresh(&self) -> Option<Refresh> {
        let login = self.stored.as_ref()?.login()?;
        let usable = self.ready().is_ok() && login.refresh_hash.is_some();
        usable.then(|| Refresh {
            endpoint: self.endpoints.token.clone(),
            client_id: self.config.client_id.clone(),
            login: login.clone(),
        })
    }

    /// How many refreshes the committed login has committed, as last read.
    pub fn turn(&self) -> u64 {
        let login = self.stored.as_ref().and_then(Stored::login);
        login.map_or(0, |login| login.turn)
    }

    /// Prepare a refresh of the committed login under the store's lease, let go before this
    /// returns: the request to send, or why there is none to send.
    pub fn begin_refresh(&self) -> Result<Prepared, AuthError> {
        let refresh = self.refresh().ok_or(AuthError::NoRefreshToken)?;
        refresh.prepare(self.backend)
    }

    /// Commit `completion` under the store's lease, whichever controller began it, and read
    /// the record again.
    pub fn complete_refresh(&mut self, completion: RefreshCompletion) -> Commit {
        let done = completion.commit(self.backend);
        let _ = self.load_initial();
        done
    }

    /// Refresh through this controller's transport: prepare, send with no lease held, commit,
    /// and read the record again. An answer the store would not take, however often asked,
    /// stays with the controller, holding its flight, and the next call commits it instead,
    /// sending nothing, unless the controller has since read another login's revision: that
    /// answer is let go, and this call refreshes the login it read.
    pub fn refresh_access(&mut self) -> Result<Refreshed, AuthError> {
        let current = self.stored.as_ref().and_then(Stored::login);
        let current = current.map(|login| login.rev);
        let kept = self
            .unsettled
            .take()
            .filter(|completion| current.is_none_or(|rev| rev == completion.refresh.login.rev));
        let commit = match kept {
            Some(completion) => completion.commit(self.backend),
            None => {
                let refresh = self.refresh().ok_or(AuthError::NoRefreshToken)?;
                refresh.run(self.backend, &self.transport)
            }
        };
        let done = commit.result();
        if let Commit::Again(_, completion) = commit {
            self.unsettled = Some(completion);
        }
        let _ = self.load_initial();
        done
    }
}
