use crate::config::{parse_callback, Endpoints};
use crate::transport::{contains_credential, TokenFields};
use crate::{account_key, AuthConfig, AuthError, AuthOutcome, TokenResponse, TokenTransport};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use exact_secrets::{check_app_name, CredentialLease, LeasedBackend, SecretError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use url::{form_urlencoded, Url};

const SESSION: &str = "auth.session";
const VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountState {
    SignedOut,
    SignedIn,
    Locked,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountSnapshot {
    pub state: AccountState,
    pub subject: String,
    pub issuer: String,
    pub account_key: String,
    pub generation: u64,
    pub error: String,
}

impl AccountSnapshot {
    fn empty(state: AccountState, generation: u64) -> Self {
        Self {
            state,
            generation,
            subject: String::new(),
            issuer: String::new(),
            account_key: String::new(),
            error: String::new(),
        }
    }
}

#[derive(Debug)]
pub struct PendingAuthRequest {
    pub authorize_url: String,
    pub state: String,
    pub nonce_generation: u64,
}

struct Pending {
    id: u64,
    revision: u64,
    state: String,
    exchange: Exchange,
}

enum Exchange {
    Awaiting(String),
    Exchanged {
        code: String,
        tokens: TokenFields,
        expires_at: Option<Deadline>,
    },
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
enum Deadline {
    Seconds(u64),
    Precise(Duration),
}

impl Deadline {
    // Bound wire lifetimes and stored deadlines to an unsigned nanosecond count.
    const MAX: Duration = Duration::from_nanos(u64::MAX);

    fn elapsed(self) -> Option<Duration> {
        match self {
            Self::Seconds(seconds) => seconds.checked_mul(1_000_000_000).map(Duration::from_nanos),
            Self::Precise(elapsed) => (elapsed <= Self::MAX).then_some(elapsed),
        }
    }
}

fn slot_keys(access_secret: &str, slot: u8) -> [String; 2] {
    let hash = token_hash(access_secret);
    let binding = &hash[..16];
    [
        format!("auth.slot.{binding}.{slot}"),
        format!("auth.rslot.{binding}.{slot}"),
    ]
}

fn clear_slot(
    backend: &impl CredentialLease,
    access_secret: &str,
    slot: u8,
) -> Result<(), AuthError> {
    let [access, refresh] = slot_keys(access_secret, slot);
    let access = write_confirmed(backend, &access, None);
    let refresh = write_confirmed(backend, &refresh, None);
    if refresh == Err(AuthError::Locked) {
        return refresh;
    }
    access.and(refresh)
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Tombstone {
    v: u8,
    state: State,
    rev: u64,
    access_secret: String,
    cleanup: Vec<u8>,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
enum State {
    #[serde(rename = "signed_out")]
    SignedOut,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
enum Stored {
    Login(Login),
    SignedOut(Tombstone),
}

impl Stored {
    fn revision(&self) -> u64 {
        match self {
            Self::Login(login) => login.rev,
            Self::SignedOut(tombstone) => tombstone.rev,
        }
    }

    fn login(&self) -> Option<&Login> {
        match self {
            Self::Login(login) => Some(login),
            Self::SignedOut(_) => None,
        }
    }

    fn tombstone(&self) -> Option<&Tombstone> {
        match self {
            Self::SignedOut(record) => Some(record),
            Self::Login(_) => None,
        }
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Login {
    v: u8,
    access_secret: String,
    slot: u8,
    rev: u64,
    issuer: String,
    subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_id: Option<String>,
    expires_at: Option<Deadline>,
    refresh_hash: Option<String>,
    /// How many refreshes this login committed. A refresh keeps the login's revision.
    #[serde(default, skip_serializing_if = "is_zero")]
    turn: u64,
}

fn is_zero(turn: &u64) -> bool {
    *turn == 0
}

impl Login {
    fn snapshot(&self, generation: u64) -> AccountSnapshot {
        AccountSnapshot {
            account_key: account_key(&self.issuer, &self.subject),
            subject: self.subject.clone(),
            issuer: self.issuer.clone(),
            ..AccountSnapshot::empty(AccountState::SignedIn, generation)
        }
    }

    fn read_access(&self, backend: &impl CredentialLease) -> Result<String, AuthError> {
        let [key, _] = slot_keys(&self.access_secret, self.slot);
        let value = backend
            .read_credential(&key)?
            .ok_or(AuthError::CredentialRecovery)?;
        let (tag, access) = value
            .split_once('\n')
            .ok_or(AuthError::CredentialRecovery)?;
        if access.is_empty() || tag != access_tag(&encode(self)?, access) {
            return Err(AuthError::CredentialRecovery);
        }
        Ok(access.into())
    }

    fn read_refresh(&self, backend: &impl CredentialLease) -> Result<Option<String>, AuthError> {
        let Some(hash) = &self.refresh_hash else {
            return Ok(None);
        };
        let [_, key] = slot_keys(&self.access_secret, self.slot);
        backend
            .read_credential(&key)?
            .filter(|value| !value.is_empty() && token_hash(value) == *hash)
            .map(Some)
            .ok_or(AuthError::CredentialRecovery)
    }
}

#[derive(Clone, Copy)]
enum Fence {
    Record,
    SignOut(u64),
}

/// The carrier runs token exchange and leased credential I/O on its worker.
pub struct AuthSessionController<'a, B: LeasedBackend, T: TokenTransport> {
    config: AuthConfig,
    endpoints: Endpoints,
    backend: &'a B,
    transport: T,
    snapshot: AccountSnapshot,
    pending: Option<Pending>,
    stored: Option<Stored>,
    recovery: Option<Stored>,
    load_error: Option<AuthError>,
    fence: Option<Fence>,
    /// A refresh's answer the store would not take, committed by the next refresh.
    unsettled: Option<RefreshCompletion>,
    #[cfg(test)]
    test_clock: Option<&'a (dyn Fn() -> Duration + Sync)>,
}

impl<'a, B: LeasedBackend, T: TokenTransport> AuthSessionController<'a, B, T> {
    pub fn new(config: AuthConfig, backend: &'a B, transport: T) -> Result<Self, AuthError> {
        let endpoints = config.endpoints()?;
        Ok(Self {
            config,
            endpoints,
            backend,
            transport,
            snapshot: AccountSnapshot::empty(AccountState::SignedOut, 0),
            pending: None,
            stored: None,
            recovery: None,
            load_error: None,
            fence: None,
            unsettled: None,
            #[cfg(test)]
            test_clock: None,
        })
    }

    pub fn snapshot(&self) -> &AccountSnapshot {
        &self.snapshot
    }

    /// Load the committed account before serving requests or accepting sign-in.
    pub fn load_initial(&mut self) -> Result<&AccountSnapshot, AuthError> {
        let backend = self.backend;
        let lease = backend.lease().map_err(AuthError::from);
        self.load_under(lease.as_ref().map_err(|&error| error))
    }

    fn load_under(
        &mut self,
        lease: Result<&impl CredentialLease, AuthError>,
    ) -> Result<&AccountSnapshot, AuthError> {
        if let Err(error) = lease.and_then(|lease| self.restore(lease)) {
            let error = if error == AuthError::StorageBusy
                && self.load_error == Some(AuthError::CredentialCleanup)
                && self.pending_cleanup().is_some()
            {
                AuthError::CredentialCleanup
            } else {
                error
            };
            self.publish_load_error(error);
            if error != AuthError::Locked {
                return Err(error);
            }
        } else {
            self.load_error = None;
        }
        Ok(&self.snapshot)
    }

    fn publish_load_error(&mut self, error: AuthError) {
        self.load_error = Some(error);
        let state = if error == AuthError::Locked {
            AccountState::Locked
        } else {
            AccountState::Unavailable
        };
        self.snapshot = AccountSnapshot::empty(state, self.snapshot.generation);
        self.snapshot.error = error.detail().0.into();
    }

    fn restore(&mut self, lease: &impl CredentialLease) -> Result<(), AuthError> {
        lease.confirm_durability()?;
        let stored = read_record(lease)?;
        // A refresh rewrites the record under the same login: no change of login.
        let changed = self.stored != stored && !refreshed(self.stored.as_ref(), stored.as_ref());
        let had_login = self.stored.as_ref().and_then(Stored::login).is_some();
        let login = stored.as_ref().and_then(Stored::login);
        let revision = stored.as_ref().map_or(0, Stored::revision);
        let generation = if changed && (login.is_some() || had_login) {
            revision.max(next_generation(self.snapshot.generation)?)
        } else {
            revision.max(self.snapshot.generation)
        };
        let snapshot = if let Some(login) = login {
            match self.restore_login(lease, login, generation) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    // Sign-out can clear this exact record even when it cannot supply a bearer.
                    self.recovery = stored;
                    return Err(error);
                }
            }
        } else {
            AccountSnapshot::empty(AccountState::SignedOut, generation)
        };
        self.recovery = None;
        self.stored = stored;
        if changed {
            self.pending = None;
        }
        if snapshot.state == AccountState::SignedOut {
            self.snapshot.generation = generation;
            self.finish_cleanup(lease)?;
        }
        self.snapshot = snapshot;
        self.fence = None;
        Ok(())
    }

    fn restore_login(
        &self,
        lease: &impl CredentialLease,
        login: &Login,
        generation: u64,
    ) -> Result<AccountSnapshot, AuthError> {
        self.check_binding(login)?;
        if login.client_id.as_deref() != Some(&self.config.client_id) {
            return Err(AuthError::CredentialRecovery);
        }
        let access = login.read_access(lease)?;
        let refresh = login.read_refresh(lease)?;
        if contains_credential(&login.issuer, &login.subject, &access, refresh.as_deref()) {
            return Err(AuthError::CredentialRecovery);
        }
        if login.issuer != self.config.issuer {
            return Err(AuthError::CorruptSession);
        }
        // The committed slot identifies the inactive pair to retry on each restore.
        for key in slot_keys(&login.access_secret, 1 - login.slot) {
            match lease.read_credential(&key).map_err(AuthError::from) {
                Ok(None) => continue,
                Err(error @ (AuthError::Locked | AuthError::StorageIndeterminate)) => {
                    return Err(error);
                }
                _ => {}
            }
            if let Err(error @ (AuthError::Locked | AuthError::StorageIndeterminate)) =
                write_confirmed(lease, &key, None)
            {
                return Err(error);
            }
        }
        Ok(login.snapshot(generation))
    }

    /// Whether the committed record moved since this controller last read it: another
    /// controller over the same store signed out, or signed in again, even as the same
    /// subject. When it moved, the snapshot follows it and its generation rises. Never waits:
    /// a lease another holder has answers `StorageBusy` and changes nothing. A store that
    /// cannot be read publishes its state, locked or unavailable, until a read succeeds.
    pub fn try_follow_store(&mut self) -> Result<bool, AuthError> {
        let backend = self.backend;
        let lease = match backend.try_lease() {
            Err(SecretError::Busy) => return Err(AuthError::StorageBusy),
            lease => lease.map_err(AuthError::from),
        };
        let stored = lease.and_then(|lease| Ok((read_record(&lease)?, lease)));
        let (stored, lease) = stored.inspect_err(|&error| self.publish_load_error(error))?;
        if stored == self.stored && self.load_error.is_none() {
            return Ok(false);
        }
        self.load_under(Ok(&lease))?;
        Ok(true)
    }

    /// The persisted revision of the committed record as this controller last read or wrote
    /// it: a sign-in or a sign-out raises it, whichever handle or process writes it, and a
    /// refresh keeps it.
    pub fn committed(&self) -> u64 {
        self.revision()
    }

    pub fn retry_unlock(&mut self) -> Result<&AccountSnapshot, AuthError> {
        if self.load_error.is_some() || self.fence.is_some() || self.pending_cleanup().is_some() {
            return self.load_initial();
        }
        Ok(&self.snapshot)
    }

    pub fn begin_sign_in(&mut self) -> Result<PendingAuthRequest, AuthError> {
        if let Some(Pending {
            exchange: Exchange::Exchanged { expires_at, .. },
            ..
        }) = &self.pending
        {
            match self.check_expiry(*expires_at) {
                Err(AuthError::ExpiredToken) => self.pending = None,
                result => result?,
            }
        }
        if self.pending.is_some() {
            return Err(AuthError::SignInInProgress);
        }
        self.ready()?;
        if self.pending_cleanup().is_some() {
            return Err(AuthError::CredentialCleanup);
        }
        let revision = {
            let lease = self.backend.lease()?;
            self.check_current(&lease)?
        };
        let mut bytes = [0; 64];
        getrandom::fill(&mut bytes).map_err(|_| AuthError::RandomUnavailable)?;
        let nonce_generation = u64::from_ne_bytes(bytes[56..].try_into().unwrap());
        let (verifier, state) = (
            URL_SAFE_NO_PAD.encode(&bytes[..32]),
            URL_SAFE_NO_PAD.encode(&bytes[32..56]),
        );
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        let mut authorize_url = self.endpoints.authorization.clone();
        let mut query = authorize_url.query_pairs_mut();
        query.extend_pairs([
            ("response_type", "code"),
            ("client_id", &self.config.client_id),
            ("redirect_uri", &self.config.callback_uri),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", &state),
        ]);
        if !self.config.scopes.is_empty() {
            query.append_pair("scope", &self.config.scopes.join(" "));
        }
        drop(query);
        self.pending = Some(Pending {
            id: nonce_generation,
            revision,
            state: state.clone(),
            exchange: Exchange::Awaiting(verifier),
        });
        Ok(PendingAuthRequest {
            authorize_url: authorize_url.into(),
            state,
            nonce_generation,
        })
    }

    /// Release the authorization request for a browser that closed before exchange.
    /// Returns whether that generation was still awaiting its callback.
    pub fn cancel_sign_in(&mut self, nonce_generation: u64) -> bool {
        let awaiting = self.pending.as_ref().is_some_and(|pending| {
            pending.id == nonce_generation && matches!(pending.exchange, Exchange::Awaiting(_))
        });
        if awaiting {
            self.pending = None;
        }
        awaiting
    }

    pub fn complete_callback(
        &mut self,
        nonce_generation: u64,
        callback_url: &str,
    ) -> Result<AuthOutcome, AuthError> {
        self.complete_callback_with(nonce_generation, callback_url, |expected, received| {
            bool::from(expected.as_bytes().ct_eq(received.as_bytes()))
        })
    }

    fn complete_callback_with(
        &mut self,
        nonce_generation: u64,
        callback_url: &str,
        state_matches: impl FnOnce(&str, &str) -> bool,
    ) -> Result<AuthOutcome, AuthError> {
        if let Some(error) = self.load_error {
            if let Some(Pending {
                id,
                exchange: Exchange::Exchanged { expires_at, .. },
                ..
            }) = &self.pending
            {
                if *id == nonce_generation {
                    self.check_expiry(*expires_at)
                        .inspect_err(|_| self.pending = None)?;
                }
            }
            return Err(error);
        }
        let pending = self.pending.as_ref().ok_or(AuthError::NoPendingSignIn)?;
        if pending.id != nonce_generation {
            return Err(AuthError::StaleSignIn);
        }
        let mut pending = self.pending.take().ok_or(AuthError::NoPendingSignIn)?;
        let code = callback_code(
            callback_url,
            &self.endpoints.callback,
            &pending.state,
            &self.config.issuer,
            state_matches,
        );
        match &pending.exchange {
            Exchange::Awaiting(verifier) => {
                let code = code?;
                if let Err(error) = self.check_pending_revision(pending.revision) {
                    if retryable_storage(error) {
                        self.pending = Some(pending);
                    }
                    return Err(error);
                }
                let (tokens, expires_at) = match self.exchange(&code, verifier) {
                    Ok(reply) => reply,
                    Err(error) => {
                        if matches!(error, AuthError::TokenTransport | AuthError::TokenHttp(_))
                            && error.detail().2
                        {
                            self.pending = Some(pending);
                        }
                        return Err(error);
                    }
                };
                pending.exchange = Exchange::Exchanged {
                    code,
                    tokens,
                    expires_at,
                };
            }
            Exchange::Exchanged {
                code: accepted,
                expires_at,
                ..
            } if code.as_ref() != Ok(accepted) => {
                self.check_expiry(*expires_at)?;
                self.pending = Some(pending);
                return Err(code.err().unwrap_or(AuthError::InvalidCallback));
            }
            Exchange::Exchanged { .. } => {}
        }

        let Exchange::Exchanged {
            tokens, expires_at, ..
        } = &pending.exchange
        else {
            unreachable!("the token exchange precedes lease acquisition");
        };
        self.check_expiry(*expires_at)?;
        let mut write_attempted = false;
        let result = (|| {
            let lease = self.backend.lease()?;
            if pending.revision != self.check_current(&lease)? {
                return Err(AuthError::StaleGeneration);
            }
            self.check_expiry(*expires_at)?;
            self.commit_login(&lease, tokens, *expires_at, &mut write_attempted)
        })();
        if !write_attempted
            && result
                .as_ref()
                .is_err_and(|&error| retryable_storage(error))
        {
            self.check_expiry(*expires_at)?;
            self.pending = Some(pending);
        }
        result
    }

    fn check_pending_revision(&self, revision: u64) -> Result<(), AuthError> {
        let lease = self.backend.lease()?;
        (self.check_current(&lease)? == revision)
            .then_some(())
            .ok_or(AuthError::StaleGeneration)
    }

    fn exchange(
        &self,
        code: &str,
        verifier: &str,
    ) -> Result<(TokenFields, Option<Deadline>), AuthError> {
        let form = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("grant_type", "authorization_code"),
                ("client_id", &self.config.client_id),
                ("redirect_uri", &self.config.callback_uri),
                ("code", code),
                ("code_verifier", verifier),
            ])
            .finish();
        let started_at = self.unix_time();
        let TokenResponse(tokens, received) =
            self.transport.exchange(&self.endpoints.token, &form)?;
        let started_at = received.map_or(started_at, Ok);
        if tokens.expires_in == Some(0) {
            return Err(AuthError::ExpiredToken);
        }
        let expires_at = tokens
            .expires_in
            .map(|seconds| {
                let lifetime = Deadline::Seconds(seconds)
                    .elapsed()
                    .ok_or(AuthError::InvalidTokenResponse)?;
                started_at?
                    .checked_add(lifetime)
                    .filter(|deadline| *deadline <= Deadline::MAX)
                    .map(Deadline::Precise)
                    .ok_or(AuthError::InvalidTokenResponse)
            })
            .transpose()?;
        if contains_credential(&tokens.issuer, &tokens.subject, code, Some(verifier)) {
            return Err(AuthError::InvalidTokenResponse);
        }
        if tokens.issuer != self.config.issuer {
            return Err(AuthError::IssuerMismatch);
        }
        Ok((tokens, expires_at))
    }

    fn commit_login(
        &mut self,
        lease: &impl CredentialLease,
        tokens: &TokenFields,
        expires_at: Option<Deadline>,
        write_attempted: &mut bool,
    ) -> Result<AuthOutcome, AuthError> {
        let rev = next_generation(self.snapshot.generation.max(self.revision()))?;
        let previous = self.stored.as_ref().and_then(Stored::login);
        if let Some(previous) = previous {
            let access = previous.read_access(lease)?;
            let refresh = previous.read_refresh(lease)?;
            if contains_credential(&tokens.issuer, &tokens.subject, &access, refresh.as_deref()) {
                return Err(AuthError::InvalidTokenResponse);
            }
        }
        let slot = previous.map_or(0, |login| 1 - login.slot);
        let replacing = previous.is_some();
        let login = Login {
            v: VERSION,
            access_secret: self.config.access_secret.clone(),
            slot,
            rev,
            expires_at,
            issuer: tokens.issuer.clone(),
            subject: tokens.subject.clone(),
            client_id: Some(self.config.client_id.clone()),
            refresh_hash: tokens.refresh_token.as_deref().map(token_hash),
            turn: 0,
        };
        let [access_key, refresh_key] = slot_keys(&login.access_secret, login.slot);
        let inactive_access = lease.read_credential(&access_key)?;
        let inactive_refresh = lease.read_credential(&refresh_key)?;
        let inactive_access = inactive_access
            .as_deref()
            .map(|value| value.split_once('\n').map_or(value, |(_, bearer)| bearer));
        if [inactive_access, inactive_refresh.as_deref()]
            .into_iter()
            .flatten()
            .any(|token| {
                !token.is_empty() && contains_credential(&login.issuer, &login.subject, token, None)
            })
        {
            return Err(AuthError::InvalidTokenResponse);
        }
        let snapshot = login.snapshot(rev);
        let raw = encode(&login)?;
        // The access slot binds the metadata even when refresh is absent.
        let tag = access_tag(&raw, &tokens.access_token);
        let access = format!("{tag}\n{}", tokens.access_token);
        // The tombstone makes the first staged pair discoverable after a crash.
        let rollback = if !replacing {
            let record = self.tombstone(rev, vec![slot]);
            let committed = self.commit_record(lease, Some(&encode(&record)?), Fence::Record);
            *write_attempted = matches!(committed, Ok(()) | Err(AuthError::StorageIndeterminate));
            committed?;
            Some(self.stored.replace(Stored::SignedOut(record)))
        } else {
            None
        };
        let staged = write_confirmed(lease, &access_key, Some(&access));
        *write_attempted |= matches!(staged, Ok(()) | Err(AuthError::StorageIndeterminate));
        if let Err(error) = staged {
            if rollback.is_some() {
                self.fence = Some(Fence::Record);
            }
            return Err(error);
        }
        if let Err(error) = write_confirmed(lease, &refresh_key, tokens.refresh_token.as_deref()) {
            if rollback.is_some() {
                self.fence = Some(Fence::Record);
            }
            return Err(error);
        }
        let mut expiry = Ok(());
        let installed = lease.write_credential_if(SESSION, Some(&raw), &mut || {
            expiry = self.check_expiry(expires_at);
            expiry.is_ok()
        });
        if installed == Ok(false) {
            clear_slot(lease, &login.access_secret, slot)?;
            if let Some(previous) = rollback {
                let raw = previous.as_ref().map(encode).transpose()?;
                self.commit_record(lease, raw.as_deref(), Fence::Record)?;
                self.stored = previous;
            }
            return Err(expiry.err().unwrap_or(AuthError::Storage));
        }
        if let Err(error) = self.confirm_record(lease, installed.map(|_| ()), Fence::Record) {
            if rollback.is_some() {
                self.fence = Some(Fence::Record);
            }
            return Err(error);
        }
        self.snapshot = snapshot;
        self.stored = Some(Stored::Login(login));
        if replacing {
            let _ = clear_slot(lease, &self.config.access_secret, 1 - slot);
        }
        Ok(AuthOutcome::success("signed_in"))
    }

    fn commit_record(
        &mut self,
        lease: &impl CredentialLease,
        raw: Option<&str>,
        fence: Fence,
    ) -> Result<(), AuthError> {
        self.confirm_record(lease, lease.write_credential(SESSION, raw), fence)
    }

    fn confirm_record(
        &mut self,
        lease: &impl CredentialLease,
        written: Result<(), SecretError>,
        fence: Fence,
    ) -> Result<(), AuthError> {
        confirm_write(lease, written).inspect_err(|error| {
            if *error == AuthError::StorageIndeterminate {
                self.fence = Some(fence);
            }
        })
    }

    fn commit_tombstone(
        &mut self,
        lease: &impl CredentialLease,
        rev: u64,
        cleanup: Vec<u8>,
        fence: Fence,
    ) -> Result<(), AuthError> {
        let tombstone = self.tombstone(rev, cleanup);
        self.commit_record(lease, Some(&encode(&tombstone)?), fence)?;
        self.stored = Some(Stored::SignedOut(tombstone));
        Ok(())
    }

    fn tombstone(&self, rev: u64, cleanup: Vec<u8>) -> Tombstone {
        Tombstone {
            v: VERSION,
            state: State::SignedOut,
            rev,
            access_secret: self.config.access_secret.clone(),
            cleanup,
        }
    }

    fn ready(&self) -> Result<(), AuthError> {
        match self.load_error {
            Some(error) => Err(error),
            None if self.fence.is_some() => Err(AuthError::StaleGeneration),
            None => Ok(()),
        }
    }

    fn revision(&self) -> u64 {
        self.stored.as_ref().map_or(0, Stored::revision)
    }

    fn check_current(&self, lease: &impl CredentialLease) -> Result<u64, AuthError> {
        (read_record(lease)? == self.stored)
            .then_some(self.revision())
            .ok_or(AuthError::StaleGeneration)
    }

    fn check_binding(&self, login: &Login) -> Result<(), AuthError> {
        if login.access_secret != self.config.access_secret {
            return Err(AuthError::CredentialRecovery);
        }
        Ok(())
    }

    fn pending_cleanup(&self) -> Option<&Tombstone> {
        self.stored
            .as_ref()?
            .tombstone()
            .filter(|record| !record.cleanup.is_empty())
    }

    fn tombstone_matches(stored: Option<&Stored>, rev: u64, access_secret: &str) -> bool {
        stored
            .and_then(Stored::tombstone)
            .is_some_and(|record| record.rev == rev && record.access_secret == access_secret)
    }

    fn finish_cleanup(&mut self, lease: &impl CredentialLease) -> Result<(), AuthError> {
        let Some(Stored::SignedOut(tombstone)) = &mut self.stored else {
            return Ok(());
        };
        let mut updated = tombstone.clone();
        let mut locked = false;
        updated.cleanup.retain(|&slot| {
            let result = clear_slot(lease, &updated.access_secret, slot);
            locked |= result == Err(AuthError::Locked);
            result.is_err()
        });
        if locked {
            return Err(AuthError::Locked);
        }
        if updated.cleanup != tombstone.cleanup {
            write_confirmed(lease, SESSION, Some(&encode(&updated)?)).map_err(|error| {
                if error == AuthError::Locked {
                    error
                } else {
                    AuthError::CredentialCleanup
                }
            })?;
            *tombstone = updated;
        }
        tombstone
            .cleanup
            .is_empty()
            .then_some(())
            .ok_or(AuthError::CredentialCleanup)
    }

    pub fn sign_out(&mut self) -> Result<AuthOutcome, AuthError> {
        let attempted = match self.fence {
            Some(Fence::SignOut(rev)) => Some(rev),
            _ => None,
        };
        let cleanup = self
            .pending_cleanup()
            .map(|record| (record.rev, record.access_secret.as_str()));
        let retry = attempted
            .map(|rev| (rev, self.config.access_secret.as_str()))
            .or(cleanup);
        let lease = self.backend.lease()?;
        if self.fence.is_some() || retry.is_some() {
            lease.confirm_durability()?;
        }
        let stored = read_record(&lease)?;
        if retry
            .is_some_and(|(rev, binding)| Self::tombstone_matches(stored.as_ref(), rev, binding))
        {
            self.stored = stored;
            return self.publish_sign_out(&lease);
        }
        if let Some(login) = stored.as_ref().and_then(Stored::login) {
            self.check_binding(login)?;
        }
        let known = self.recovery.as_ref().or(self.stored.as_ref());
        if stored.as_ref() != known && !refreshed(known, stored.as_ref()) {
            return Err(AuthError::StaleGeneration);
        }
        let rev = match attempted {
            Some(rev) => rev,
            None => {
                let revision = stored.as_ref().map_or(0, Stored::revision);
                next_generation(self.snapshot.generation.max(revision))?
            }
        };
        let result = self.commit_tombstone(&lease, rev, vec![0, 1], Fence::SignOut(rev));
        if result == Err(AuthError::StorageIndeterminate) {
            self.pending = None;
        }
        result?;
        self.publish_sign_out(&lease)
    }

    fn publish_sign_out(&mut self, lease: &impl CredentialLease) -> Result<AuthOutcome, AuthError> {
        self.recovery = None;
        self.snapshot.generation = self.revision();
        self.pending = None;
        self.load_error = None;
        self.fence = None;
        if let Err(error) = self.finish_cleanup(lease) {
            self.publish_load_error(error);
            return Err(error);
        }
        self.snapshot = AccountSnapshot::empty(AccountState::SignedOut, self.revision());
        Ok(AuthOutcome::success("signed_out"))
    }

    /// The native request carrier sends this credential in its header.
    pub fn read_secret_for_header(&self, name: &str) -> Result<Option<String>, AuthError> {
        self.read_header_under(name, || self.backend.lease())
    }

    /// [`Self::read_secret_for_header`] without waiting for the store's lease: `StorageBusy`
    /// at once while another holder has it.
    pub fn try_read_secret_for_header(&self, name: &str) -> Result<Option<String>, AuthError> {
        self.read_header_under(name, || self.backend.try_lease())
    }

    fn read_header_under<L: CredentialLease>(
        &self,
        name: &str,
        lease: impl FnOnce() -> Result<L, SecretError>,
    ) -> Result<Option<String>, AuthError> {
        self.ready()?;
        let Some(login) = self
            .stored
            .as_ref()
            .and_then(Stored::login)
            .filter(|_| name == self.config.access_secret)
        else {
            return Ok(None);
        };
        let lease = lease()?;
        self.check_current(&lease)?;
        self.check_expiry(login.expires_at)?;
        let access = login.read_access(&lease)?;
        self.check_expiry(login.expires_at)?;
        Ok(Some(access))
    }

    fn unix_time(&self) -> Result<Duration, AuthError> {
        #[cfg(test)]
        if let Some(clock) = self.test_clock {
            return Ok(clock());
        }
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| AuthError::InvalidTokenResponse)
    }

    fn check_expiry(&self, expires_at: Option<Deadline>) -> Result<(), AuthError> {
        if let Some(expires) = expires_at {
            if self.unix_time()? >= expires.elapsed().ok_or(AuthError::CorruptSession)? {
                return Err(AuthError::ExpiredToken);
            }
        }
        Ok(())
    }
}

/// Whether `next` is `previous` refreshed: the same login, under the same revision.
fn refreshed(previous: Option<&Stored>, next: Option<&Stored>) -> bool {
    match (
        previous.and_then(Stored::login),
        next.and_then(Stored::login),
    ) {
        (Some(previous), Some(next)) => refresh::same_login(previous, next),
        _ => false,
    }
}

fn encode(stored: &impl Serialize) -> Result<String, AuthError> {
    serde_json::to_string(stored).map_err(|_| AuthError::CorruptSession)
}

/// The persisted revision of the committed record, read under `lease`; 0 when there is none.
pub fn committed_revision(lease: &impl CredentialLease) -> Result<u64, AuthError> {
    Ok(read_record(lease)?.map_or(0, |stored| stored.revision()))
}

fn read_record(backend: &impl CredentialLease) -> Result<Option<Stored>, AuthError> {
    let raw = backend
        .read_credential(SESSION)
        .map_err(|error| match error {
            SecretError::InvalidData(_) => AuthError::CorruptSession,
            error => error.into(),
        })?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let stored = serde_json::from_str(&raw).map_err(|_| AuthError::CorruptSession)?;
    let valid = match &stored {
        Stored::Login(login) => {
            login.v == VERSION
                && login.slot <= 1
                && !login.subject.is_empty()
                && login
                    .expires_at
                    .is_none_or(|expires| expires.elapsed().is_some())
                && check_app_name(&login.access_secret).is_ok()
        }
        Stored::SignedOut(record) => {
            record.v == VERSION
                && check_app_name(&record.access_secret).is_ok()
                && matches!(record.cleanup.as_slice(), [] | [0] | [1] | [0, 1])
        }
    };
    (valid && stored.revision() != 0)
        .then_some(Some(stored))
        .ok_or(AuthError::CorruptSession)
}

fn retryable_storage(error: AuthError) -> bool {
    matches!(
        error,
        AuthError::Locked
            | AuthError::Storage
            | AuthError::StorageUnavailable
            | AuthError::StorageBusy
            | AuthError::StorageIndeterminate
    )
}

fn write_confirmed(
    backend: &impl CredentialLease,
    key: &str,
    value: Option<&str>,
) -> Result<(), AuthError> {
    confirm_write(backend, backend.write_credential(key, value))
}

fn confirm_write(
    backend: &impl CredentialLease,
    written: Result<(), SecretError>,
) -> Result<(), AuthError> {
    match written {
        Err(SecretError::DurabilityUnknown(_)) => backend
            .confirm_durability()
            .map_err(|_| AuthError::StorageIndeterminate),
        result => result.map_err(AuthError::from),
    }
}

fn token_hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token))
}

