//! Each of the account link's checks, seen to refuse a mutation of what it checks (LLP 1177.010
//! W1): a carrier that fills a credential without asking its grant, a credential in an answer
//! or a failure, a failure the door passes on unscrubbed (a literal credential header's too),
//! work that prints its credential, a request sent with what was read before another session
//! signed out through its own handle, a runner-store value sent in place of a sealed handle, a
//! write a retired engine posts, a write posted before another session signs out through
//! its own handle over the same credential directory, which a store fenced by what its own
//! handle remembers commits, a carrier that waits for its answer under the lease, which
//! keeps another session's sign-out waiting, and a typed credential read refused as busy
//! that loses its request.
mod support;

use exact_auth_door::{fill, outcome_value, AccountEngine, Engine, Fence, Fenced};
use exact_auth_door::{Committed, FencedDirectory, Phase, Unheld};
use exact_auth_oauth::AuthSessionController;
use exact_auth_oauth::{AccountSnapshot, AccountState, AuthError, AuthOutcome};
use exact_engine_api::{Engine as _, FailureKind, Reply, Verdict, Work};
use exact_engine_origin::{descriptor, Capability, CollectionCapability, CollectionLinks};
use exact_origin_start::{start_account, AccountDirectory, AsyncClose, CloseProgress, Door};
use exact_origin_start::{ProductLinks, Progress, Retry, Started};
use exact_partition_writer::ProjectedOrigin;
use exact_plan::collection::{Admission, CollectionPlan};
use exact_secrets::TypedBackend;
use exact_store_api::StoreDirectory;
use exact_store_file_host::{account_collection_partition, NativeDirectory};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use support::*;

/// A credential the app holds no grant for never leaves: nothing sent carries `token`.
fn nothing_ungranted_sent(sent: &[Sent], token: &str) -> Result<(), String> {
    let carried = |s: &&Sent| s.headers.iter().any(|(_, v)| v.contains(token));
    match sent.iter().find(carried) {
        Some(sent) => Err(format!("{} carried an ungranted credential", sent.url)),
        None => Ok(()),
    }
}

/// Alice signs in once; her bearer, as `whoAmI` carried it.
fn alice_signed_in(world: &World) -> String {
    let mut host = world.launch();
    host.settle();
    host.pick("alice");
    host.press("sign-in");
    assert_eq!(host.phase(), Phase::Inside);
    host.last_bearer().expect("whoAmI carried a bearer")
}

fn snapshot(world: &World, state: AccountState, subject: &str, error: &str) -> AccountSnapshot {
    AccountSnapshot {
        state,
        subject: subject.into(),
        issuer: world.issuer(),
        account_key: String::new(),
        generation: 1,
        error: error.into(),
    }
}

/// Answer the bare engine's `exactAccount` with `snapshot`, and return the work that follows.
fn answer_account(
    engine: &mut AccountEngine,
    plan: &exact_plan::Plan,
    snapshot: &AccountSnapshot,
) -> Vec<Work<Capability>> {
    let (mut work, calls) = turn(engine);
    // An earlier ask the engine superseded is cancelled; the last is answered.
    let mut verdicts = Vec::new();
    for call in calls {
        assert_eq!(call.source, "exactAccount");
        let reply = called(plan, "exactAccount", |p, t| {
            exact_auth_door::account_value(p, t, snapshot)
        });
        verdicts.push(engine.deliver(&call.capability, reply));
    }
    assert_eq!(verdicts.last(), Some(&Verdict::Accepted), "{verdicts:?}");
    work.extend(turn(engine).0);
    work
}

