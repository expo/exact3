//! Session-scoped native host adapter for `@exact/oauth`
//! (LLP 1209.003 D1 row 2, LLP 1172.008 E2/E3/E7/E12).
//!
//! Provides OS-CSPRNG RFC 7636 PKCE S256 verifier/challenge and CSRF state generation,
//! constant-time state verification, single-flight rotating refresh coalescing fenced by
//! monotonic `auth_epoch`, origin-validated sign-out revocation & secret clearing, zero
//! token leakage in Debug/error output, and deterministic `destroy()`.
#![forbid(unsafe_code)]

use crate::{
    base64url_encode, validate_endpoint_origin, OAuthClient, OAuthError, ProviderConfig, TokenSet,
    PACKAGE_ID,
};
pub use exact_grants::Origin;
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::{CallOrigin, DoorError, ModuleDoor};
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Cryptographically secure randomness source for OAuth CSRF `state` and PKCE `code_verifier`.
pub trait OAuthCsprng: Send {
    fn fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), OAuthError>;
}

/// OS CSPRNG reading cryptographically random bytes from the host OS entropy source.
#[derive(Default)]
pub struct OsCsprng;

impl OAuthCsprng for OsCsprng {
    fn fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), OAuthError> {
        #[cfg(unix)]
        {
            use std::io::Read;
            let mut file = std::fs::File::open("/dev/urandom").map_err(|e| {
                OAuthError::Unavailable(format!("OS CSPRNG /dev/urandom unavailable: {e}"))
            })?;
            file.read_exact(dest)
                .map_err(|e| OAuthError::Unavailable(format!("OS CSPRNG read failed: {e}")))?;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = dest;
            Err(OAuthError::Unavailable(
                "OS CSPRNG requires platform entropy provider on non-Unix targets".into(),
            ))
        }
    }
}

/// Generates a 43-char RFC 7636 base64url token backed by 32 bytes (256 bits) from `rng`.
pub fn generate_csprng_token(rng: &mut dyn OAuthCsprng) -> Result<String, OAuthError> {
    let mut bytes = [0u8; 32];
    rng.fill_bytes(&mut bytes)?;
    Ok(base64url_encode(&bytes))
}

/// Options for [`OAuthNativeHost::sign_out_with`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignOutOptions {
    /// Open the provider's `end_session_endpoint` after revoking tokens to clear the browser session.
    pub end_session: bool,
    /// Optional override for `post_logout_redirect_uri`; defaults to `ProviderConfig::redirect_uri`.
    pub post_logout_redirect_uri: Option<String>,
}

/// Result of [`OAuthNativeHost::sign_out_with`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignOutOutcome {
    /// Whether token revocation ran against `revocation_endpoint`.
    pub revoked: bool,
    /// Whether RP-initiated browser logout completed against `end_session_endpoint`.
    pub end_session_completed: bool,
    /// Populated with `"end_session"` when `end_session` was requested and the browser step
    /// could not finish (or no `end_session_endpoint` is configured); local sign-out still holds.
    pub code: Option<String>,
}

/// Thin OAuth network/browser exchange edge injected into `OAuthNativeHost`.
pub trait OAuthEdge: Send {
    fn exchange_code(
        &mut self,
        authorize_url: &str,
        code_verifier: &str,
        expected_state: &str,
        now_unix_secs: i64,
    ) -> Result<(BTreeMap<String, String>, TokenSet), OAuthError>;

    fn exchange_refresh(
        &mut self,
        token_endpoint: &str,
        refresh_token: &str,
        now_unix_secs: i64,
    ) -> Result<TokenSet, OAuthError>;

    fn revoke_token(&mut self, revocation_endpoint: &str, token: &str) -> Result<(), OAuthError>;

