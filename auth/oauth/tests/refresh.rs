//! A refresh of the committed login (LLP 1146 D2, LLP 1172.009 E5, E15): it rotates the pair
//! under the login's revision, one handle's flight keeps every other handle from sending the
//! same refresh token until its answer is committed, its answer is committed whatever became
//! of the caller that asked and however long the store keeps it waiting, a login signed in
//! after a sign-out never waits on its predecessor's flight, only the provider's
//! `invalid_grant` object signs the account out, and a refresh that failed otherwise keeps
//! the stored token.
use exact_auth_oauth::{AccountState, AuthConfig, AuthError, AuthSessionController, Commit};
use exact_auth_oauth::{LoopbackHttpTransport, Prepared, RefreshCompletion, Refreshed};
use exact_auth_oauth::{TokenResponse, TokenTransport};
use exact_auth_test_idp::{FaultConfig, IdpConfig, TestIdp};
use exact_secrets::{CredentialLease, Flight, LeasedBackend, OAuthMemoryStore};
use exact_secrets::{SecretError, TypedBackend};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::time::Duration;
use url::Url;

const ACCESS: &str = "auth.access_token";
const SESSION: &str = "auth.session";
const REFRESH: [&str; 2] = [
    "auth.rslot.1ab196fdd4d9b433.0",
    "auth.rslot.1ab196fdd4d9b433.1",
];
const ACCESS_SLOTS: [&str; 2] = [
    "auth.slot.1ab196fdd4d9b433.0",
    "auth.slot.1ab196fdd4d9b433.1",
];
const BOUND: Duration = Duration::from_secs(10);

/// The memory store, whose next waiting leases can be refused as busy, as a store whose
/// lease another holder kept past the wait refuses them, whose next session record reads can
/// find it unreadable, and whose flights can be granted to every asker, as a store that keeps
/// none would, or all named alike.
#[derive(Default)]
struct Store {
    inner: OAuthMemoryStore,
    busy: AtomicUsize,
    corrupt: AtomicUsize,
    flightless: AtomicBool,
    one_flight: AtomicBool,
}

impl Store {
    fn refuse_leases(&self, count: usize) {
        self.busy.store(count, SeqCst);
    }
}

/// A lease on [`Store`], whose session record reads as no record while the store has
/// unreadable reads left.
struct Lease<'a, L> {
    corrupt: &'a AtomicUsize,
    inner: L,
}

impl<L: CredentialLease> CredentialLease for Lease<'_, L> {
    fn read_credential(&self, name: &str) -> Result<Option<String>, SecretError> {
        let spent = |n: usize| n.checked_sub(1);
        if name == SESSION && self.corrupt.fetch_update(SeqCst, SeqCst, spent).is_ok() {
            return Ok(Some("not a record".into()));
        }
        self.inner.read_credential(name)
    }

    fn write_credential(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        self.inner.write_credential(name, value)
    }

    fn write_credential_if(
        &self,
        name: &str,
        value: Option<&str>,
        permit: &mut dyn FnMut() -> bool,
    ) -> Result<bool, SecretError> {
        self.inner.write_credential_if(name, value, permit)
    }

    fn confirm_durability(&self) -> Result<(), SecretError> {
        self.inner.confirm_durability()
    }
}

impl TypedBackend for Store {
    fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError> {
        self.inner.read_typed(name)
    }

    fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        self.inner.write_typed(name, value)
    }
}

impl LeasedBackend for Store {
    fn lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        if self
            .busy
            .fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(SecretError::Busy);
        }
        let corrupt = &self.corrupt;
        Ok(Lease {
            corrupt,
            inner: self.inner.lease()?,
        })
    }

    fn try_lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        self.inner.try_lease()
    }

    fn try_flight(&self, name: &str) -> Result<Flight, SecretError> {
        match (self.flightless.load(SeqCst), self.one_flight.load(SeqCst)) {
            (true, _) => Ok(Flight::new(())),
            (false, true) => self.inner.try_flight("auth.flight.one"),
            (false, false) => self.inner.try_flight(name),
        }
    }
}