#[test]
fn seeded_a_carrier_without_the_grant_check_sends_an_ungranted_credential() {
    let world = World::new();
    let token = alice_signed_in(&world);

    // The link: the app keeps no grant, so `whoAmI` is refused at dispatch, unsent.
    let mut host = world.launch_granting(Vec::new());
    host.settle();
    assert_eq!(host.phase(), Phase::Inside);
    assert!(host.sent.is_empty());
    nothing_ungranted_sent(&host.sent, &token).unwrap();
    assert_eq!(
        host.profile().as_deref(),
        Some(""),
        "the profile is never answered"
    );
    let failures = format!("{:?}", host.engine().failed_resources());
    assert!(failures.contains("is not granted"), "{failures}");
    assert!(exposures(&mut host, &token).is_empty());
    drop(host);

    // The seed: the same request, filled by a carrier that never asks the grant.
    let (mut engine, plan) = bare(&world);
    let alice = snapshot(&world, AccountState::SignedIn, "alice", "");
    let [who]: [_; 1] = answer_account(&mut engine, &plan, &alice)
        .try_into()
        .unwrap();
    let seal = engine.account_seal().unwrap().to_owned();
    let mut controller =
        AuthSessionController::new(world.auth(), &world.store, Counted::new()).unwrap();
    controller.load_initial().unwrap();
    let read = |name: &str| controller.read_secret_for_header(name);
    let headers = fill(who.headers, &seal, |_| true, read).unwrap();
    let sent = [Sent {
        url: who.url,
        headers,
    }];
    assert!(nothing_ungranted_sent(&sent, &token).is_err());
}

#[test]
fn seeded_a_credential_in_an_answer_or_a_failure_is_exposed() {
    let world = World::new();
    let token = alice_signed_in(&world);
    let (mut engine, plan) = bare(&world);
    let alice = snapshot(&world, AccountState::SignedIn, "alice", "");
    let [who]: [_; 1] = answer_account(&mut engine, &plan, &alice)
        .try_into()
        .unwrap();
    assert!(exposures_in(&mut engine, &token).is_empty());

    // A diagnostic: the profile request failed with its bearer in the message.
    let message = format!("the provider refused Bearer {token}");
    let failed = Reply::Failed {
        kind: FailureKind::Network,
        message,
    };
    assert_eq!(engine.deliver(&who.capability, failed), Verdict::Accepted);
    acknowledge(&mut engine);
    let seen = exposures_in(&mut engine, &token);
    assert!(seen.iter().any(|s| s == "failures"), "{seen:?}");

    // An outcome: sign-in answered with the bearer in its message.
    post(&mut engine, "sign-in", None);
    let (_, calls) = turn(&mut engine);
    let [call]: [_; 1] = calls.try_into().expect("one sign-in call");
    assert_eq!(call.source, "exactSignIn");
    let outcome = AuthOutcome {
        ok: false,
        code: "token_transport",
        message: token.clone(),
        retryable: true,
    };
    let reply = called(&plan, "exactSignIn", |p, t| outcome_value(p, t, &outcome));
    assert_eq!(engine.deliver(&call.capability, reply), Verdict::Accepted);
    acknowledge(&mut engine);
    let seen = exposures_in(&mut engine, &token);
    assert!(seen.iter().any(|s| s == "signInAttempt"), "{seen:?}");

    // An account: a store error that quotes the credential.
    let (mut engine, plan) = bare(&world);
    let leaky = snapshot(&world, AccountState::Unavailable, "", &token);
    answer_account(&mut engine, &plan, &leaky);
    let seen = exposures_in(&mut engine, &token);
    assert!(seen.iter().any(|s| s == "account"), "{seen:?}");
}

/// A carrier whose failure quotes every header it sent, the bearer included.
fn quoting(out: &exact_auth_door::Outgoing<'_>) -> Reply {
    Reply::Failed {
        kind: FailureKind::Network,
        message: format!("the connection dropped after {:?}", out.headers),
    }
}

#[test]
fn seeded_a_door_that_passes_a_carrier_failure_on_exposes_the_credential() {
    let world = World::new();
    let token = alice_signed_in(&world);
    carrier_failure_scrubbed(&world, &token, true);

    // A literal `Authorization` header the plan declares is a credential too.
    let literal = "literal-0123456789abcdef";
    let sealed = "\"Bearer {secret:auth.access_token}\"";
    let world = World::with(|source| source.replace(sealed, &format!("\"Bearer {literal}\"")));
    assert_eq!(alice_signed_in(&world), literal);
    carrier_failure_scrubbed(&world, literal, false);
}

