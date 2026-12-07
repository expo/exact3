//! A refresh's answer is written only over the login it began under, in the store it began
//! in (LLP 1172.009 E15): a sign-out through another handle while the token request is out
//! discards it, the sign-out never waits for the provider, and another store's record,
//! however far it has moved, never discards it.
use super::super::refresh::Standing;
use super::*;
use crate::LoopbackHttpTransport;
use exact_auth_test_idp::{IdpConfig, TestIdp};
use exact_secrets::OAuthMemoryStore;

fn config(idp: &TestIdp) -> AuthConfig {
    AuthConfig {
        issuer: idp.issuer().to_owned(),
        authorization_endpoint: format!("{}/oauth/authorize", idp.issuer()),
        token_endpoint: format!("{}/oauth/token", idp.issuer()),
        client_id: "notes".into(),
        scopes: Vec::new(),
        callback_uri: "notes://login/callback".into(),
        access_secret: "auth.access_token".into(),
    }
}

/// No login is committed after a sign-out the refresh raced.
fn stays_signed_out(
    refreshed: Result<Refreshed, AuthError>,
    record: Option<Stored>,
) -> Result<(), String> {
    match (refreshed, record.as_ref().and_then(Stored::login)) {
        (Ok(Refreshed::Revoked), None) => Ok(()),
        (refreshed, login) => Err(format!(
            "a signed-out login came back: {refreshed:?}, login committed: {}",
            login.is_some()
        )),
    }
}

/// Sign Alice in, hold her refresh's answer, sign out through another handle, then let the
/// answer arrive and commit it as `judge` judges the record.
fn sign_out_during_refresh(
    judge: impl FnOnce(&Option<Stored>, &Login, bool) -> Standing,
) -> (Result<Refreshed, AuthError>, Option<Stored>) {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = OAuthMemoryStore::new();
    let mut live = AuthSessionController::new(config(&idp), &store, LoopbackHttpTransport).unwrap();
    let request = live.begin_sign_in().unwrap();
    let mut url = Url::parse(&request.authorize_url).unwrap();
    url.query_pairs_mut().append_pair("account", "alice");
    let agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .build()
        .new_agent();
    let response = agent.get(url.as_str()).call().unwrap();
    let callback = response.headers()["Location"].to_str().unwrap().to_owned();
    assert!(
        live.complete_callback(request.nonce_generation, &callback)
            .unwrap()
            .ok
    );
    let mut other =
        AuthSessionController::new(config(&idp), &store, LoopbackHttpTransport).unwrap();
    other.load_initial().unwrap();

    let Ok(Prepared::Send(request)) = live.begin_refresh() else {
        panic!("a refresh to send");
    };
    idp.hold_refresh();
    let completion = std::thread::scope(|scope| {
        let sent = scope.spawn(|| request.send(&LoopbackHttpTransport));
        assert!(idp.wait_refresh_held(Duration::from_secs(10)));
        // The sign-out does not wait for the provider: the answer is still held.
        assert!(other.sign_out().unwrap().ok);
        assert!(!sent.is_finished());
        idp.release_refresh();
        sent.join().unwrap()
    });
    let refreshed = completion.commit_with(&store, judge).result();
    let record = read_record(&store.lease().unwrap()).unwrap();
    (refreshed, record)
}

#[test]
fn seeded_a_refresh_without_the_record_check_resurrects_a_signed_out_login() {
    let (refreshed, record) = sign_out_during_refresh(super::super::refresh::standing);
    stays_signed_out(refreshed, record).unwrap();

    // The seed: the answer written whatever the record says now.
    let (refreshed, record) = sign_out_during_refresh(|_, _, _| Standing::Current);
    assert_eq!(refreshed, Ok(Refreshed::Committed));
    assert!(stays_signed_out(refreshed, record).is_err());
}