    /// Launches RP-initiated logout at `logout_url` and returns the callback URL (or error if
    /// the provider did not redirect back / no logout bridge is bound).
    fn end_session(
        &mut self,
        _logout_url: &str,
        _post_logout_redirect_uri: &str,
        _expected_state: &str,
    ) -> Result<(), OAuthError> {
        Err(OAuthError::Unavailable(
            "no platform OAuth end-session bridge bound".into(),
        ))
    }

    fn destroy(&mut self);
}

/// Honest refusal edge used when no platform OAuth transport bridge is bound (LLP 1172.008 E12).
#[derive(Default)]
pub struct UnboundOAuthEdge {
    destroyed: bool,
}

impl OAuthEdge for UnboundOAuthEdge {
    fn exchange_code(
        &mut self,
        _authorize_url: &str,
        _code_verifier: &str,
        _expected_state: &str,
        _now_unix_secs: i64,
    ) -> Result<(BTreeMap<String, String>, TokenSet), OAuthError> {
        Err(OAuthError::Unavailable(
            "no platform OAuth exchange bridge bound".into(),
        ))
    }

    fn exchange_refresh(
        &mut self,
        _token_endpoint: &str,
        _refresh_token: &str,
        _now_unix_secs: i64,
    ) -> Result<TokenSet, OAuthError> {
        Err(OAuthError::Unavailable(
            "no platform OAuth refresh bridge bound".into(),
        ))
    }

    fn revoke_token(&mut self, _revocation_endpoint: &str, _token: &str) -> Result<(), OAuthError> {
        Err(OAuthError::Unavailable(
            "no platform OAuth revocation bridge bound".into(),
        ))
    }

    fn destroy(&mut self) {
        self.destroyed = true;
    }
}

/// Derives a valid 43-char RFC 7636 PKCE verifier from caller-supplied CSPRNG bytes.
pub fn derive_pkce_verifier(seed_bytes: &[u8]) -> String {
    let digest = Sha256::digest(seed_bytes);
    base64url_encode(&digest)
}

/// Constant-time comparison preventing timing side-channels on OAuth CSRF state values.
pub fn constant_time_state_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RefreshFlightHandle {
    session_id: u64,
    generation: u64,
    request_id: u64,
    flight_id: u64,
    auth_epoch: u64,
}

/// Handle returned by [`OAuthNativeHost::begin_refresh`] representing an admitted in-flight
/// token refresh bound to the originating door's `(session_id, generation)`, its `request_id`
/// and the `auth_epoch` it was admitted under. Neither `Clone` nor `Debug`-leaky: the refresh
/// token is printed as `<redacted>`.
pub struct PendingRefreshFlight {
    token_endpoint: String,
    refresh_token: String,
    flight: RefreshFlightHandle,
}

impl PendingRefreshFlight {
    pub fn request_id(&self) -> u64 {
        self.flight.request_id
    }

    pub fn session_id(&self) -> u64 {
        self.flight.session_id
    }

    pub fn generation(&self) -> u64 {
        self.flight.generation
    }

    pub fn token_endpoint(&self) -> &str {
        &self.token_endpoint
    }

    /// The refresh token the platform edge exchanges; never printed.
    pub fn refresh_token(&self) -> &str {
        &self.refresh_token
    }
}

impl fmt::Debug for PendingRefreshFlight {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingRefreshFlight")
            .field("session_id", &self.flight.session_id)
            .field("generation", &self.flight.generation)
            .field("request_id", &self.flight.request_id)
            .field("auth_epoch", &self.flight.auth_epoch)
            .field("token_endpoint", &self.token_endpoint)
            .field("refresh_token", &"<redacted>")
            .finish()
    }
}

/// A flight another session's door refused, handed back untouched with its outcome so the
/// door that minted it can still finish it.
pub struct ForeignRefreshFlight {
    pub flight: PendingRefreshFlight,
    pub outcome: Result<TokenSet, OAuthError>,
    pub error: DoorError,
}