/// The door scrubs a carrier failure that quotes `token`; with `seed`, the same failure passed
/// on as said is exposed.
fn carrier_failure_scrubbed(world: &World, token: &str, seed: bool) {
    let token = token.to_owned();

    // The link: the door tells the engine the failure in its own words.
    let mut host = world.launch();
    host.hold = true;
    host.settle();
    let [who]: [_; 1] = std::mem::take(&mut host.held).try_into().unwrap();
    let failed = host.door.dispatch(&who, quoting).unwrap();
    let Reply::Failed { message, .. } = &failed else {
        panic!("the carrier failed")
    };
    assert!(message.contains(&token), "the carrier quoted the bearer");
    assert_eq!(
        host.door.deliver(who.capability(), failed),
        Verdict::Accepted
    );
    host.settle();
    let failures = format!("{:?}", host.engine().failed_resources());
    assert!(failures.contains("did not reach its server"), "{failures}");
    assert!(exposures(&mut host, &token).is_empty());
    drop(host);
    if !seed {
        return;
    }

    // The seed: the same failure, passed to the engine as the carrier said it.
    let mut host = world.launch();
    host.hold = true;
    host.settle();
    let [who]: [_; 1] = std::mem::take(&mut host.held).try_into().unwrap();
    let failed = host.door.dispatch(&who, quoting).unwrap();
    let engine = host.engine();
    assert_eq!(
        engine.deliver(who.capability().engine(), failed),
        Verdict::Accepted
    );
    acknowledge(engine);
    let seen = exposures(&mut host, &token);
    assert!(seen.iter().any(|s| s == "failures"), "{seen:?}");
}

/// Text a host may log of queued work, and what it must not carry.
fn prints_no_credential(text: &str, token: &str) -> Result<(), String> {
    match text.contains(token) || text.contains('\u{1}') {
        true => Err(format!("work printed a credential: {text}")),
        false => Ok(()),
    }
}

#[test]
fn seeded_work_printed_with_its_credential_filled_exposes_it() {
    let world = World::new();
    let token = alice_signed_in(&world);
    let mut host = world.launch();
    host.hold = true;
    host.settle();
    let [who]: [_; 1] = std::mem::take(&mut host.held).try_into().unwrap();

    // The link: queued work stays sealed, and prints no header value.
    let printed = format!("{who:?}");
    prints_no_credential(&printed, &token).unwrap();
    assert!(printed.contains("Authorization") && printed.contains("/api/me"));

    // Held across a sign-out, it is refused at dispatch and nothing is sent.
    host.press("sign-out");
    assert_eq!(host.phase(), Phase::Outside);
    let mut called = false;
    let refused = host.door.dispatch(&who, |_| called = true);
    assert_eq!(refused, Err(Verdict::StaleGeneration));
    assert!(!called && host.sent.is_empty());

    // The seed: the engine's work, its header filled as it leaves, printed.
    let (mut engine, plan) = bare(&world);
    let alice = snapshot(&world, AccountState::SignedIn, "alice", "");
    let [mut work]: [_; 1] = answer_account(&mut engine, &plan, &alice)
        .try_into()
        .unwrap();
    work.headers = vec![("Authorization".into(), format!("Bearer {token}"))];
    assert!(prints_no_credential(&format!("{work:?}"), &token).is_err());
}

/// A second granted credential `whoAmI` sends, after its bearer.
const DEVICE: &str = "device.key";

fn device_header(source: String) -> String {
    let bearer = "  header \"Authorization\" \"Bearer {secret:auth.access_token}\"\n";
    let device = "  header \"X-Device\" \"{secret:device.key}\"\n";
    source.replace(bearer, &format!("{bearer}{device}"))
}

/// Alice signs in with both credentials granted; her bearer.
fn alice_with_device(world: &World) -> String {
    let mut host = world.launch_granting(vec![SECRET.into(), DEVICE.into()]);
    host.settle();
    host.press("sign-in");
    host.wait_for_lease();
    host.settle();
    assert_eq!(host.phase(), Phase::Inside);
    host.last_bearer().expect("whoAmI carried a bearer")
}

