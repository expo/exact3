//! Sign-in as the host's steps (LLP 1172.009 E5): the pump returns while the sheet is open
//! and while the token request is out, one attempt is open at a time over the credential
//! store whichever door opened it, and a token exchange that fails in a way a retry may mend
//! is sent again on the next sign-in instead of stranding it. A step and the answer it
//! produced are their own door's, a token's lifetime counts from the moment its answer
//! arrived, a busy store keeps the endpoint's answer, a held exchange never outlives its
//! attempt and never keeps a sign-out waiting, a sign-out revokes an open attempt for the
//! next sign-in, and a refused sign-out leaves an open sign-in to finish.
mod support;

use exact_auth_door::{Phase, SignInStep, SignInWork};
use exact_auth_oauth::{AccountState, AuthError, AuthSessionController};
use exact_auth_oauth::{TokenResponse, TokenTransport};
use exact_engine_api::Verdict;
use exact_secrets::LeasedBackend;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{cell::RefCell, rc::Rc};
use support::*;

/// The `signInAttempt` mutation's last outcome code, if it has one.
fn attempt_code(host: &mut Host<'_>) -> Option<String> {
    let runner = host.engine().runner().unwrap();
    let text = format!("{:?}", runner.slot("signInAttempt"));
    [
        "signed_in",
        "sign_in_in_progress",
        "token_http",
        "access_denied",
        "expired_token",
        "storage_busy",
    ]
    .into_iter()
    .find(|code| text.contains(code))
    .map(str::to_owned)
}

#[test]
fn sign_in_never_blocks_the_pump_and_opens_one_attempt_at_a_time() {
    let world = World::new();
    let mut host = world.launch();
    host.settle();
    host.post("sign-in", None);
    for _ in 0..3 {
        host.door.pump();
    }
    let [authorize_step]: [_; 1] = host.door.take_sign_in().try_into().unwrap();
    let SignInStep::Authorize { url } = authorize_step.step() else {
        panic!("the first step is the sheet")
    };
    assert_eq!(host.phase(), Phase::Outside);
    assert_eq!(host.account().0, "signed-out");

    // A second sign-in while the sheet is open is told so at once.
    host.post("sign-in", None);
    host.door.pump();
    acknowledge(host.engine());
    assert_eq!(
        attempt_code(&mut host).as_deref(),
        Some("sign_in_in_progress")
    );
    assert!(host.door.take_sign_in().is_empty());

    // The sheet answers; the token request is the host's to send, and the pump sends nothing.
    let callback = authorize(url, "alice");
    host.door.authorized(authorize_step.ticket(), callback);
    let [exchange]: [_; 1] = host.door.take_sign_in().try_into().unwrap();
    assert!(matches!(exchange.step(), SignInStep::Exchange { .. }));
    let printed = format!("{exchange:?}");
    assert!(!printed.contains("code_verifier"), "{printed}");
    for _ in 0..3 {
        host.door.pump();
    }
    assert_eq!(world.exchanges.load(SeqCst), 0);
    assert_eq!(host.phase(), Phase::Outside);

    // The host's answer commits the login and opens Alice's partition.
    let reply = exchange.exchange_with(&Counted::new()).unwrap();
    host.door.exchanged(exchange.ticket(), reply);
    host.settle();
    assert_eq!(host.phase(), Phase::Inside);
    assert_eq!(host.account().1, "alice");
    // A step answered again is stale.
    let refused = exchange.exchange_with(&Refusing(503)).unwrap();
    let again = host.door.exchanged(exchange.ticket(), refused);
    assert_eq!(again, exact_engine_api::Verdict::StaleGeneration);
}

/// After a token exchange that failed retryably, the next sign-in signs in.
fn recovers(first: Option<&str>, signed_in: bool) -> Result<(), String> {
    match (first, signed_in) {
        (Some("token_http"), true) => Ok(()),
        seen => Err(format!("sign-in answered, then signed in: {seen:?}")),
    }
}

/// A token endpoint that answers HTTP 503 once, then the loopback provider.
struct Unavailable(std::cell::Cell<bool>);