type Controller<'a> = AuthSessionController<'a, Store, LoopbackHttpTransport>;

fn config(idp: &TestIdp) -> AuthConfig {
    AuthConfig {
        issuer: idp.issuer().to_owned(),
        authorization_endpoint: format!("{}/oauth/authorize", idp.issuer()),
        token_endpoint: format!("{}/oauth/token", idp.issuer()),
        client_id: "notes".into(),
        scopes: vec!["offline_access".into()],
        callback_uri: "notes://login/callback".into(),
        access_secret: ACCESS.into(),
    }
}

fn controller<'a>(idp: &TestIdp, store: &'a Store) -> Controller<'a> {
    let mut controller =
        AuthSessionController::new(config(idp), store, LoopbackHttpTransport).unwrap();
    controller.load_initial().unwrap();
    controller
}

/// Sign Alice in through `controller`.
fn sign_in<T: TokenTransport>(controller: &mut AuthSessionController<'_, Store, T>) {
    let request = controller.begin_sign_in().unwrap();
    let mut url = Url::parse(&request.authorize_url).unwrap();
    url.query_pairs_mut().append_pair("account", "alice");
    let agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .build()
        .new_agent();
    let response = agent.get(url.as_str()).call().unwrap();
    let callback = response.headers()["Location"].to_str().unwrap();
    let outcome = controller.complete_callback(request.nonce_generation, callback);
    assert!(outcome.unwrap().ok);
}

fn read(store: &Store, key: &str) -> Option<String> {
    store.lease().unwrap().read_credential(key).unwrap()
}

/// The session record and both slots' pairs.
fn records(store: &Store) -> Vec<Option<String>> {
    let keys = [
        SESSION,
        ACCESS_SLOTS[0],
        REFRESH[0],
        ACCESS_SLOTS[1],
        REFRESH[1],
    ];
    keys.into_iter().map(|key| read(store, key)).collect()
}

/// The refresh token the committed record names.
fn stored_refresh(store: &Store) -> String {
    REFRESH
        .into_iter()
        .find_map(|key| read(store, key))
        .unwrap()
}

/// A signed-in account's refresh, sent, its answer held by the caller.
fn answered(live: &Controller<'_>) -> RefreshCompletion {
    match live.begin_refresh() {
        Ok(Prepared::Send(request)) => request.send(&LoopbackHttpTransport),
        _ => panic!("a refresh to send"),
    }
}

/// What the provider answers a refresh grant for `token`.
fn grant(idp: &TestIdp, token: &str) -> u16 {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([("grant_type", "refresh_token"), ("refresh_token", token)])
        .finish();
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();
    let url = format!("{}/oauth/token", idp.issuer());
    let response = agent
        .post(&url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(form.as_bytes())
        .unwrap();
    response.status().as_u16()
}

#[test]
fn a_refresh_rotates_the_pair_and_keeps_the_login() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    let mut live = controller(&idp, &store);
    sign_in(&mut live);
    let mut beside = controller(&idp, &store);
    let (generation, revision) = (live.snapshot().generation, live.committed());
    let access = live.read_secret_for_header(ACCESS).unwrap().unwrap();
    let spent = stored_refresh(&store);

    assert_eq!(live.refresh_access(), Ok(Refreshed::Committed));
    assert_eq!(idp.refreshes(), 1);
    assert_eq!(
        (live.snapshot().generation, live.committed()),
        (generation, revision)
    );
    assert_eq!(live.turn(), 1);
    let rotated = live.read_secret_for_header(ACCESS).unwrap().unwrap();
    assert_ne!(rotated, access);
    let kept = stored_refresh(&store);
    assert_ne!(kept, spent);
    let after = records(&store);
    assert!(after[1].is_none() && after[2].is_none());
    // The provider spent the old refresh token; the stored one is the rotated one.
    assert_eq!(grant(&idp, &spent), 400);

    // Another handle follows the refresh as the same login: its generation stays.
    assert_eq!(beside.try_follow_store(), Ok(true));
    assert_eq!(beside.snapshot().generation, generation);
    assert_eq!(
        beside.read_secret_for_header(ACCESS).unwrap(),
        Some(rotated)
    );
    assert_eq!(beside.refresh_access(), Ok(Refreshed::Committed));
    // Three grants: two refreshes and the spent token's refusal.
    assert_eq!((beside.turn(), idp.refreshes()), (2, 3));
}