/// Why [`OAuthNativeHost::finish_refresh`] did not complete a flight.
pub enum FinishRefreshError {
    /// The flight belongs to another session's door.
    Foreign(Box<ForeignRefreshFlight>),
    /// The flight was refused, or failed, on this door.
    Door(DoorError),
}

impl FinishRefreshError {
    pub fn door_error(&self) -> &DoorError {
        match self {
            Self::Foreign(foreign) => &foreign.error,
            Self::Door(error) => error,
        }
    }
}

impl From<DoorError> for FinishRefreshError {
    fn from(err: DoorError) -> Self {
        Self::Door(err)
    }
}

impl From<FinishRefreshError> for DoorError {
    fn from(err: FinishRefreshError) -> Self {
        match err {
            FinishRefreshError::Foreign(foreign) => foreign.error,
            FinishRefreshError::Door(error) => error,
        }
    }
}

/// Prints the flight redacted and never the outcome's tokens.
impl fmt::Debug for FinishRefreshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Foreign(foreign) => f
                .debug_struct("Foreign")
                .field("flight", &foreign.flight)
                .field("outcome", &"<redacted>")
                .field("error", &foreign.error)
                .finish(),
            Self::Door(error) => f.debug_tuple("Door").field(error).finish(),
        }
    }
}

/// Session-scoped native host for `@exact/oauth` executing behind `ModuleDoor` (`Binding::Real`).
/// Implements custom `Debug` that redacts all access/refresh tokens.
pub struct OAuthNativeHost<E: OAuthEdge> {
    client: OAuthClient,
    config: ProviderConfig,
    edge: E,
    csprng: Box<dyn OAuthCsprng>,
    granted_origins: BTreeSet<Origin>,
    now_unix_secs: i64,
    auth_epoch: u64,
    login_id: Option<u64>,
    next_login_id: u64,
    next_flight_id: u64,
    in_flight_refresh: Option<RefreshFlightHandle>,
    last_refreshed_epoch: Option<u64>,
    destroyed: bool,
}

impl<E: OAuthEdge> fmt::Debug for OAuthNativeHost<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthNativeHost")
            .field("issuer", &self.config.issuer)
            .field("has_tokens", &self.client.tokens().is_some())
            .field("rotation_epoch", &self.rotation_epoch())
            .field("auth_epoch", &self.auth_epoch)
            .field("destroyed", &self.destroyed)
            .finish()
    }
}

impl<E: OAuthEdge> OAuthNativeHost<E> {
    pub fn new(
        config: ProviderConfig,
        edge: E,
        granted_origins: BTreeSet<Origin>,
        now_unix_secs: i64,
    ) -> Self {
        let client = OAuthClient::new(config.clone());
        Self {
            client,
            config,
            edge,
            csprng: Box::new(OsCsprng),
            granted_origins,
            now_unix_secs,
            auth_epoch: 0,
            login_id: None,
            next_login_id: 0,
            next_flight_id: 0,
            in_flight_refresh: None,
            last_refreshed_epoch: None,
            destroyed: false,
        }
    }

    pub fn with_csprng(mut self, csprng: impl OAuthCsprng + 'static) -> Self {
        self.csprng = Box::new(csprng);
        self
    }

    pub fn edge(&self) -> &E {
        &self.edge
    }

    pub fn edge_mut(&mut self) -> &mut E {
        &mut self.edge
    }

    pub fn is_destroyed(&self) -> bool {
        self.destroyed
    }

    pub fn has_tokens(&self) -> bool {
        self.client.tokens().is_some()
    }

    pub fn auth_epoch(&self) -> u64 {
        self.auth_epoch
    }

    /// Stable identity of the active login across token refreshes; changes on every new `sign_in`
    /// and clears on `sign_out` / `destroy`.
    pub fn login_id(&self) -> Option<u64> {
        self.login_id
    }