impl TokenTransport for Unavailable {
    fn exchange(&self, endpoint: &url::Url, form: &str) -> Result<TokenResponse, AuthError> {
        if self.0.replace(false) {
            return Err(AuthError::TokenHttp(503));
        }
        Counted::new().exchange(endpoint, form)
    }
}

#[test]
fn seeded_a_retryable_token_failure_strands_a_sign_in_that_drops_its_callback() {
    let world = World::new();

    // The link: the endpoint answers 503 once; the next sign-in sends the kept callback's
    // exchange again, with no second sheet, and signs in.
    let mut host = world.launch();
    host.settle();
    host.failing = 1;
    host.press("sign-in");
    let first = attempt_code(&mut host);
    assert_eq!(host.phase(), Phase::Outside);
    assert_eq!(host.steps, 2, "the sheet and the failed exchange");
    host.press("sign-in");
    assert_eq!(host.steps, 3, "only the exchange again");
    let signed_in = host.phase() == Phase::Inside && host.account().1 == "alice";
    recovers(first.as_deref(), signed_in).unwrap();
    assert_eq!(world.exchanges.load(SeqCst), 1);
    drop(host);

    // The seed: the controller alone, its callback dropped after the 503 and a fresh
    // sign-in asked for, as the door did before it kept the callback.
    let world = World::new();
    let transport = Unavailable(std::cell::Cell::new(true));
    let mut controller = AuthSessionController::new(world.auth(), &world.store, transport).unwrap();
    controller.load_initial().unwrap();
    let request = controller.begin_sign_in().unwrap();
    let callback = authorize(&request.authorize_url, "alice").unwrap();
    let failed = controller.complete_callback(request.nonce_generation, &callback);
    let first = exact_auth_oauth::AuthOutcome::from(failed.unwrap_err()).code;
    let again = controller.begin_sign_in();
    assert_eq!(again.unwrap_err(), AuthError::SignInInProgress);
    let signed_in = controller.snapshot().state == exact_auth_oauth::AccountState::SignedIn;
    assert!(recovers(Some(first), signed_in).is_err());
}

/// Open a sign-in on `host` and answer its sheet with `account`: its exchange step.
fn to_exchange(host: &mut Host<'_>, account: &str) -> SignInWork {
    host.post("sign-in", None);
    host.door.pump();
    let [step]: [_; 1] = host.door.take_sign_in().try_into().unwrap();
    let SignInStep::Authorize { url } = step.step() else {
        panic!("the first step is the sheet")
    };
    let callback = authorize(url, account);
    assert_eq!(
        host.door.authorized(step.ticket(), callback),
        Verdict::Accepted
    );
    let [exchange]: [_; 1] = host.door.take_sign_in().try_into().unwrap();
    exchange
}

/// Neither store committed a login.
fn unchanged(records: [Option<String>; 2]) -> Result<(), String> {
    match records {
        [None, None] => Ok(()),
        seen => Err(format!("a store committed another's answer: {seen:?}")),
    }
}