fn access_tag(metadata: &str, access: &str) -> String {
    format!(
        "{:x}",
        Sha256::new()
            .chain_update(metadata)
            .chain_update(b"\n")
            .chain_update(access)
            .finalize()
    )
}

fn callback_code(
    raw: &str,
    expected: &Url,
    state: &str,
    issuer: &str,
    state_matches: impl FnOnce(&str, &str) -> bool,
) -> Result<String, AuthError> {
    let url = parse_callback(raw)
        .filter(|url| {
            url.scheme() == expected.scheme()
                && url.host() == expected.host()
                && url.port() == expected.port()
                && url.path() == expected.path()
        })
        .ok_or(AuthError::InvalidCallback)?;
    let mut fields = BTreeMap::new();
    for (name, value) in url.query_pairs() {
        if fields.insert(name, value).is_some() {
            return Err(AuthError::InvalidCallback);
        }
    }
    if expected
        .query_pairs()
        .any(|(name, value)| fields.get(&name) != Some(&value))
    {
        return Err(AuthError::InvalidCallback);
    }
    let received = fields.get("state").ok_or(AuthError::StateMismatch)?;
    if !state_matches(state, received) {
        return Err(AuthError::StateMismatch);
    }
    if fields.get("iss").is_some_and(|value| value != issuer) {
        return Err(AuthError::IssuerMismatch);
    }
    if let Some(error) = fields.get("error") {
        return Err(if error == "access_denied" {
            AuthError::AccessDenied
        } else {
            AuthError::AuthorizationRefused
        });
    }
    fields
        .remove("code")
        .filter(|code| !code.is_empty())
        .map(|code| code.into_owned())
        .ok_or(AuthError::InvalidCallback)
}

fn next_generation(current: u64) -> Result<u64, AuthError> {
    current.checked_add(1).ok_or(AuthError::GenerationExhausted)
}

#[path = "refresh.rs"]
mod refresh;
pub use refresh::{Commit, Prepared, Refresh, RefreshCompletion, RefreshRequest, Refreshed};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