/// One refresh token went to the provider once, and was committed once.
fn single_flight(refreshes: u64, outcomes: &[Result<Refreshed, AuthError>]) -> Result<(), String> {
    let committed = outcomes
        .iter()
        .filter(|outcome| **outcome == Ok(Refreshed::Committed))
        .count();
    match (refreshes, committed) {
        (1, 1) if !outcomes.contains(&Ok(Refreshed::SignedOut)) => Ok(()),
        seen => Err(format!(
            "{seen:?} refreshes sent and committed: {outcomes:?}"
        )),
    }
}

/// Two handles refresh one login while the first one's answer is held; with `flightless`, a
/// store that keeps no flight between them.
fn two_handles(flightless: bool) -> (u64, Vec<Result<Refreshed, AuthError>>) {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    store.flightless.store(flightless, SeqCst);
    let mut first = controller(&idp, &store);
    sign_in(&mut first);
    let mut second = controller(&idp, &store);
    let late = second.refresh().unwrap();
    idp.hold_refresh();
    let refresh = first.refresh().unwrap();
    let mut outcomes = std::thread::scope(|scope| {
        let sent = scope.spawn(|| refresh.run(&store, &LoopbackHttpTransport).result());
        assert!(idp.wait_refresh_held(BOUND));
        let joined = second.refresh_access();
        idp.release_refresh();
        vec![sent.join().unwrap(), joined]
    });
    // A refresh prepared from the record as it was before the commit sends nothing.
    outcomes.push(late.run(&store, &LoopbackHttpTransport).result());
    (idp.refreshes(), outcomes)
}

#[test]
fn seeded_two_handles_refresh_one_token_twice() {
    let (refreshes, outcomes) = two_handles(false);
    assert_eq!(
        outcomes[1..],
        [Ok(Refreshed::Joined), Ok(Refreshed::Superseded)]
    );
    single_flight(refreshes, &outcomes).unwrap();

    // The seed: a store that grants every flight, so the second handle sends the same
    // refresh token, which the provider has already spent.
    let (refreshes, outcomes) = two_handles(true);
    assert_eq!(refreshes, 2);
    assert!(single_flight(refreshes, &outcomes).is_err());
}

#[test]
fn a_flight_holds_other_handles_until_its_answer_is_committed() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    let mut live = controller(&idp, &store);
    sign_in(&mut live);
    let mut beside = controller(&idp, &store);
    let completion = answered(&live);
    // However long the answer waits on its way to the store, no other handle sends.
    std::thread::sleep(Duration::from_millis(50));
    assert!(matches!(
        beside.begin_refresh(),
        Ok(Prepared::Done(Refreshed::Joined))
    ));
    assert_eq!(beside.refresh_access(), Ok(Refreshed::Joined));
    assert_eq!(idp.refreshes(), 1);
    assert_eq!(
        live.complete_refresh(completion).result(),
        Ok(Refreshed::Committed)
    );
    // The committed answer let its flight go: the next refresh is the newer token's.
    assert_eq!(beside.try_follow_store(), Ok(true));
    assert_eq!(beside.refresh_access(), Ok(Refreshed::Committed));
    assert_eq!((beside.turn(), idp.refreshes()), (2, 2));
}

/// After a refresh whose caller went away, the next refresh succeeds with the stored token.
fn survives(next: Result<Refreshed, AuthError>) -> Result<(), String> {
    match next {
        Ok(Refreshed::Committed) => Ok(()),
        seen => Err(format!(
            "the stored refresh token no longer refreshes: {seen:?}"
        )),
    }
}