#[test]
fn seeded_an_answer_without_its_ticket_signs_another_door_in() {
    let alice_world = World::new();
    let bob_world = World::sharing(&alice_world);
    let mut alice = alice_world.launch();
    alice.settle();
    let mut bob = bob_world.launch();
    bob.settle();
    let alice_exchange = to_exchange(&mut alice, "alice");
    let bob_exchange = to_exchange(&mut bob, "bob");
    let (alice_ticket, bob_ticket) = (alice_exchange.ticket(), bob_exchange.ticket());
    assert_ne!(alice_ticket, bob_ticket);

    // The link: two stores over one issuer and client. Each door is handed the other's
    // completions with its own ticket, a failure and then an answer, and refuses each before
    // touching its attempt: the whole completion carries the ticket of the step that made it.
    let alice_failed = alice_exchange.exchange_with(&Refusing(400)).unwrap();
    let bob_failed = bob_exchange.exchange_with(&Refusing(400)).unwrap();
    let swapped = bob.door.exchanged(bob_ticket, alice_failed);
    assert_eq!(swapped, Verdict::StaleGeneration);
    let swapped = alice.door.exchanged(alice_ticket, bob_failed);
    assert_eq!(swapped, Verdict::StaleGeneration);
    let alice_reply = alice_exchange.exchange_with(&Counted::new()).unwrap();
    let swapped = bob.door.exchanged(bob_ticket, alice_reply);
    assert_eq!(swapped, Verdict::StaleGeneration);
    alice.settle();
    bob.settle();
    let records = [alice_world.session_record(), bob_world.session_record()];
    unchanged(records).unwrap();
    assert_eq!(
        (alice.phase(), bob.phase()),
        (Phase::Outside, Phase::Outside)
    );

    // Neither attempt was touched: Bob's own answer signs Bob in, and Alice's attempt still
    // waits for its exchange's completion.
    let bob_reply = bob_exchange.exchange_with(&Counted::new()).unwrap();
    assert_eq!(bob.door.exchanged(bob_ticket, bob_reply), Verdict::Accepted);
    bob.settle();
    assert_eq!(
        (bob.phase(), bob.account().1),
        (Phase::Inside, "bob".into())
    );
    let alice_failed = alice_exchange.exchange_with(&Refusing(503)).unwrap();
    let own = alice.door.exchanged(alice_ticket, alice_failed);
    assert_eq!(own, Verdict::Accepted);
    assert_eq!(alice_world.session_record(), None);
    drop((alice, bob));

    // The seed: a completion that carries nothing of the attempt it answers. Alice's session
    // handed Bob's failure for her own attempt ends it; handed Bob's answer, it commits Bob.
    let transport = Late::default();
    let mut session =
        AuthSessionController::new(alice_world.auth(), &alice_world.store, transport.clone())
            .unwrap();
    session.load_initial().unwrap();
    let request = session.begin_sign_in().unwrap();
    let callback = authorize(&request.authorize_url, "alice").unwrap();
    let _ = session.complete_callback(request.nonce_generation, &callback);
    *transport.1.borrow_mut() = Some(Err(AuthError::TokenHttp(400)));
    let _ = session.complete_callback(request.nonce_generation, &callback);
    let ended = session.complete_callback(request.nonce_generation, &callback);
    assert_eq!(ended.err(), Some(AuthError::NoPendingSignIn));
    let bob_answer = {
        let transport = Late::default();
        let mut session =
            AuthSessionController::new(bob_world.auth(), &bob_world.store, transport.clone())
                .unwrap();
        session.load_initial().unwrap();
        let request = session.begin_sign_in().unwrap();
        let callback = authorize(&request.authorize_url, "bob").unwrap();
        let _ = session.complete_callback(request.nonce_generation, &callback);
        let (endpoint, form) = transport.0.borrow_mut().take().unwrap();
        Counted::new().exchange(&endpoint, &form).unwrap()
    };
    let transport = Late::default();
    let mut session =
        AuthSessionController::new(alice_world.auth(), &alice_world.store, transport.clone())
            .unwrap();
    session.load_initial().unwrap();
    let request = session.begin_sign_in().unwrap();
    let callback = authorize(&request.authorize_url, "alice").unwrap();
    let _ = session.complete_callback(request.nonce_generation, &callback);
    *transport.1.borrow_mut() = Some(Ok(bob_answer));
    let outcome = session.complete_callback(request.nonce_generation, &callback);
    assert!(outcome.is_ok_and(|o| o.ok));
    assert_eq!(session.snapshot().subject, "bob");
    let records = [alice_world.session_record(), bob_world.session_record()];
    assert!(unchanged(records).is_err());
}

/// The token endpoint over loopback HTTP, its token's lifetime one second.
struct Brief;

impl TokenTransport for Brief {
    fn exchange(&self, endpoint: &url::Url, form: &str) -> Result<TokenResponse, AuthError> {
        let content = "application/x-www-form-urlencoded";
        let request = agent().post(endpoint.as_str()).content_type(content);
        let mut response = request.send(form).map_err(|_| AuthError::TokenTransport)?;
        let body = response.body_mut().read_to_string().unwrap();
        assert!(body.contains("\"expires_in\":3600"), "{body}");
        TokenResponse::from_json(body.replace(":3600", ":1").as_bytes())
    }
}