/// Nothing sent carries `token`, the bearer of a login another session signed out.
fn no_bearer_after_sign_out(sent: &[Sent], token: &str) -> Result<(), String> {
    match sent
        .iter()
        .any(|s| s.headers.iter().any(|(_, v)| v.contains(token)))
    {
        false => Ok(()),
        true => Err("a request carried the bearer of a signed-out login".into()),
    }
}

#[test]
fn seeded_a_dispatch_that_sends_what_it_read_before_a_sign_out_sends_the_bearer() {
    let world = World::granting(device_header, Some("secret.keep device.key"));
    world
        .store
        .write_typed(DEVICE, Some("device-0123456789abcdef"))
        .unwrap();
    let token = alice_with_device(&world);

    // The link: the bearer is read, then another session signs out through its own handle
    // while the second credential is read. The hand-off sees it: nothing is sent.
    let mut host = world.launch_granting(vec![SECRET.into(), DEVICE.into()]);
    host.hold = true;
    host.settle();
    let [who]: [_; 1] = std::mem::take(&mut host.held).try_into().unwrap();
    let (store, auth) = (&world.beside, world.auth());
    let (asked, ask) = mpsc::channel::<()>();
    let (signed_out, done) = mpsc::channel::<()>();
    world.store.backend().on_read(DEVICE, move || {
        asked.send(()).unwrap();
        done.recv().unwrap();
    });
    let mut sent = Vec::new();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            ask.recv().unwrap();
            assert!(other_over(store, auth).sign_out().unwrap().ok);
            signed_out.send(()).unwrap();
        });
        let refused = host.door.dispatch(&who, |out| send(&mut sent, out));
        assert_eq!(refused.err(), Some(Verdict::StaleGeneration));
    });
    no_bearer_after_sign_out(&sent, &token).unwrap();
    drop(host);

    // The seed: the same credentials read, the same sign-out between them, and the request
    // sent without the check at the hand-off.
    let token = alice_with_device(&world);
    let (mut engine, plan) = bare(&world);
    let alice = snapshot(&world, AccountState::SignedIn, "alice", "");
    let [who]: [_; 1] = answer_account(&mut engine, &plan, &alice)
        .try_into()
        .unwrap();
    let seal = engine.account_seal().unwrap().to_owned();
    let controller = other(&world);
    let read = |name: &str| match name {
        SECRET => controller.read_secret_for_header(name),
        _ => {
            assert!(other(&world).sign_out().unwrap().ok);
            Ok(world.store.read_typed(name)?)
        }
    };
    let headers = fill(who.headers, &seal, |_| true, read).unwrap();
    let sent = [Sent {
        url: who.url,
        headers,
    }];
    assert!(no_bearer_after_sign_out(&sent, &token).is_err());
}

/// A dispatch whose typed credential read found the store busy: `Delayed`, nothing sent,
/// and its request handed out again, once.
fn kept_for_retry(verdict: Option<Verdict>, called: bool, again: usize) -> Result<(), String> {
    match (verdict, called, again) {
        (Some(Verdict::Delayed), false, 1) => Ok(()),
        seen => Err(format!("a busy typed credential read: {seen:?}")),
    }
}