/// Begin a refresh and let its caller go while the token request is out; with `commit`, the
/// answer is committed without its caller. Then refresh again.
fn caller_gone(commit: bool) -> Result<Refreshed, AuthError> {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    let mut caller = controller(&idp, &store);
    sign_in(&mut caller);
    let Ok(Prepared::Send(request)) = caller.begin_refresh() else {
        panic!("a refresh to send");
    };
    drop(caller);
    let completion = request.send(&LoopbackHttpTransport);
    match commit {
        true => assert_eq!(completion.commit(&store).result(), Ok(Refreshed::Committed)),
        false => drop(completion),
    }
    let mut next = controller(&idp, &store);
    assert_eq!(next.snapshot().state, AccountState::SignedIn);
    next.refresh_access()
}

#[test]
fn seeded_a_refresh_answer_dropped_with_its_caller_spends_the_login() {
    survives(caller_gone(true)).unwrap();

    // The seed: the answer goes with its caller, uncommitted; the provider has spent the
    // stored refresh token, so the next refresh signs the account out.
    let seeded = caller_gone(false);
    assert_eq!(seeded, Ok(Refreshed::SignedOut));
    assert!(survives(seeded).is_err());
}

/// Whether `outcome` left the login as it was: signed in, every record unchanged.
fn kept(
    live: &Controller<'_>,
    store: &Store,
    before: &[Option<String>],
    outcome: Result<Refreshed, AuthError>,
) -> Result<(), String> {
    match (live.snapshot().state, records(store) == before) {
        (AccountState::SignedIn, true) => Ok(()),
        seen => Err(format!("{outcome:?} did not keep the login: {seen:?}")),
    }
}