/// The token endpoint over loopback HTTP, answering after `0`, its token's lifetime one
/// second.
struct Slow(Duration);

impl TokenTransport for Slow {
    fn exchange(&self, endpoint: &url::Url, form: &str) -> Result<TokenResponse, AuthError> {
        std::thread::sleep(self.0);
        Brief.exchange(endpoint, form)
    }
}

/// Longer than a one-second token's lifetime.
const LATE: Duration = Duration::from_millis(1200);

/// A token used as soon as its answer arrived signed in.
fn signed_in_at_once(signed_in: bool) -> Result<(), String> {
    match signed_in {
        true => Ok(()),
        false => Err("a token used as it arrived was refused".into()),
    }
}

#[test]
fn seeded_a_slow_endpoints_token_counts_its_lifetime_from_its_answer() {
    let world = World::new();

    // The link: the endpoint answers a one-second token after more than a second, and the
    // answer is delivered at once: it signs in.
    let mut host = world.launch();
    host.settle();
    let exchange = to_exchange(&mut host, "alice");
    let reply = exchange.exchange_with(&Slow(LATE)).unwrap();
    host.door.exchanged(exchange.ticket(), reply);
    host.settle();
    signed_in_at_once(host.phase() == Phase::Inside).unwrap();
    assert_eq!(host.account().1, "alice");
    drop(host);

    // The seed: the same answer timed from the moment its request left, as the controller
    // times an exchange it sends itself, is expired before it is used.
    let world = World::sharing(&world);
    let mut session = AuthSessionController::new(world.auth(), &world.store, Slow(LATE)).unwrap();
    session.load_initial().unwrap();
    let request = session.begin_sign_in().unwrap();
    let callback = authorize(&request.authorize_url, "alice").unwrap();
    let outcome = session.complete_callback(request.nonce_generation, &callback);
    assert_eq!(outcome.err(), Some(AuthError::ExpiredToken));
    let signed_in = session.snapshot().state == AccountState::SignedIn;
    assert!(signed_in_at_once(signed_in).is_err());
}

/// A token delivered past its lifetime is refused, and nobody is signed in.
fn expired_refused(signed_in: bool) -> Result<(), String> {
    match signed_in {
        false => Ok(()),
        true => Err("a token delivered past its lifetime signed in".into()),
    }
}

/// A token endpoint whose answer the test runs earlier and hands back later, as a door that
/// timed the token by its delivery did.
#[derive(Clone, Default)]
struct Late(
    Rc<RefCell<Option<(url::Url, String)>>>,
    Rc<RefCell<Option<Result<TokenResponse, AuthError>>>>,
);

impl TokenTransport for Late {
    fn exchange(&self, endpoint: &url::Url, form: &str) -> Result<TokenResponse, AuthError> {
        match self.1.borrow_mut().take() {
            Some(answer) => answer,
            None => {
                *self.0.borrow_mut() = Some((endpoint.clone(), form.into()));
                Err(AuthError::TokenTransport)
            }
        }
    }
}