    /// Authorizes a 401 retry ONLY when `captured_login_id` still matches the active login.
    /// Returns `SignedOut` when nobody is signed in, `SessionChanged` when another account
    /// (or a newer login) replaced the original one, and `Ok(access_token)` otherwise.
    pub fn authorize_retry_after_401(&self, captured_login_id: u64) -> Result<&str, OAuthError> {
        match self.login_id {
            None => Err(OAuthError::SignedOut),
            Some(current) if current != captured_login_id => Err(OAuthError::SessionChanged),
            Some(_) => self
                .client
                .tokens()
                .map(|t| t.access_token.as_str())
                .ok_or(OAuthError::SignedOut),
        }
    }

    pub fn rotation_epoch(&self) -> u64 {
        self.client.tokens().map_or(0, |t| t.rotation_epoch)
    }

    pub fn set_clock(&mut self, now_unix_secs: i64) {
        self.now_unix_secs = now_unix_secs;
    }

    /// Runs `signIn` through `ModuleDoor`, generating independent OS-CSPRNG `state` and PKCE S256
    /// `code_verifier`, verifying RFC 9207 `iss` and constant-time state equality, and bumping
    /// `auth_epoch` so stale in-flight refreshes cannot overwrite newly signed-in credentials.
    pub fn sign_in(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        issuer: &str,
    ) -> Result<Json, DoorError> {
        self.retire_stale_flight(door, coords);
        let args = BTreeMap::from([("issuer".into(), json!(issuer))]);
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "signIn",
            &args,
            owner,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )?;
        if !matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            door.cancel_call(coords, ctx.request_id);
            return Err(DoorError::Busy {
                resource: "session".into(),
            });
        }
        let state = generate_csprng_token(self.csprng.as_mut())
            .map_err(|err| map_oauth_error(err, door, coords, ctx.request_id))?;
        let verifier = generate_csprng_token(self.csprng.as_mut())
            .map_err(|err| map_oauth_error(err, door, coords, ctx.request_id))?;
        let pending = self
            .client
            .begin_authorize(
                &state,
                &verifier,
                None,
                &BTreeMap::new(),
                &self.granted_origins,
            )
            .map_err(|err| map_oauth_error(err, door, coords, ctx.request_id))?;

        let (cb_params, tokens) = self
            .edge
            .exchange_code(
                &pending.authorize_url,
                &pending.code_verifier,
                &pending.state,
                self.now_unix_secs,
            )
            .map_err(|err| map_oauth_error(err, door, coords, ctx.request_id))?;

        let received_state = cb_params.get("state").map(String::as_str).unwrap_or("");
        if !constant_time_state_eq(received_state, &pending.state) {
            return Err(map_oauth_error(
                OAuthError::StateMismatch,
                door,
                coords,
                ctx.request_id,
            ));
        }
        let (_code, _consumed) = self
            .client
            .verify_callback(&cb_params)
            .map_err(|err| map_oauth_error(err, door, coords, ctx.request_id))?;

        let stored = self
            .client
            .store_tokens(tokens, pending.nonce.as_deref(), self.now_unix_secs)
            .map_err(|err| map_oauth_error(err, door, coords, ctx.request_id))?;
        self.auth_epoch = self.auth_epoch.wrapping_add(1);
        self.next_login_id = self.next_login_id.wrapping_add(1);
        self.login_id = Some(self.next_login_id);
        self.in_flight_refresh = None;
        self.last_refreshed_epoch = None;
        let value = json!({
            "accessToken": stored.access_token,
            "expiresAtSecs": stored.expires_at_secs,
        });
        door.deliver_reply(coords, ctx.request_id, &Ok(value.clone()))?;
        Ok(value)
    }

    /// Admits a `refresh` call through `ModuleDoor` and returns either an immediately coalesced
    /// reply (if another caller already rotated past `observed_epoch`) or a `PendingRefreshFlight`
    /// fenced by the current `auth_epoch`.
    pub fn begin_refresh(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        observed_epoch: Option<u64>,
    ) -> Result<Result<Json, PendingRefreshFlight>, DoorError> {
        self.retire_stale_flight(door, coords);
        let args = BTreeMap::from([("issuer".into(), json!(self.config.issuer))]);
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "refresh",
            &args,
            owner,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )?;
        if !matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            door.cancel_call(coords, ctx.request_id);
            return Err(DoorError::Busy {
                resource: "session".into(),
            });
        }
        if let (Some(obs), Some(current)) = (observed_epoch, self.client.tokens()) {
            if current.rotation_epoch > obs
                && self.last_refreshed_epoch == Some(current.rotation_epoch)
            {
                let value = json!({
                    "accessToken": current.access_token,
                    "expiresAtSecs": current.expires_at_secs,
                });
                door.deliver_reply(coords, ctx.request_id, &Ok(value.clone()))?;
                return Ok(Ok(value));
            }
        }
        let (token_endpoint, refresh_token) = self
            .client
            .prepare_refresh(&self.granted_origins)
            .map_err(|err| map_oauth_error(err, door, coords, ctx.request_id))?;
        self.next_flight_id = self.next_flight_id.wrapping_add(1);
        let flight = RefreshFlightHandle {
            session_id: door.session_id,
            generation: door.generation,
            request_id: ctx.request_id,
            flight_id: self.next_flight_id,
            auth_epoch: self.auth_epoch,
        };
        self.in_flight_refresh = Some(flight);
        Ok(Err(PendingRefreshFlight {
            token_endpoint,
            refresh_token,
            flight,
        }))
    }

    /// Completes an admitted refresh flight ONLY if `auth_epoch` and the active flight handle
    /// still match (preventing a slow in-flight refresh from resurrecting credentials after
    /// `sign_out()`, a new `sign_in()`, or `destroy()`).
    ///
    /// A flight minted by another session's door is handed back untouched, with its outcome, in
    /// [`FinishRefreshError::Foreign`], so its own door can still finish it. A flight from an
    /// earlier generation of this door has its request retired, releasing the lease it held, and
    /// is refused; so is one whose request is no longer pending here.
    pub fn finish_refresh(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        pending: PendingRefreshFlight,
        outcome: Result<TokenSet, OAuthError>,
    ) -> Result<Json, FinishRefreshError> {
        let flight = pending.flight;
        // A foreign flight goes back intact even from a destroyed host: its own door may be live.
        if flight.session_id != door.session_id || flight.generation > door.generation {
            return Err(FinishRefreshError::Foreign(Box::new(
                ForeignRefreshFlight {
                    flight: pending,
                    outcome,
                    error: refresh_flight_error(
                        "ForeignRefreshFlight",
                        "refresh completion does not belong to this session",
                    ),
                },
            )));
        }
        if self.destroyed {
            return Err(FinishRefreshError::Door(stale_refresh_error()));
        }
        if flight.generation < door.generation {
            door.retire_stale_call(coords, flight.request_id);
            if self.in_flight_refresh == Some(flight) {
                self.in_flight_refresh = None;
            }
            return Err(FinishRefreshError::Door(refresh_flight_error(
                "StaleRefreshFlight",
                "refresh completion belongs to an earlier generation of this session",
            )));
        }
        let owned = door
            .issue_callback_authority(flight.request_id)
            .is_some_and(|a| {
                a.session_id == flight.session_id && a.generation == flight.generation
            });
        if !owned {
            if self.in_flight_refresh == Some(flight) {
                self.in_flight_refresh = None;
            }
            return Err(FinishRefreshError::Door(refresh_flight_error(
                "StaleRefreshFlight",
                "refresh request is no longer pending on this door",
            )));
        }
        if self.auth_epoch != flight.auth_epoch || self.in_flight_refresh != Some(flight) {
            if self.in_flight_refresh == Some(flight) {
                self.in_flight_refresh = None;
            }
            return Err(FinishRefreshError::Door(map_oauth_error(
                OAuthError::AuthEpochStale,
                door,
                coords,
                flight.request_id,
            )));
        }
        self.in_flight_refresh = None;
        let fresh = outcome.map_err(|err| map_oauth_error(err, door, coords, flight.request_id))?;
        let stored = self
            .client
            .store_tokens(fresh, None, self.now_unix_secs)
            .map_err(|err| map_oauth_error(err, door, coords, flight.request_id))?;
        self.last_refreshed_epoch = Some(stored.rotation_epoch);
        let value = json!({
            "accessToken": stored.access_token,
            "expiresAtSecs": stored.expires_at_secs,
        });
        door.deliver_reply(coords, flight.request_id, &Ok(value.clone()))?;
        Ok(value)
    }

    /// Retires this host's in-flight refresh when its door has moved to a newer generation, so
    /// the request it holds cannot strand the next call even if the flight never comes back.
    fn retire_stale_flight(&mut self, door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry) {
        if let Some(flight) = self.in_flight_refresh {
            if flight.session_id == door.session_id && flight.generation < door.generation {
                door.retire_stale_call(coords, flight.request_id);
                self.in_flight_refresh = None;
            }
        }
    }

    /// Runs `refresh` through `ModuleDoor` with single-flight epoch coalescing and `auth_epoch` fencing.
    pub fn refresh_coalesced(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        observed_epoch: Option<u64>,
    ) -> Result<Json, DoorError> {
        match self.begin_refresh(door, coords, owner, observed_epoch)? {
            Ok(coalesced) => Ok(coalesced),
            Err(pending) => {
                let outcome = self.edge.exchange_refresh(
                    &pending.token_endpoint,
                    &pending.refresh_token,
                    self.now_unix_secs,
                );
                Ok(self.finish_refresh(door, coords, pending, outcome)?)
            }
        }
    }

    /// Validates `revocation_endpoint` against granted `net.fetch` origins BEFORE sending any token,
    /// revokes the active refresh/access token when configured, bumps `auth_epoch` to fence any
    /// in-flight refresh, and clears all stored secrets before allowing logout UI.
    ///
    /// The in-flight refresh handle is kept: the epoch bump already refuses its outcome, and the
    /// handle is what lets `retire_stale_flight` release the door request it holds once the
    /// generation passes.
    pub fn sign_out(&mut self) -> Result<(), OAuthError> {
        let _ = self.sign_out_with(SignOutOptions::default())?;
        Ok(())
    }

    /// Signs out and optionally performs RP-initiated browser logout (`options.end_session = true`)
    /// after token revocation completes, validating `end_session_endpoint` against `granted_origins`
    /// and passing `id_token_hint`, `client_id`, `post_logout_redirect_uri`, and CSPRNG CSRF `state`.
    pub fn sign_out_with(&mut self, options: SignOutOptions) -> Result<SignOutOutcome, OAuthError> {
        self.auth_epoch = self.auth_epoch.wrapping_add(1);
        self.login_id = None;
        let id_token_hint = self.client.tokens().and_then(|t| t.id_token.clone());
        let token = self.client.tokens().and_then(|t| {
            t.refresh_token
                .clone()
                .or_else(|| Some(t.access_token.clone()))
        });
        let mut revoked = false;
        let mut revoke_err: Option<OAuthError> = None;
        if let (Some(ep), Some(tok)) = (self.config.revocation_endpoint.as_deref(), token) {
            if let Err(err) =
                validate_endpoint_origin(ep, &self.granted_origins, self.config.allow_lan_dev_http)
            {
                let _ = self.client.complete_revocation(true);
                self.last_refreshed_epoch = None;
                return Err(err);
            }
            match self.edge.revoke_token(ep, &tok) {
                Ok(()) => revoked = true,
                Err(err) => revoke_err = Some(err),
            }
        }
        // Always clear local tokens even when remote revocation fails so credentials never remain live.
        self.client.complete_revocation(true)?;
        self.last_refreshed_epoch = None;
        if let Some(err) = revoke_err {
            return Err(err);
        }
        if !options.end_session {
            return Ok(SignOutOutcome {
                revoked,
                end_session_completed: false,
                code: None,
            });
        }
        let redirect_uri = options
            .post_logout_redirect_uri
            .as_deref()
            .unwrap_or(&self.config.redirect_uri);
        let logout_state = generate_csprng_token(self.csprng.as_mut())?;
        let Some(logout_url) = self.client.build_logout_url(
            redirect_uri,
            id_token_hint.as_deref(),
            &logout_state,
            &self.granted_origins,
        )?
        else {
            return Ok(SignOutOutcome {
                revoked,
                end_session_completed: false,
                code: Some("end_session".into()),
            });
        };
        match self
            .edge
            .end_session(&logout_url, redirect_uri, &logout_state)
        {
            Ok(()) => Ok(SignOutOutcome {
                revoked,
                end_session_completed: true,
                code: None,
            }),
            Err(err @ OAuthError::UngrantedOrigin(_)) => Err(err),
            Err(_) => Ok(SignOutOutcome {
                revoked,
                end_session_completed: false,
                code: Some("end_session".into()),
            }),
        }
    }

    /// Clears all in-memory tokens and pending PKCE state, bumps `auth_epoch`, and destroys the door.
    pub fn destroy(&mut self, door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry) {
        self.destroyed = true;
        self.auth_epoch = self.auth_epoch.wrapping_add(1);
        self.login_id = None;
        self.in_flight_refresh = None;
        let _ = self.client.complete_revocation(true);
        self.last_refreshed_epoch = None;
        self.edge.destroy();
        door.destroy(coords);
    }

    /// Runs the canonical `@exact/oauth` scenario for L0/L1/Real door-alphabet trace parity (E12).
    pub fn run_canonical_scenario(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> Result<(Json, Json), DoorError> {
        let issuer = self.config.issuer.clone();
        let signed = self.sign_in(door, coords, 1, &issuer)?;
        let refreshed = self.refresh_coalesced(door, coords, 1, None)?;
        self.destroy(door, coords);
        Ok((signed, refreshed))
    }
}