#[test]
fn only_invalid_grant_signs_out_and_any_other_refusal_keeps_the_token() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    let mut live = controller(&idp, &store);
    sign_in(&mut live);
    let (generation, revision) = (live.snapshot().generation, live.committed());
    let before = records(&store);

    // Statuses a gateway, a proxy or a moved endpoint answers, each with an `invalid_grant`
    // body, and an outage: none is the provider's refusal of the grant.
    let statuses = [
        ("408 Request Timeout", 408),
        ("302 Found", 302),
        ("403 Forbidden", 403),
        ("404 Not Found", 404),
        ("407 Proxy Authentication Required", 407),
        ("429 Too Many Requests", 429),
        ("500 Internal Server Error", 500),
        ("503 Service Unavailable", 503),
    ];
    for (line, status) in statuses {
        idp.set_faults(FaultConfig {
            token_status: Some(line),
            ..FaultConfig::default()
        });
        let outcome = live.refresh_access();
        assert_eq!(outcome, Err(AuthError::TokenHttp(status)));
        kept(&live, &store, &before, outcome).unwrap();
    }
    // A 400 or 401 whose body names `invalid_grant` other than as an OAuth error object's
    // `error`, or is not JSON, is not a refusal either.
    let bodies = [
        ("400 Bad Request", 400, r#"["invalid_grant"]"#),
        ("401 Unauthorized", 401, r#"["invalid_grant"]"#),
        ("400 Bad Request", 400, "not-json"),
        ("400 Bad Request", 400, DUPLICATE),
    ];
    for (line, status, body) in bodies {
        idp.set_faults(FaultConfig {
            token_status: Some(line),
            token_body: Some(body),
            ..FaultConfig::default()
        });
        let outcome = live.refresh_access();
        assert_eq!(outcome, Err(AuthError::TokenHttp(status)));
        kept(&live, &store, &before, outcome).unwrap();
    }
    idp.set_faults(FaultConfig::default());

    for (status, body) in [
        (400, &b"{\"error\":\"invalid_request\"}"[..]),
        (401, b"<html>"),
        (400, b"[\"invalid_grant\"]"),
        (400, b"\"invalid_grant\""),
        (400, DUPLICATE.as_bytes()),
        (400, br#"{"error":"invalid_grant","error":"invalid_grant"}"#),
    ] {
        assert_eq!(
            TokenResponse::refusal(status, body),
            AuthError::TokenHttp(status)
        );
    }
    assert_eq!(
        TokenResponse::refusal(401, b"{\"error\":\"invalid_grant\"}"),
        AuthError::InvalidGrant
    );

    // The provider refuses the refresh token: the account signs out under a raised revision.
    idp.revoke_refresh();
    let outcome = live.refresh_access();
    assert_eq!(outcome, Ok(Refreshed::SignedOut));
    assert!(kept(&live, &store, &before, outcome).is_err());
    assert_eq!(idp.refreshes(), 13);
    assert_eq!(live.snapshot().state, AccountState::SignedOut);
    assert!(live.snapshot().generation > generation);
    assert_eq!(live.committed(), revision + 1);
    let after = records(&store);
    assert!(after[1..].iter().all(Option::is_none), "{after:?}");
    assert!(after[0]
        .as_deref()
        .is_some_and(|record| record.contains("signed_out")));
    assert_eq!(live.refresh_access(), Err(AuthError::NoRefreshToken));
}

/// The loopback transport, as it read an answer whose access token arrived expired before
/// such an answer was kept: refused, its rotated refresh token with it.
struct DroppingExpired;

impl TokenTransport for DroppingExpired {
    fn exchange(&self, endpoint: &Url, form: &str) -> Result<TokenResponse, AuthError> {
        let answer = LoopbackHttpTransport.exchange(endpoint, form)?;
        let expired = answer.expires_in() == Some(0);
        expired
            .then_some(Err(AuthError::ExpiredToken))
            .unwrap_or(Ok(answer))
    }
}

/// Refresh once while the provider issues access tokens already expired, through
/// `transport`, then once after it stops: that refresh, and the bearer read after it.
fn expired_answer(transport: &impl TokenTransport) -> (Result<Refreshed, AuthError>, bool) {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    let mut live = controller(&idp, &store);
    sign_in(&mut live);
    let spent = stored_refresh(&store);
    idp.set_faults(FaultConfig {
        expired_token: true,
        ..FaultConfig::default()
    });
    let refresh = live.refresh().unwrap();
    let first = refresh.run(&store, transport).result();
    let _ = live.load_initial();
    if first == Ok(Refreshed::Committed) {
        // The rotated refresh token is kept; the access token beside it reads as expired.
        assert_ne!(stored_refresh(&store), spent);
        let read = live.read_secret_for_header(ACCESS);
        assert_eq!(read, Err(AuthError::ExpiredToken));
    }
    idp.set_faults(FaultConfig::default());
    let next = live.refresh_access();
    (
        next,
        live.read_secret_for_header(ACCESS)
            .is_ok_and(|a| a.is_some()),
    )
}

#[test]
fn seeded_an_expired_access_token_drops_the_rotated_refresh_token() {
    let (next, readable) = expired_answer(&LoopbackHttpTransport);
    assert_eq!((next, readable), (Ok(Refreshed::Committed), true));

    // The seed: the answer refused for its expired access token, the provider having spent
    // the stored refresh token: the next refresh signs the account out.
    let (next, readable) = expired_answer(&DroppingExpired);
    assert_eq!((next, readable), (Ok(Refreshed::SignedOut), false));
}

/// Refresh while the store refuses every commit the run makes; with `keep`, the caller keeps
/// the answer and commits it once the store is free, else it lets it go. Then refresh again.
fn busy_commit(keep: bool) -> Result<Refreshed, AuthError> {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    let mut live = controller(&idp, &store);
    sign_in(&mut live);
    let mut beside = controller(&idp, &store);
    let before = records(&store);
    let refresh = live.refresh().unwrap();
    idp.hold_refresh();
    let commit = std::thread::scope(|scope| {
        let running = scope.spawn(|| refresh.run(&store, &LoopbackHttpTransport));
        assert!(idp.wait_refresh_held(BOUND));
        store.refuse_leases(3);
        idp.release_refresh();
        running.join().unwrap()
    });
    let Commit::Again(AuthError::StorageBusy, completion) = commit else {
        panic!("an answer to commit again: {commit:?}");
    };
    // Nothing was written, and while the answer is held no other handle sends.
    assert_eq!(records(&store), before);
    assert_eq!(beside.refresh_access(), Ok(Refreshed::Joined));
    assert_eq!(idp.refreshes(), 1);
    if keep {
        let committed = completion.commit(&store).result();
        assert_eq!(committed, Ok(Refreshed::Committed));
    } else {
        drop(completion);
    }
    assert!(beside.try_follow_store().is_ok());
    beside.refresh_access()
}

#[test]
fn seeded_a_commit_the_store_refused_drops_the_rotated_token() {
    assert_eq!(busy_commit(true), Ok(Refreshed::Committed));

    // The seed: the answer let go once the store refused it, as a commit that is not made
    // again would: the provider spent the stored token, and the next refresh signs out.
    assert_eq!(busy_commit(false), Ok(Refreshed::SignedOut));
}

#[test]
fn a_completion_commits_only_over_the_login_it_began_under() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let stores = [Store::default(), Store::default()];
    let mut lives = stores.each_ref().map(|store| controller(&idp, store));
    lives.iter_mut().for_each(sign_in);
    let before = stores.each_ref().map(records);
    assert_eq!(
        lives.each_ref().map(|live| (live.committed(), live.turn())),
        [(1, 0), (1, 0)]
    );
    let [first, second] = lives.each_ref().map(answered);

    // Each completion is committed to the other login's store: both refused, nothing written.
    let Commit::Again(error, first) = first.commit(&stores[1]) else {
        panic!("the first login's answer was taken by the second's store");
    };
    assert_eq!(error, AuthError::StaleGeneration);
    let Commit::Again(error, second) = second.commit(&stores[0]) else {
        panic!("the second login's answer was taken by the first's store");
    };
    assert_eq!(error, AuthError::StaleGeneration);
    assert_eq!(stores.each_ref().map(records), before);

    // Each is then committed over its own login, and each login refreshes again.
    for (completion, store) in [(first, &stores[0]), (second, &stores[1])] {
        assert_eq!(completion.commit(store).result(), Ok(Refreshed::Committed));
    }
    for live in &mut lives {
        assert_eq!(live.try_follow_store(), Ok(true));
        assert_eq!(live.refresh_access(), Ok(Refreshed::Committed));
        assert_eq!(live.turn(), 2);
    }
    assert_eq!(idp.refreshes(), 4);

    // The second store's login moves a turn ahead; the first's answer, a turn behind it, is
    // still refused there, nothing written, and committed over its own login.
    assert_eq!(lives[1].refresh_access(), Ok(Refreshed::Committed));
    let first = answered(&lives[0]);
    let before = records(&stores[1]);
    let Commit::Again(error, first) = first.commit(&stores[1]) else {
        panic!("the first login's answer was judged by the second's store");
    };
    assert_eq!(error, AuthError::StaleGeneration);
    assert_eq!(records(&stores[1]), before);
    assert_eq!(first.commit(&stores[0]).result(), Ok(Refreshed::Committed));
    assert_eq!(lives[0].try_follow_store(), Ok(true));
    assert_eq!((idp.refreshes(), lives[0].turn()), (6, 3));
}

/// A token transport that posts over loopback HTTP and reads a refusal with `refusal`.
struct Reading(fn(u16, &[u8]) -> AuthError);

impl TokenTransport for Reading {
    fn exchange(&self, endpoint: &Url, form: &str) -> Result<TokenResponse, AuthError> {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent();
        let mut response = agent
            .post(endpoint.as_str())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(form.as_bytes())
            .map_err(|_| AuthError::TokenTransport)?;
        let status = response.status().as_u16();
        let body = response.body_mut().read_to_vec().unwrap_or_default();
        match status {
            200 => TokenResponse::from_json(&body),
            _ => Err((self.0)(status, &body)),
        }
    }
}

/// An error object naming its `error` twice, the last `invalid_grant`.
const DUPLICATE: &str = r#"{"error":"invalid_request","error":"invalid_grant"}"#;

/// A refusal read as any JSON object whose last `error` reads `invalid_grant`, as a reader
/// into a map that keeps the last of a repeated key takes it.
fn last_key(status: u16, body: &[u8]) -> AuthError {
    let value = serde_json::from_slice::<serde_json::Value>(body).ok();
    let error = value.as_ref().and_then(|value| value.get("error"));
    match error.and_then(serde_json::Value::as_str) {
        Some("invalid_grant") if status == 400 => AuthError::InvalidGrant,
        _ => AuthError::TokenHttp(status),
    }
}

/// A refusal read as any JSON whose `error` reads `invalid_grant`, a positional array's
/// first element too, as a derived record's reader takes it.
fn positional(status: u16, body: &[u8]) -> AuthError {
    #[derive(serde::Deserialize)]
    struct Refusal {
        error: String,
    }
    match serde_json::from_slice::<Refusal>(body) {
        Ok(refusal) if refusal.error == "invalid_grant" && status == 400 => AuthError::InvalidGrant,
        _ => AuthError::TokenHttp(status),
    }
}

/// Refresh while the provider answers 400 with `body`, refusals read by `read`: whether the
/// login was kept.
fn malformed_refusal(read: fn(u16, &[u8]) -> AuthError, body: &'static str) -> Result<(), String> {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    let mut live = AuthSessionController::new(config(&idp), &store, Reading(read)).unwrap();
    live.load_initial().unwrap();
    sign_in(&mut live);
    let before = records(&store);
    idp.set_faults(FaultConfig {
        token_status: Some("400 Bad Request"),
        token_body: Some(body),
        ..FaultConfig::default()
    });
    let outcome = live.refresh_access();
    match (live.snapshot().state, records(&store) == before) {
        (AccountState::SignedIn, true) => Ok(()),
        seen => Err(format!("{outcome:?} did not keep the login: {seen:?}")),
    }
}

#[test]
fn seeded_an_array_naming_invalid_grant_signs_out() {
    let array = r#"["invalid_grant"]"#;
    malformed_refusal(TokenResponse::refusal, array).unwrap();
    malformed_refusal(TokenResponse::refusal, DUPLICATE).unwrap();
    let bad_utf8 = b"{\"error\":\"invalid_grant\",\"error_description\":\"\xff\"}";
    assert_eq!(
        TokenResponse::refusal(400, bad_utf8),
        AuthError::TokenHttp(400)
    );

    // The seeds: the refusal read by a derived record, which takes a positional array, and
    // into a map, which keeps the last `error` of an object naming two.
    assert!(malformed_refusal(positional, array).is_err());
    assert!(malformed_refusal(last_key, DUPLICATE).is_err());
    malformed_refusal(last_key, array).unwrap();
}

/// The loopback transport, after whose first refresh grant the store refuses its next
/// `leases` waiting leases as busy, or finds its next `unreadable` session records unreadable, once: every commit of
/// the answer it carried finds the store held, or the first finds the record unreadable.
struct Busying<'a> {
    store: &'a Store,
    leases: AtomicUsize,
    unreadable: AtomicUsize,
}