#[test]
fn seeded_a_deferred_token_counts_its_lifetime_from_its_answer() {
    let world = World::new();

    // The link: a one-second token answered after 600 ms finds the store busy, and its answer
    // is kept. Delivered by the next sign-in more than a second after it arrived, it is
    // refused: the moment it arrived is kept with it.
    let mut host = world.launch();
    host.settle();
    let exchange = to_exchange(&mut host, "alice");
    let reply = exchange
        .exchange_with(&Slow(Duration::from_millis(600)))
        .unwrap();
    let held = world.store.lease().unwrap();
    host.door.exchanged(exchange.ticket(), reply);
    drop(held);
    acknowledge(host.engine());
    assert_eq!(attempt_code(&mut host).as_deref(), Some("storage_busy"));
    std::thread::sleep(LATE);
    host.press("sign-in");
    assert_eq!(attempt_code(&mut host).as_deref(), Some("expired_token"));
    expired_refused(host.phase() == Phase::Inside).unwrap();
    assert_eq!(world.session_record(), None);
    drop(host);

    // The seed: the controller handed the same answer later, timed as it arrives.
    let transport = Late::default();
    let mut controller =
        AuthSessionController::new(world.auth(), &world.store, transport.clone()).unwrap();
    controller.load_initial().unwrap();
    let request = controller.begin_sign_in().unwrap();
    let callback = authorize(&request.authorize_url, "alice").unwrap();
    let pending = controller.complete_callback(request.nonce_generation, &callback);
    assert_eq!(pending.unwrap_err(), AuthError::TokenTransport);
    let (endpoint, form) = transport.0.borrow_mut().take().unwrap();
    let answer = Brief.exchange(&endpoint, &form).unwrap();
    std::thread::sleep(LATE);
    *transport.1.borrow_mut() = Some(Ok(answer));
    let outcome = controller.complete_callback(request.nonce_generation, &callback);
    assert!(outcome.is_ok_and(|o| o.ok));
    let signed_in = controller.snapshot().state == AccountState::SignedIn;
    assert!(expired_refused(signed_in).is_err());
}

#[test]
fn a_busy_store_keeps_the_endpoints_answer_and_commits_it_without_a_second_exchange() {
    let world = World::new();
    let mut host = world.launch();
    host.settle();

    // Another holder has the store's lease when the answer arrives; then, with the lease
    // free to look at, the controller's own wait for it is refused. Each time the answer is
    // kept, and the next sign-in commits it with no sheet and no second exchange.
    for busy in ["the door's look", "the controller's wait"] {
        let before = world.session_record();
        let exchange = to_exchange(&mut host, "alice");
        let counted = Counted::new();
        let reply = exchange.exchange_with(&counted).unwrap();
        let held = match busy {
            "the door's look" => Some(world.store.lease().unwrap()),
            _ => {
                world.store.backend().refuse_leases(1);
                None
            }
        };
        host.door.exchanged(exchange.ticket(), reply);
        drop(held);
        acknowledge(host.engine());
        assert_eq!(
            attempt_code(&mut host).as_deref(),
            Some("storage_busy"),
            "{busy}"
        );
        assert_eq!(world.session_record(), before, "{busy}");
        let steps = host.steps;
        host.press("sign-in");
        assert_eq!(host.phase(), Phase::Inside, "{busy}");
        assert_eq!(host.account().1, "alice");
        assert_eq!((host.steps, counted.count()), (steps, 1), "{busy}");
        host.press("sign-out");
        assert_eq!(host.phase(), Phase::Outside);
    }
}

/// A sign-in whose exchange found the store's lease held signed in with its one sheet.
fn kept_its_sheet(attempt_open: bool, signed_in: bool) -> Result<(), String> {
    match (attempt_open, signed_in) {
        (true, true) => Ok(()),
        seen => Err(format!("attempt kept, then signed in: {seen:?}")),
    }
}