#[test]
fn seeded_a_typed_credential_read_refused_as_busy_loses_its_request() {
    let device = "device-0123456789abcdef";
    let world = World::granting(device_header, Some("secret.keep device.key"));
    world.store.write_typed(DEVICE, Some(device)).unwrap();
    alice_with_device(&world);

    // The link: the granted typed credential's read finds the store busy once. The dispatch
    // sends nothing and is `Delayed`, the engine hears no refusal, and the door keeps the
    // work and asks to be pumped again; with the store free, the same request goes out with
    // both credentials and its answer arrives.
    let mut host = world.launch_granting(vec![SECRET.into(), DEVICE.into()]);
    host.hold = true;
    host.settle();
    let [who]: [_; 1] = std::mem::take(&mut host.held).try_into().unwrap();
    world.store.backend().refuse_read(DEVICE);
    let mut called = false;
    let delayed = host.door.dispatch(&who, |_| called = true).err();
    let waiting = !host.door.settled() && host.door.deadline().is_some();
    assert!(waiting, "the door asks to be pumped again: {delayed:?}");
    assert_ne!(host.profile().as_deref(), Some("alice"));
    let again = host.door.take_work();
    kept_for_retry(delayed, called, again.len()).unwrap();
    assert_eq!(again[0].url(), who.url());
    assert_eq!(host.dispatch(&again[0]), Ok(Verdict::Accepted));
    let carried = &host.sent.last().unwrap().headers;
    let carried = carried
        .iter()
        .any(|(name, value)| (name.as_str(), value.as_str()) == ("X-Device", device));
    assert!(carried, "the request carries the typed credential");
    assert_eq!(host.profile().as_deref(), Some("alice"));
    drop(host);

    // The seed: the busy read handed to the engine as a refusal, which ends its request.
    let (mut engine, plan) = bare(&world);
    let alice = snapshot(&world, AccountState::SignedIn, "alice", "");
    let [who]: [_; 1] = answer_account(&mut engine, &plan, &alice)
        .try_into()
        .unwrap();
    let kind = FailureKind::Refused;
    let message = AuthError::from(exact_secrets::SecretError::Busy).to_string();
    let refused = engine.deliver(&who.capability, Reply::Failed { kind, message });
    let again = turn(&mut engine).0.len();
    assert!(kept_for_retry(Some(refused), false, again).is_err());
}

/// What a declared header carries for the credential `name` must be a sealed handle, never
/// the value the runner's store keeps under that name.
fn sealed_not_planted(carried: Option<String>, planted: &str) -> Result<(), String> {
    match carried {
        Some(value) if value.starts_with('\u{1}') && !value.contains(planted) => Ok(()),
        other => Err(format!("the header carries {other:?}")),
    }
}

#[test]
fn seeded_a_source_that_reads_the_runner_store_sends_its_value() {
    let planted = "planted-0123456789abcdef";
    let store = exact_data_seam::Store::new(
        &format!("secret.keep {SECRET}"),
        [(SECRET.to_owned(), planted.as_bytes().to_vec())],
    );
    assert_eq!(
        store.get(SECRET),
        Some(planted),
        "the store keeps the value"
    );

    // The link: the account engine seals every credential, whatever the store keeps.
    let world = World::new();
    let (mut engine, plan) = bare(&world);
    let alice = snapshot(&world, AccountState::SignedIn, "alice", "");
    let [who]: [_; 1] = answer_account(&mut engine, &plan, &alice)
        .try_into()
        .unwrap();
    let carried = who
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .and_then(|(_, value)| value.strip_prefix("Bearer "))
        .map(str::to_owned);
    sealed_not_planted(carried, planted).unwrap();

    // The handle is filled only from the login: with nobody signed in, the request is
    // refused unsent, and the planted value is not a fallback.
    let seal = engine.account_seal().unwrap().to_owned();
    let controller =
        AuthSessionController::new(world.auth(), &world.store, Counted::new()).unwrap();
    let read = |name: &str| controller.read_secret_for_header(name);
    let refused = fill(who.headers, &seal, |n| n == SECRET, read).unwrap_err();
    assert!(
        refused.contains("is absent") && !refused.contains(planted),
        "{refused}"
    );

    // The seed: reading directly from the store sends the planted value instead of a handle.
    assert!(sealed_not_planted(store.get(SECRET).map(str::to_owned), planted).is_err());
}

#[test]
fn a_reply_past_the_login_generation_is_refused() {
    let world = World::new();
    alice_signed_in(&world);
    // Alice's profile request is held; she signs out and Bob signs in.
    let mut host = world.launch();
    host.hold = true;
    host.settle();
    let [alice_profile]: [_; 1] = std::mem::take(&mut host.held).try_into().unwrap();
    host.hold = false;
    host.press("sign-out");
    host.pick("bob");
    host.press("sign-in");
    assert_eq!(host.account().1, "bob");
    let stale = || Reply::Response {
        status: 200,
        headers: vec![],
        body: br#"{"subject":"alice"}"#.to_vec(),
    };
    // The door refuses it by its generation; the engine it would reach is new and refuses it
    // by its own, so the door's fence on replies has no failure of its own to seed.
    let verdict = host.door.deliver(alice_profile.capability(), stale());
    assert_eq!(verdict, Verdict::StaleGeneration);
    let verdict = host
        .engine()
        .deliver(alice_profile.capability().engine(), stale());
    assert_eq!(verdict, Verdict::StaleGeneration);
    assert_eq!(host.profile().as_deref(), Some("bob"));
}