impl TokenTransport for Busying<'_> {
    fn exchange(&self, endpoint: &Url, form: &str) -> Result<TokenResponse, AuthError> {
        let answer = LoopbackHttpTransport.exchange(endpoint, form);
        if !form.starts_with("grant_type=refresh_token") {
            return answer;
        }
        self.store.refuse_leases(self.leases.swap(0, SeqCst));
        let unreadable = self.unreadable.swap(0, SeqCst);
        self.store.corrupt.store(unreadable, SeqCst);
        answer
    }
}

/// A controller over `store` whose first refresh's commits all find the store busy or, with
/// `unreadable`, whose first commit finds the session record unreadable, once.
fn busying<'a>(
    idp: &TestIdp,
    store: &'a Store,
    unreadable: bool,
) -> AuthSessionController<'a, Store, Busying<'a>> {
    let transport = Busying {
        store,
        leases: AtomicUsize::new(if unreadable { 0 } else { 3 }),
        unreadable: AtomicUsize::new(usize::from(unreadable)),
    };
    let mut live = AuthSessionController::new(config(idp), store, transport).unwrap();
    live.load_initial().unwrap();
    live
}

/// `refresh_access` while the store refuses every commit it makes or, with `unreadable`,
/// finds the record unreadable once, then again once the store is readable and free, through
/// the same controller or, without `keep`, a fresh one, as a controller that let the answer
/// go: that second refresh, the grants sent by then, and the refresh after.
fn busy_refresh_access(
    keep: bool,
    unreadable: bool,
) -> (
    Result<Refreshed, AuthError>,
    u64,
    Result<Refreshed, AuthError>,
) {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    sign_in(&mut controller(&idp, &store));
    let mut live = busying(&idp, &store, unreadable);
    let mut beside = controller(&idp, &store);
    let before = records(&store);
    let refused = match unreadable {
        true => AuthError::CorruptSession,
        false => AuthError::StorageBusy,
    };
    assert_eq!(live.refresh_access(), Err(refused));
    // Nothing was written, and while the answer is kept no other handle sends.
    assert_eq!(records(&store), before);
    assert_eq!(beside.refresh_access(), Ok(Refreshed::Joined));
    assert_eq!(idp.refreshes(), 1);
    if !keep {
        drop(live);
        let mut fresh = controller(&idp, &store);
        let second = fresh.refresh_access();
        let grants = idp.refreshes();
        return (second, grants, fresh.refresh_access());
    }
    let second = live.refresh_access();
    let grants = idp.refreshes();
    (second, grants, live.refresh_access())
}