#[test]
fn seeded_an_exchange_that_found_the_lease_held_keeps_its_sign_in() {
    let world = World::new();
    let mut host = world.launch();
    host.settle();

    // The link: another holder kept the store's lease past its wait as the exchange step
    // ran. Nothing is sent, and its completion leaves the attempt open with its callback:
    // once the lease is free the same step runs again and signs in, with one sheet and one
    // exchange.
    let exchange = to_exchange(&mut host, "alice");
    let counted = Counted::new();
    world.store.backend().refuse_leases(1);
    let unsent = exchange.exchange_with(&counted).unwrap();
    assert_eq!(unsent.result(), Err(AuthError::StorageBusy));
    assert_eq!(counted.count(), 0);
    let delayed = host.door.exchanged(exchange.ticket(), unsent);
    assert_eq!(delayed, Verdict::Delayed);
    let [again]: [_; 1] = host.door.take_sign_in().try_into().unwrap();
    assert_eq!(again.ticket(), exchange.ticket());
    let open = matches!(again.step(), SignInStep::Exchange { .. });
    let reply = again.exchange_with(&counted).unwrap();
    assert_eq!(
        host.door.exchanged(again.ticket(), reply),
        Verdict::Accepted
    );
    host.settle();
    kept_its_sheet(open, host.phase() == Phase::Inside).unwrap();
    assert_eq!(host.account().1, "alice");
    assert_eq!(counted.count(), 1);
    drop(host);

    // The seed: the refusal handed to the controller as the endpoint's answer, as the door
    // did: its attempt ends, and the next callback finds none, so the sheet opens again.
    let world = World::sharing(&world);
    let transport = Late::default();
    let mut session =
        AuthSessionController::new(world.auth(), &world.store, transport.clone()).unwrap();
    session.load_initial().unwrap();
    let request = session.begin_sign_in().unwrap();
    let callback = authorize(&request.authorize_url, "alice").unwrap();
    let _ = session.complete_callback(request.nonce_generation, &callback);
    *transport.1.borrow_mut() = Some(Err(AuthError::StorageBusy));
    let _ = session.complete_callback(request.nonce_generation, &callback);
    let again = session.complete_callback(request.nonce_generation, &callback);
    assert_eq!(again.as_ref().err(), Some(&AuthError::NoPendingSignIn));
    assert!(kept_its_sheet(again.is_ok(), false).is_err());
}

/// A held exchange or a second door's sign-in that reached the token endpoint.
fn one_attempt(second_opened: bool, exchanged: usize) -> Result<(), String> {
    match (second_opened, exchanged) {
        (false, 0) => Ok(()),
        seen => Err(format!(
            "a second attempt opened or a held exchange was sent: {seen:?}"
        )),
    }
}

#[test]
fn seeded_one_sign_in_at_a_time_over_a_store_whichever_door_opens_it() {
    let world = World::new();
    let mut first = world.launch();
    first.settle();
    let mut second = world.launch();
    second.settle();

    // The link: the first door's sheet is open; the second door's sign-in is told one is
    // open and gets no step.
    let exchange = to_exchange(&mut first, "alice");
    second.post("sign-in", None);
    second.door.pump();
    acknowledge(second.engine());
    let second_opened = !second.door.take_sign_in().is_empty();
    assert_eq!(
        attempt_code(&mut second).as_deref(),
        Some("sign_in_in_progress")
    );

    // The first door's exchange is held while the second door signs out, and the first door
    // is not pumped: the exchange never reaches the endpoint.
    second.press("sign-out");
    let counted = Counted::new();
    let refused = exchange.exchange_with(&counted).unwrap();
    assert_eq!(refused.result(), Err(AuthError::StaleSignIn));
    one_attempt(second_opened, counted.count()).unwrap();

    // The sign-out revoked the first door's attempt, and the first door is still not
    // pumped: the second door's next sign-in replaces the attempt and signs in, and the
    // first door's exchange is refused still.
    second.press("sign-in");
    assert_eq!(second.phase(), Phase::Inside);
    assert_eq!(second.account().1, "alice");
    let refused = exchange.exchange_with(&counted).unwrap();
    assert_eq!(refused.result(), Err(AuthError::StaleSignIn));
    assert_eq!(counted.count(), 0);
    drop((first, second));

    // The seed: two sessions over the store, each keeping its own attempt.
    let (mut a, mut b) = (other(&world), other(&world));
    assert!(a.begin_sign_in().is_ok());
    assert!(one_attempt(b.begin_sign_in().is_ok(), 0).is_err());
}

/// A sign-in left open by a refused sign-out still finishes.
fn finishes(signed_in: bool) -> Result<(), String> {
    match signed_in {
        true => Ok(()),
        false => Err("the open sign-in was stranded".into()),
    }
}