/// A write the retired engine admitted never reaches the account's files.
fn stale_write_fenced(notes: &[String]) -> Result<(), String> {
    match notes.iter().any(|n| n == "stale write") {
        false => Ok(()),
        true => Err(format!("the stale write was committed: {notes:?}")),
    }
}

/// Alice's partition, started as the door starts it in the directory `directory` makes, with
/// no door around it.
fn alice_partition<D, F>(world: &World, directory: F) -> Started<Engine>
where
    D: StoreDirectory + 'static,
    F: Fn() -> D + Clone + Send + 'static,
{
    loop {
        let read = CollectionPlan::decode_extended;
        let plan = CollectionPlan::decode_with_account(&world.envelope, Admission::Open, read);
        let plan = plan.unwrap();
        let key = exact_auth_oauth::account_key(&world.issuer(), "alice");
        let account = AccountDirectory::new(&world.base(), &key).unwrap();
        let links = ProductLinks {
            collection: CollectionLinks::for_admitted_plan(&plan),
            writer: ProjectedOrigin::LINKS,
        };
        let open = product(world.draws.clone()).opener();
        let mut starting = start_account(
            plan,
            links,
            account,
            directory.clone(),
            descriptor,
            Duration::from_secs(60),
            || {},
            move |launched, selection| open(selection, launched).map(Engine),
        )
        .unwrap();
        loop {
            starting = match starting.pump() {
                Progress::Waiting(starting) => starting,
                Progress::Ready(started) => return started,
                Progress::Refused(why) if why.retry() == Retry::Later => break,
                Progress::Refused(why) => panic!("{why:?}"),
            };
            std::thread::sleep(Duration::from_millis(1));
        }
        // The last launch's writer still holds the lease.
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Alice's native directory, through the world's gate.
fn gated(world: &World) -> impl Fn() -> Gated + Clone + Send + 'static {
    let read = CollectionPlan::decode_extended;
    let plan = CollectionPlan::decode_with_account(&world.envelope, Admission::Open, read);
    let plan = plan.unwrap();
    let app_id = plan.plan().app_id.clone();
    let name = plan.declaration().name.clone();
    let partition = account_collection_partition(&app_id, &world.issuer(), "alice", &name);
    let gate = world.gate.clone();
    move || Gated {
        inner: NativeDirectory::new(partition, Default::default()),
        gate: gate.clone(),
    }
}

fn settle<D: Door<CollectionCapability>>(started: &mut Started<Engine, D>) {
    started.post_released();
    while started.pump() > 0 || started.outstanding > 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn close<D: Door<CollectionCapability> + AsyncClose>(started: Started<Engine, D>) {
    let mut closing = started.begin_close(|| {});
    loop {
        closing = match closing.pump() {
            CloseProgress::Closing(closing) => closing,
            CloseProgress::Closed(_) => return,
        };
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Open the engine signed in as Alice and settle it.
fn signed_in<D: Door<CollectionCapability>>(world: &World, started: &mut Started<Engine, D>) {
    let (_, plan) = bare(world);
    let engine = &mut started.engine.0;
    engine.open("/").unwrap();
    let alice = snapshot(world, AccountState::SignedIn, "alice", "");
    answer_account(engine, &plan, &alice);
    settle(started);
}

/// Admit a write, move the generation `live` on, post the write and close.
fn admit_after_sign_out<D>(world: &World, mut started: Started<Engine, D>, live: &AtomicU64)
where
    D: Door<CollectionCapability> + AsyncClose,
{
    signed_in(world, &mut started);
    post(&mut started.engine.0, "draft", Some("stale write"));
    post(&mut started.engine.0, "add", None);
    live.fetch_add(1, SeqCst);
    settle(&mut started);
    close(started);
}

/// The notes Alice sees when she launches next.
fn alice_notes(world: &World) -> Vec<String> {
    let mut host = world.launch();
    host.settle();
    assert_eq!(host.phase(), Phase::Inside);
    host.notes()
}

#[test]
fn seeded_a_writer_without_the_fence_commits_a_retired_engine_write() {
    let world = World::new();
    alice_signed_in(&world);

    // The link: the door's writer, fenced at the generation it opened under.
    let live = Arc::new(AtomicU64::new(0));
    let fence = Fence::new(live.clone(), Arc::new(Remembered(0)), 0);
    let started = alice_partition(&world, gated(&world));
    let started = started.with_door(|writer| Fenced::new(writer, fence));
    admit_after_sign_out(&world, started, &live);
    stale_write_fenced(&alice_notes(&world)).unwrap();

    // The seed: the same partition's writer, unfenced.
    let unfenced = alice_partition(&world, gated(&world));
    admit_after_sign_out(&world, unfenced, &AtomicU64::new(0));
    assert!(stale_write_fenced(&alice_notes(&world)).is_err());
}

/// Alice's notes, read through a launch that signs her in when nobody is.
fn alice_notes_signed_in(world: &World) -> Vec<String> {
    let mut host = world.launch();
    host.settle();
    if host.phase() != Phase::Inside {
        host.pick("alice");
        host.press("sign-in");
        host.wait_for_lease();
        host.settle();
    }
    assert_eq!(host.phase(), Phase::Inside);
    host.notes()
}

/// The committed login as one handle remembers it, never read from the store again: a
/// revision kept in a handle's own memory, blind to a sign-out through another handle.
struct Remembered(u64);

impl Committed for Remembered {
    fn holding(&self, revision: u64, _: bool, then: &mut dyn FnMut()) -> Result<(), Unheld> {
        if revision != self.0 {
            return Err(Unheld::Moved);
        }
        then();
        Ok(())
    }
}

/// Admit a write and post it to a writer the gate holds before its commit; then let another
/// session sign out through its own handle over the same store, let the writer go and close.
fn post_before_another_signs_out<D>(world: &World, mut started: Started<Engine, D>)
where
    D: Door<CollectionCapability> + AsyncClose,
{
    signed_in(world, &mut started);
    world.gate.arm(Hold::Read);
    post(&mut started.engine.0, "draft", Some("stale write"));
    post(&mut started.engine.0, "add", None);
    started.post_released();
    assert_eq!(started.outstanding, 1, "the write is posted");
    world.gate.wait_held();
    assert!(other(world).sign_out().unwrap().ok);
    world.gate.release();
    settle(&mut started);
    close(started);
}

#[test]
fn seeded_a_store_fenced_by_its_own_handle_commits_a_write_posted_before_another_signs_out() {
    let world = World::new();
    alice_signed_in(&world);

    // The link, through the door: a write is posted to Alice's writer, which the gate holds
    // before its commit. Another session signs out through its own handle over the same
    // credential directory, as another process would, and this door is not pumped until the
    // writer has answered: the store reads the persisted login under the lease and refuses
    // the commit on the writer's own thread.
    let mut host = world.launch();
    host.settle();
    assert_eq!(host.phase(), Phase::Inside);
    world.gate.arm(Hold::Read);
    host.post("draft", Some("stale write"));
    host.post("add", None);
    let seen = host.wakes();
    host.door.pump();
    world.gate.wait_held();
    assert!(other(&world).sign_out().unwrap().ok);
    world.gate.release();
    host.wait_wake(seen);
    host.settle();
    assert_eq!(host.phase(), Phase::Outside);
    drop(host);
    stale_write_fenced(&alice_notes_signed_in(&world)).unwrap();

    // The seed: the same writer and the same sign-out, its store fenced only by the revision
    // its own handle remembers.
    let live = Arc::new(AtomicU64::new(0));
    let fence = Fence::new(live.clone(), Arc::new(Remembered(0)), 0);
    let (post_fence, store_fence) = (fence.clone(), fence);
    let directory = gated(&world);
    let local = move || FencedDirectory::new(directory(), store_fence.clone());
    let started = alice_partition(&world, local);
    let started = started.with_door(|writer| Fenced::new(writer, post_fence));
    post_before_another_signs_out(&world, started);
    assert!(stale_write_fenced(&alice_notes_signed_in(&world)).is_err());
}

/// The body the bearer endpoint answers `whoAmI` with.
const PROFILE: &str = r#"{"subject":"alice"}"#;

/// The Notebook with `whoAmI` asked of `url`.
fn asking(url: String) -> impl Fn(String) -> String {
    move |source| {
        let me = source.split("url \"").nth(1).unwrap().split('"').next();
        source.replace(me.unwrap(), &url)
    }
}

/// Alice's door, inside her partition, her profile request held unsent.
fn profile_held(world: &World) -> (Host<'_>, exact_auth_door::DoorWork) {
    alice_signed_in(world);
    let mut host = world.launch();
    host.hold = true;
    host.settle();
    host.hold = false;
    let [who]: [_; 1] = std::mem::take(&mut host.held).try_into().unwrap();
    (host, who)
}

/// A sign-out that finished well before the store's lease wait of two seconds.
fn sign_out_not_kept(waited: Duration) -> Result<(), String> {
    match waited < Duration::from_millis(1500) {
        true => Ok(()),
        false => Err(format!(
            "the sign-out waited {waited:?} for a bearer's answer"
        )),
    }
}

#[test]
fn seeded_a_carrier_that_waits_for_its_answer_under_the_lease_keeps_a_sign_out_waiting() {
    let endpoint = Withholding::listen("/api/me", PROFILE);
    let world = World::with(asking(endpoint.url.clone()));

    // The link: the bearer endpoint sends its answer's headers and withholds the body. The
    // dispatch hands the request off and returns, the lease let go; another door's sign-out
    // finishes at once, and the answer, when it arrives, is refused.
    let (mut first, who) = profile_held(&world);
    // The second door finds Alice's partition held by the first and stays outside it.
    let mut second = world.launch_with(vec![SECRET.into()], Duration::from_secs(60));
    second.settle();
    assert_eq!(second.account().0, "signed-in");
    endpoint.arm();
    let mut sent = Vec::new();
    let began = Instant::now();
    let pending = first.door.dispatch(&who, |out| send(&mut sent, out));
    let pending = pending.ok().unwrap();
    let handed = began.elapsed();
    endpoint.wait_asked();
    assert!(
        handed < Duration::from_secs(1),
        "the hand-off took {handed:?}"
    );
    let began = Instant::now();
    second.press("sign-out");
    let waited = began.elapsed();
    endpoint.release();
    sign_out_not_kept(waited).unwrap();
    assert_eq!(second.account().0, "signed-out");
    let late = first.door.deliver(who.capability(), pending.reply());
    assert_eq!(late, Verdict::StaleGeneration);
    first.settle();
    assert_eq!(first.account().0, "signed-out");
    drop((first, second));

    // The seed: a carrier that reads the answer inside the hand-off keeps another handle's
    // sign-out waiting until the lease's wait runs out.
    let (mut first, who) = profile_held(&world);
    let (store, auth) = (&world.beside, world.auth());
    let (ready, opened) = mpsc::channel();
    endpoint.arm();
    let (refused, waited) = std::thread::scope(|scope| {
        let endpoint = &endpoint;
        let signing_out = scope.spawn(move || {
            let mut session = other_over(store, auth);
            ready.send(()).unwrap();
            endpoint.wait_asked();
            let began = Instant::now();
            let refused = session.sign_out();
            let waited = began.elapsed();
            endpoint.release();
            (refused, waited)
        });
        opened.recv().unwrap();
        let mut sent = Vec::new();
        let answered = first
            .door
            .dispatch(&who, |out| send(&mut sent, out).reply());
        assert!(answered.is_ok());
        signing_out.join().unwrap()
    });
    assert_eq!(refused.err(), Some(AuthError::StorageBusy));
    assert!(sign_out_not_kept(waited).is_err());
}