#[test]
fn seeded_refresh_access_lets_go_of_an_answer_the_store_refused() {
    for unreadable in [false, true] {
        let kept = busy_refresh_access(true, unreadable);
        assert_eq!(
            kept,
            (Ok(Refreshed::Committed), 1, Ok(Refreshed::Committed))
        );

        // The seed: the answer let go with the controller that kept it: the provider spent
        // the stored refresh token, and the next refresh signs the account out.
        let (second, grants, _) = busy_refresh_access(false, unreadable);
        assert_eq!((second, grants), (Ok(Refreshed::SignedOut), 2));
    }
}

/// An answer the store refused kept on a controller, its login then signed out and signed in
/// again through that controller: the replacement login's first refresh refreshes it.
#[test]
fn a_kept_answer_never_stands_for_a_later_login_on_its_controller() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    let mut live = busying(&idp, &store, false);
    sign_in(&mut live);
    let revision = live.committed();
    assert_eq!(live.refresh_access(), Err(AuthError::StorageBusy));
    assert!(live.sign_out().unwrap().ok);
    sign_in(&mut live);
    assert_eq!(live.committed(), revision + 2);
    assert_eq!(live.refresh_access(), Ok(Refreshed::Committed));
    assert_eq!((idp.refreshes(), live.turn()), (2, 1));
}