/// A flight never lapses with time: a second handle whose clock reads a minute later than
/// the first's, while the first holds its answer uncommitted, still sends nothing.
#[test]
fn a_held_flight_outlasts_any_clock_until_its_answer_is_committed() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let store = OAuthMemoryStore::new();
    let mut live = AuthSessionController::new(config(&idp), &store, LoopbackHttpTransport).unwrap();
    let request = live.begin_sign_in().unwrap();
    let mut url = Url::parse(&request.authorize_url).unwrap();
    url.query_pairs_mut().append_pair("account", "alice");
    let agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .build()
        .new_agent();
    let response = agent.get(url.as_str()).call().unwrap();
    let callback = response.headers()["Location"].to_str().unwrap().to_owned();
    let outcome = live.complete_callback(request.nonce_generation, &callback);
    assert!(outcome.unwrap().ok);
    let Ok(Prepared::Send(request)) = live.begin_refresh() else {
        panic!("a refresh to send");
    };
    let completion = request.send(&LoopbackHttpTransport);
    let later = super::super::refresh::unix_now().unwrap() + Duration::from_secs(60);
    let clock = move || later;
    let mut beside =
        AuthSessionController::new(config(&idp), &store, LoopbackHttpTransport).unwrap();
    beside.test_clock = Some(&clock);
    beside.load_initial().unwrap();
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
    assert_eq!(beside.refresh_access(), Ok(Refreshed::Superseded));
    assert_eq!(beside.refresh_access(), Ok(Refreshed::Committed));
    assert_eq!(idp.refreshes(), 2);
}

/// Alice signed in over `store`.
fn signed_in<'a>(
    idp: &TestIdp,
    store: &'a OAuthMemoryStore,
) -> AuthSessionController<'a, OAuthMemoryStore, LoopbackHttpTransport> {
    let mut live = AuthSessionController::new(config(idp), store, LoopbackHttpTransport).unwrap();
    let request = live.begin_sign_in().unwrap();
    let mut url = Url::parse(&request.authorize_url).unwrap();
    url.query_pairs_mut().append_pair("account", "alice");
    let agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .build()
        .new_agent();
    let response = agent.get(url.as_str()).call().unwrap();
    let callback = response.headers()["Location"].to_str().unwrap().to_owned();
    let outcome = live.complete_callback(request.nonce_generation, &callback);
    assert!(outcome.unwrap().ok);
    live
}

/// The first store's answer, at turn 0, committed as `judge` judges it to a second store whose
/// login of the same account is at turn 1: what that commit did, whether the second store's
/// records stayed as they were, and what the answer then did in its own store.
fn committed_elsewhere(
    judge: impl FnOnce(&Option<Stored>, &Login, bool) -> Standing,
) -> (
    Result<Refreshed, AuthError>,
    bool,
    Result<Refreshed, AuthError>,
) {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let (first, second) = (OAuthMemoryStore::new(), OAuthMemoryStore::new());
    let (mut home, mut away) = (signed_in(&idp, &first), signed_in(&idp, &second));
    assert_eq!(away.refresh_access(), Ok(Refreshed::Committed));
    assert_eq!((home.turn(), away.turn()), (0, 1));
    let Ok(Prepared::Send(request)) = home.begin_refresh() else {
        panic!("a refresh to send");
    };
    let completion = request.send(&LoopbackHttpTransport);
    let records = || read_record(&second.lease().unwrap()).unwrap();
    let before = records();
    let (elsewhere, home_commit) = match completion.commit_with(&second, judge) {
        Commit::Again(error, completion) => (Err(error), home.complete_refresh(completion)),
        Commit::Done(done) => (done, Commit::Done(home.refresh_access())),
    };
    (elsewhere, records() == before, home_commit.result())
}

#[test]
fn seeded_another_stores_later_turn_discards_the_answer() {
    let (elsewhere, untouched, home) = committed_elsewhere(super::super::refresh::standing);
    assert_eq!(elsewhere, Err(AuthError::StaleGeneration));
    assert!(untouched);
    assert_eq!(home, Ok(Refreshed::Committed));

    // The seed: the record judged without the store's identity, as one login of the same
    // account and revision: the later turn reads as a refresh that came first, the answer
    // is discarded, and the provider having spent the stored refresh token, the first
    // store's next refresh signs it out.
    let unbound = |stored: &Option<Stored>, login: &Login, _| {
        super::super::refresh::standing(stored, login, true)
    };
    let (elsewhere, untouched, home) = committed_elsewhere(unbound);
    assert_eq!(elsewhere, Ok(Refreshed::Superseded));
    assert!(untouched);
    assert_eq!(home, Ok(Refreshed::SignedOut));
}