fn refresh_flight_error(code: &str, message: &str) -> DoorError {
    DoorError::Custom {
        code: code.into(),
        message: message.into(),
    }
}

fn stale_refresh_error() -> DoorError {
    DoorError::Custom {
        code: "AuthEpochStale".into(),
        message: "OAuth operation failed with AuthEpochStale".into(),
    }
}

fn map_oauth_error(
    err: OAuthError,
    door: &mut ModuleDoor,
    coords: &mut HostCoordinatorRegistry,
    request_id: u64,
) -> DoorError {
    let code = match &err {
        OAuthError::StateMismatch => "StateMismatch",
        OAuthError::IssuerMismatch { .. } => "IssuerMismatch",
        OAuthError::TokenExpired { .. } => "TokenExpired",
        OAuthError::NoRefreshToken => "NoRefreshToken",
        OAuthError::AuthEpochStale => "AuthEpochStale",
        OAuthError::SessionChanged => "session_changed",
        OAuthError::SignedOut => "signed_out",
        OAuthError::Unavailable(_) => "Unavailable",
        OAuthError::UngrantedOrigin(_) => "UngrantedOrigin",
        OAuthError::InvalidPkce(_) => "InvalidPkce",
        OAuthError::MissingCode => "MissingCode",
        OAuthError::InvalidIdToken(_) => "InvalidIdToken",
        OAuthError::RevocationRequiredBeforeLogout => "RevocationRequiredBeforeLogout",
        OAuthError::RevocationFailed(_) => "RevocationFailed",
    };
    let _ = door.deliver_reply(coords, request_id, &Err(code.into()));
    // Never include secret tokens in error messages.
    DoorError::Custom {
        code: code.into(),
        message: format!("OAuth operation failed with {code}"),
    }
}