/// A login's answer held, its flight with it, across a sign-out and a new sign-in over the
/// same credential binding through another handle, the new login then refreshed; with
/// `one_flight`, over a store that names every flight alike, as a flight named by the binding
/// alone is: that refresh.
fn successor_refresh(one_flight: bool) -> Result<Refreshed, AuthError> {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = Store::default();
    store.one_flight.store(one_flight, SeqCst);
    let mut live = controller(&idp, &store);
    sign_in(&mut live);
    let revision = live.committed();
    let held = answered(&live);
    let mut next = controller(&idp, &store);
    assert!(next.sign_out().unwrap().ok);
    sign_in(&mut next);
    assert_eq!(next.committed(), revision + 2);
    let refreshed = next.refresh_access();
    // The held answer is its signed-out login's: committed now, it writes nothing.
    let held = live.complete_refresh(held).result();
    assert_eq!(held, Ok(Refreshed::Revoked));
    refreshed
}

#[test]
fn seeded_a_signed_out_logins_flight_holds_its_successor() {
    assert_eq!(successor_refresh(false), Ok(Refreshed::Committed));

    // The seed: flights named by the credential binding alone: the new login joins the
    // signed-out login's flight, and sends nothing for as long as it is held.
    assert_eq!(successor_refresh(true), Ok(Refreshed::Joined));
}