#[test]
fn seeded_a_refused_sign_out_leaves_an_open_sign_in_to_finish() {
    let world = World::new();
    let mut host = world.launch();
    host.settle();

    // The link: the sheet is open when a sign-out cannot take the store's lease. The
    // sign-out is refused, and the sheet's answer still signs in.
    host.post("sign-in", None);
    host.door.pump();
    let [step]: [_; 1] = host.door.take_sign_in().try_into().unwrap();
    let SignInStep::Authorize { url } = step.step() else {
        panic!("the first step is the sheet")
    };
    world.store.backend().refuse_leases(1);
    host.post("sign-out", None);
    host.door.pump();
    acknowledge(host.engine());
    let runner = host.engine().runner().unwrap();
    let signed_out = format!("{:?}", runner.slot("signOutAttempt"));
    assert!(signed_out.contains("storage_busy"), "{signed_out}");
    let callback = authorize(url, "alice");
    assert_eq!(
        host.door.authorized(step.ticket(), callback),
        Verdict::Accepted
    );
    host.settle();
    finishes(host.phase() == Phase::Inside).unwrap();
    assert_eq!(host.account().1, "alice");
    drop(host);

    // The seed: the controller alone, its attempt forgotten after the refused sign-out
    // without being cancelled, as the door did: the next sign-in is told one is open.
    let mut session = other_over(&world.store, world.auth());
    let _forgotten = session.begin_sign_in().unwrap();
    world.store.backend().refuse_leases(1);
    assert!(session.sign_out().is_err());
    let again = session.begin_sign_in();
    assert_eq!(again.as_ref().err(), Some(&AuthError::SignInInProgress));
    assert!(finishes(again.is_ok()).is_err());
}

/// A token endpoint whose answer the test withholds until it lets it go, or five seconds pass.
struct Withheld {
    asked: mpsc::Sender<()>,
    answer: mpsc::Receiver<()>,
}

impl TokenTransport for Withheld {
    fn exchange(&self, endpoint: &url::Url, form: &str) -> Result<TokenResponse, AuthError> {
        self.asked.send(()).unwrap();
        let _ = self.answer.recv_timeout(Duration::from_secs(5));
        Counted::new().exchange(endpoint, form)
    }
}

/// A sign-out that finished well before the store's lease wait of two seconds, and before a
/// withheld answer's five.
fn not_kept_waiting(waited: Duration) -> Result<(), String> {
    match waited < Duration::from_millis(1500) {
        true => Ok(()),
        false => Err(format!("the sign-out waited {waited:?}")),
    }
}

#[test]
fn seeded_a_sign_out_never_waits_for_another_doors_token_endpoint() {
    let world = World::new();
    let mut first = world.launch();
    first.settle();
    let mut second = world.launch();
    second.settle();
    let exchange = to_exchange(&mut first, "alice");
    let ticket = exchange.ticket().clone();

    // The link: the first door's token request is out and its answer withheld. The second
    // door signs out at once. The answer, when it comes, is refused: the first door's attempt
    // ended with the login it began under.
    let (asked, ask) = mpsc::channel();
    let (answer, answered) = mpsc::channel();
    let (reply, waited) = std::thread::scope(|scope| {
        let transport = Withheld {
            asked,
            answer: answered,
        };
        let out = scope.spawn(move || exchange.exchange_with(&transport).unwrap());
        ask.recv().unwrap();
        let began = Instant::now();
        second.press("sign-out");
        let waited = began.elapsed();
        answer.send(()).unwrap();
        (out.join().unwrap(), waited)
    });
    not_kept_waiting(waited).unwrap();
    assert!(reply.result().is_ok(), "the endpoint answered");
    assert_eq!(
        first.door.exchanged(&ticket, reply),
        Verdict::StaleGeneration
    );
    first.settle();
    assert_eq!(first.phase(), Phase::Outside);
    let record = world.session_record().unwrap();
    assert!(record.contains("signed_out"), "{record}");

    // The seed: an exchange that holds the store's lease while the endpoint answers keeps a
    // sign-out through another handle waiting until the lease's wait runs out.
    let mut session = other(&world);
    let held = world.store.lease().unwrap();
    let began = Instant::now();
    let refused = session.sign_out();
    let waited = began.elapsed();
    drop(held);
    assert_eq!(refused.err(), Some(AuthError::StorageBusy));
    assert!(not_kept_waiting(waited).is_err());
}
