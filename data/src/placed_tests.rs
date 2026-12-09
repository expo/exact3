//! Placed's owner queue and retirements (tests).
use super::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Slow {
    started: Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
    retired: Arc<Mutex<Vec<String>>>,
}

impl DataSource for Slow {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::Number(0.0))
    }

    fn app_id(&self) -> &str {
        "com.exact.test"
    }

    fn grants(&self) -> &str {
        "secret.keep document"
    }

    fn answer(&mut self, _: &mut Store, source: &str, _: &[Value]) -> Result<Answer, DataError> {
        if source == "slow" {
            self.started.send(()).unwrap();
            self.release.recv().unwrap();
        }
        Ok(Answer::Now(Value::Number(0.0)))
    }

    fn module_landed(&mut self, store: &mut Store, _: u64, _: Outcome) -> Result<(), DataError> {
        store.set_durable("document", &format!("kept at {}", store.clock_ms()))?;
        Ok(())
    }

    fn forgotten(&mut self, store: &Store, _: &[InFlight<'_>]) {
        self.retired
            .lock()
            .unwrap()
            .push(store.get("document").unwrap_or("").to_string());
    }
}

fn send(dispatch: Dispatch) -> std::sync::mpsc::Receiver<Outcome> {
    let Dispatch::Run(Work::Later(work)) = dispatch else {
        panic!("an owner turn");
    };
    let (tx, rx) = channel();
    work(Reply::new(move |outcome| {
        tx.send(outcome).unwrap();
    }));
    rx
}

/// A source whose `abort` turn aborts the fetch Mutation(0) awaits (its
/// module's ticket 7).
#[derive(Default)]
struct Aborting {
    aborted: Vec<u64>,
}
impl DataSource for Aborting {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::Number(0.0))
    }
    fn app_id(&self) -> &str {
        "com.exact.test"
    }
    fn grants(&self) -> &str {
        ""
    }
    fn answer(&mut self, _: &mut Store, source: &str, _: &[Value]) -> Result<Answer, DataError> {
        if source == "abort" {
            self.aborted.push(7);
        }
        Ok(Answer::Now(Value::Number(0.0)))
    }
    fn take_aborted(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.aborted)
    }
    /// A let-go call's `finally` aborts another call's fetch (its 9).
    fn forgotten(&mut self, _: &Store, _: &[InFlight<'_>]) {
        self.aborted.push(9);
    }
}

#[test]
fn an_abort_made_on_the_owner_is_handed_over_even_when_its_turns_reply_is_discarded() {
    let mut placed = Placed::new(Aborting::default(), Placement::Worker);
    placed.activate().unwrap();
    let mut store = Store::new("", []);
    let token = match placed.answer(&mut store, "abort", &[]).unwrap() {
        Answer::Later(request) => request.continuation.unwrap(),
        _ => panic!("a worker answer"),
    };
    // The turn runs on the owner; its reply is never applied, as a
    // superseded answer's is not.
    let (woke, wakes) = channel();
    let woke = Mutex::new(woke);
    placed.abort_wake(Arc::new(move || {
        let _ = woke.lock().unwrap().send(());
    }));
    let reply = send(placed.dispatch(token, &store));
    reply.recv_timeout(Duration::from_secs(5)).unwrap();
    // The host is woken too, as a discarded reply brings it nothing.
    wakes
        .recv_timeout(Duration::from_secs(5))
        .expect("the host was woken");
    assert_eq!(placed.take_aborted(), [7]);
    assert!(placed.take_aborted().is_empty(), "taken once");
}

#[test]
fn an_abort_made_in_a_let_go_on_the_owner_wakes_the_host() {
    let mut placed = Placed::new(Aborting::default(), Placement::Worker);
    placed.activate().unwrap();
    let (woke, wakes) = channel();
    let woke = Mutex::new(woke);
    placed.abort_wake(Arc::new(move || {
        let _ = woke.lock().unwrap().send(());
    }));
    // No reply follows a let-go: only the wake tells the host to collect.
    placed.forgotten(&Store::new("", []), &[]);
    wakes
        .recv_timeout(Duration::from_secs(5))
        .expect("the host was woken");
    assert_eq!(placed.take_aborted(), [9]);
}

#[test]
fn blocked_owner_keeps_only_latest_retirement_before_next_turn() {
    let (started_tx, started_rx) = channel();
    let (release_tx, release_rx) = channel();
    let retired = Arc::new(Mutex::new(Vec::new()));
    let mut placed = Placed::new(
        Slow {
            started: started_tx,
            release: release_rx,
            retired: retired.clone(),
        },
        Placement::Worker,
    );
    // The owner queue's own mechanics, with several turns queued at once.
    placed.unordered = true;
    placed.activate().unwrap();
    let mut store = Store::new("secret.keep document", []);
    let slow = match placed.answer(&mut store, "slow", &[]).unwrap() {
        Answer::Later(request) => request.continuation.unwrap(),
        _ => panic!("a worker answer"),
    };
    let first = send(placed.dispatch(slow, &store));
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    for i in 0..128 {
        store
            .set("document", &format!("{i}:{}", "x".repeat(256 * 1024)))
            .unwrap();
        placed.forgotten(&store, &[]);
    }
    let queue = placed.owner.as_ref().unwrap().lock().unwrap();
    let slot = queue.pending.as_ref().unwrap().lock().unwrap();
    let snapshot = &slot.as_ref().unwrap().1;
    assert_eq!(snapshot.len(), 1);
    assert!(snapshot[0].1.len() < 257 * 1024);
    drop(slot);
    drop(queue);
    let next = match placed.answer(&mut store, "next", &[]).unwrap() {
        Answer::Later(request) => request.continuation.unwrap(),
        _ => panic!("a worker answer"),
    };
    let second = send(placed.dispatch(next, &store));
    store.set("document", "after-next").unwrap();
    placed.forgotten(&store, &[]);
    let barrier = match placed.answer(&mut store, "barrier", &[]).unwrap() {
        Answer::Later(request) => request.continuation.unwrap(),
        _ => panic!("a worker answer"),
    };
    let third = send(placed.dispatch(barrier, &store));
    release_tx.send(()).unwrap();
    first.recv_timeout(Duration::from_secs(5)).unwrap();
    second.recv_timeout(Duration::from_secs(5)).unwrap();
    third.recv_timeout(Duration::from_secs(5)).unwrap();
    let seen = retired.lock().unwrap();
    assert_eq!(
        seen.len(),
        2,
        "redundant retirement snapshots reached the owner"
    );
    assert!(seen[0].starts_with("127:"));
    assert_eq!(seen[1], "after-next");
}

/// What a worker instance heard was still in flight, by source.
struct Hears {
    started: Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
    views: Arc<Mutex<Vec<Vec<String>>>>,
    answered: Arc<Mutex<Vec<String>>>,
}

impl DataSource for Hears {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::Number(0.0))
    }

    fn answer(&mut self, _: &mut Store, source: &str, _: &[Value]) -> Result<Answer, DataError> {
        self.answered.lock().unwrap().push(source.to_string());
        if source == "slow" {
            self.started.send(()).unwrap();
            self.release.recv().unwrap();
        }
        Ok(Answer::Now(Value::Number(0.0)))
    }

    fn forgotten(&mut self, _: &Store, in_flight: &[InFlight<'_>]) {
        let view = in_flight.iter().map(|f| f.source.to_string()).collect();
        self.views.lock().unwrap().push(view);
    }
}

/// A call let go while the owner is busy, its replacement (the same key)
/// dispatched but its turn not yet queued, and a second retirement then:
/// the two retirements coalesce, and the call the first let go must still
/// be let go on the owner (its key is not in flight for it).
#[test]
fn a_coalesced_retirement_still_lets_go_what_an_earlier_one_did() {
    let (started_tx, started_rx) = channel();
    let (release_tx, release_rx) = channel();
    let views = Arc::new(Mutex::new(Vec::new()));
    let mut placed = Placed::new(
        Hears {
            started: started_tx,
            release: release_rx,
            views: views.clone(),
            answered: Default::default(),
        },
        Placement::Worker,
    );
    placed.activate().unwrap();
    let mut store = Store::new("", []);
    let token = |placed: &mut Placed<Hears>, store: &mut Store, source: &str| {
        let answer = placed.answer_for(Target::Resource(0), store, source, &[Value::Number(1.0)]);
        match answer.unwrap() {
            Answer::Later(request) => request.continuation.unwrap(),
            _ => panic!("a worker answer"),
        }
    };
    let slow = token(&mut placed, &mut store, "slow");
    let first = send(placed.dispatch(slow, &store));
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    // A (`read`) is replaced by B (`read`, equal arguments), recorded and
    // not yet dispatched: the first retirement leaves `read` out.
    let replacement = token(&mut placed, &mut store, "read");
    let args = [Value::Number(1.0)];
    let in_flight = [InFlight {
        target: Target::Resource(0),
        source: "read",
        args: &args,
        fetch: None,
        continuation: Some(replacement),
    }];
    placed.forgotten(&store, &in_flight);
    // B is dispatched; its turn is not queued yet when a second
    // retirement comes, which coalesces with the first.
    let Dispatch::Run(Work::Later(turn)) = placed.dispatch(replacement, &store) else {
        panic!("an owner turn");
    };
    placed.forgotten(&store, &in_flight);
    let (tx, second) = channel();
    turn(Reply::new(move |outcome| tx.send(outcome).unwrap()));
    release_tx.send(()).unwrap();
    first.recv_timeout(Duration::from_secs(5)).unwrap();
    second.recv_timeout(Duration::from_secs(5)).unwrap();
    let views = views.lock().unwrap();
    assert!(
        views
            .first()
            .is_some_and(|view| !view.contains(&"read".to_string())),
        "the owner kept the let-go call's key in flight: {views:?}"
    );
}

/// A key both coalesced retirements keep, each for a different call (the
/// second's view after a newer call for the key was dispatched): the owner
/// still hears it in flight. Its views carry no tokens (`forget` sends
/// none: the proxy's mean nothing there), so a key both keep is kept.
#[test]
fn a_key_both_coalesced_retirements_keep_stays_in_flight() {
    let (started_tx, started_rx) = channel();
    let (release_tx, release_rx) = channel();
    let views = Arc::new(Mutex::new(Vec::new()));
    let mut placed = Placed::new(
        Hears {
            started: started_tx,
            release: release_rx,
            views: views.clone(),
            answered: Default::default(),
        },
        Placement::Worker,
    );
    // The owner queue's own mechanics, with several turns queued at once.
    placed.unordered = true;
    placed.activate().unwrap();
    let mut store = Store::new("", []);
    let args = [Value::Number(1.0)];
    let mut token = |placed: &mut Placed<Hears>, source: &str| {
        let answer = placed.answer_for(Target::Resource(0), &mut store, source, &args);
        match answer.unwrap() {
            Answer::Later(request) => request.continuation.unwrap(),
            _ => panic!("a worker answer"),
        }
    };
    let slow = token(&mut placed, "slow");
    let empty = Store::new("", []);
    let first = send(placed.dispatch(slow, &empty));
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let view = |continuation| {
        [InFlight {
            target: Target::Resource(0),
            source: "read",
            args: &args,
            fetch: None,
            continuation: Some(continuation),
        }]
    };
    let mut turns = Vec::new();
    for _ in 0..2 {
        let call = token(&mut placed, "read");
        let Dispatch::Run(Work::Later(turn)) = placed.dispatch(call, &empty) else {
            panic!("an owner turn");
        };
        placed.forgotten(&empty, &view(call));
        turns.push(turn);
    }
    let mut replies = Vec::new();
    for turn in turns {
        let (tx, rx) = channel();
        turn(Reply::new(move |outcome| tx.send(outcome).unwrap()));
        replies.push(rx);
    }
    release_tx.send(()).unwrap();
    first.recv_timeout(Duration::from_secs(5)).unwrap();
    for reply in replies {
        reply.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    let views = views.lock().unwrap();
    assert_eq!(views.first(), Some(&vec!["read".to_string()]), "{views:?}");
}

/// A turn dispatched whose job the host hands over only after a
/// retirement let its call go is never sent: begun after the marker, it
/// would park on the owner for good.
#[test]
fn a_turn_handed_over_after_its_call_was_let_go_never_begins() {
    let (started_tx, started_rx) = channel();
    let (release_tx, release_rx) = channel();
    let answered = Arc::new(Mutex::new(Vec::new()));
    let mut placed = Placed::new(
        Hears {
            started: started_tx,
            release: release_rx,
            views: Default::default(),
            answered: answered.clone(),
        },
        Placement::Worker,
    );
    // The owner queue's own mechanics, with several turns queued at once.
    placed.unordered = true;
    placed.activate().unwrap();
    let mut store = Store::new("", []);
    let args = [Value::Number(1.0)];
    let mut token = |placed: &mut Placed<Hears>, source: &str| {
        let answer = placed.answer_for(Target::Resource(0), &mut store, source, &args);
        match answer.unwrap() {
            Answer::Later(request) => request.continuation.unwrap(),
            _ => panic!("a worker answer"),
        }
    };
    let empty = Store::new("", []);
    let slow = token(&mut placed, "slow");
    let first = send(placed.dispatch(slow, &empty));
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let read = token(&mut placed, "read");
    let Dispatch::Run(Work::Later(turn)) = placed.dispatch(read, &empty) else {
        panic!("an owner turn");
    };
    // Let go (nothing in flight), then its job is handed over.
    placed.forgotten(&empty, &[]);
    let (tx, reply) = channel();
    turn(Reply::new(move |outcome| tx.send(outcome).unwrap()));
    // Its reply is dropped unsent: `Aborted`, so the ticket ends.
    let outcome = reply.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Failed {
                kind: exact_data_seam::FailureKind::Aborted,
                ..
            }
        ),
        "{outcome:?}"
    );
    // A later turn, then the owner drains: `read` never began.
    let barrier = token(&mut placed, "barrier");
    let last = send(placed.dispatch(barrier, &empty));
    release_tx.send(()).unwrap();
    first.recv_timeout(Duration::from_secs(5)).unwrap();
    last.recv_timeout(Duration::from_secs(5)).unwrap();
    let answered = answered.lock().unwrap();
    assert_eq!(
        *answered,
        ["slow", "barrier"],
        "the let-go call began on the owner"
    );
}

/// A turn dispatched and not yet handed over survives a retirement that
/// keeps its call: an untargeted one (a tool handler's, which the
/// instance never lets go), and a targeted one whose key is in flight
/// with no token (a wrapper that does not pass the token on). An
/// abandoned one leaves no entry.
#[test]
fn a_turn_not_yet_handed_over_survives_a_retirement_that_keeps_its_call() {
    let (started_tx, started_rx) = channel();
    let (release_tx, release_rx) = channel();
    let answered = Arc::new(Mutex::new(Vec::new()));
    let mut placed = Placed::new(
        Hears {
            started: started_tx,
            release: release_rx,
            views: Default::default(),
            answered: answered.clone(),
        },
        Placement::Worker,
    );
    // The owner queue's own mechanics, with several turns queued at once.
    placed.unordered = true;
    placed.activate().unwrap();
    let mut store = Store::new("", []);
    let args = [Value::Number(1.0)];
    let later = |answer: Result<Answer, DataError>| match answer.unwrap() {
        Answer::Later(request) => request.continuation.unwrap(),
        _ => panic!("a worker answer"),
    };
    let empty = Store::new("", []);
    let slow = later(placed.answer(&mut store, "slow", &args));
    let first = send(placed.dispatch(slow, &empty));
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let handler = later(placed.answer(&mut store, "handler", &args));
    let read = later(placed.answer_for(Target::Resource(0), &mut store, "read", &args));
    let abandoned = later(placed.answer_for(Target::Resource(1), &mut store, "gone", &args));
    let turn = |dispatch| match dispatch {
        Dispatch::Run(Work::Later(turn)) => turn,
        _ => panic!("an owner turn"),
    };
    let handler_turn = turn(placed.dispatch(handler, &empty));
    let read_turn = turn(placed.dispatch(read, &empty));
    drop(turn(placed.dispatch(abandoned, &empty)));
    let queue = placed.owner.as_ref().unwrap().lock().unwrap();
    assert!(
        !queue.unqueued.contains_key(&abandoned),
        "an abandoned turn's entry stayed"
    );
    drop(queue);
    let in_flight = [InFlight {
        target: Target::Resource(0),
        source: "read",
        args: &args,
        fetch: None,
        continuation: None,
    }];
    placed.forgotten(&empty, &in_flight);
    let mut replies = Vec::new();
    for turn in [handler_turn, read_turn] {
        let (tx, rx) = channel();
        turn(Reply::new(move |outcome| tx.send(outcome).unwrap()));
        replies.push(rx);
    }
    release_tx.send(()).unwrap();
    first.recv_timeout(Duration::from_secs(5)).unwrap();
    for reply in replies {
        let outcome = reply.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!matches!(outcome, Outcome::Failed { .. }), "{outcome:?}");
    }
    assert_eq!(*answered.lock().unwrap(), ["slow", "handler", "read"]);
    let queue = placed.owner.as_ref().unwrap().lock().unwrap();
    assert!(
        queue.unqueued.is_empty(),
        "an abandoned turn's entry stayed"
    );
}

/// The coalescing's claim, checked: random retirements and turns, the
/// owner draining now and then, let go of exactly the calls processing
/// every retirement on its own, in order, does.
#[test]
fn coalesced_retirements_let_go_what_retiring_each_in_order_does() {
    let keys: Vec<(Target, String, Vec<Vec<u8>>)> = (0..4)
        .map(|i| (Target::Resource(i), "r".to_string(), Vec::new()))
        .collect();
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    // An owner that parks a call for each turn and lets go of the parked
    // calls whose key a retirement leaves out; the calls it let go, by id.
    fn drain(
        jobs: &std::sync::mpsc::Receiver<Job>,
        parked: &mut Vec<(usize, Key)>,
        gone: &mut Vec<usize>,
        ids: &mut usize,
    ) {
        while let Ok(job) = jobs.try_recv() {
            match job {
                Job::Forgotten(slot) => {
                    let Some((view, _)) = slot.lock().unwrap().take() else {
                        continue;
                    };
                    let live: Vec<Key> = view
                        .iter()
                        .map(|((t, s, a), _)| (Some(*t), s.clone(), a.concat()))
                        .collect();
                    parked.retain(|(id, k)| {
                        let keep = live.contains(k);
                        if !keep {
                            gone.push(*id);
                        }
                        keep
                    });
                }
                Job::Answer {
                    target,
                    source,
                    args,
                    ..
                } => {
                    *ids += 1;
                    parked.push((*ids, (target, source, args.concat())));
                }
                Job::Resume { .. } => {}
                Job::Keep { .. } | Job::KeptReply { .. } => {
                    unreachable!("this fixture queues only ordinary turns")
                }
            }
        }
    }
    for _ in 0..500 {
        let (coalesce_tx, coalesce_rx) = channel();
        let (order_tx, order_rx) = channel();
        let mut coalesced = OwnerQueue {
            sender: coalesce_tx,
            pending: None,
            unqueued: HashMap::new(),
        };
        let mut ordered = OwnerQueue {
            sender: order_tx,
            pending: None,
            unqueued: HashMap::new(),
        };
        let (mut parked_c, mut gone_c, mut ids_c) = (Vec::new(), Vec::new(), 0);
        let (mut parked_o, mut gone_o, mut ids_o) = (Vec::new(), Vec::new(), 0);
        for _ in 0..30 {
            match next(3) {
                0 => {
                    let view: Vec<_> = keys
                        .iter()
                        .filter(|_| next(2) == 0)
                        .cloned()
                        .map(|call| (call, None))
                        .collect();
                    coalesced.forgotten((view.clone(), Vec::new()));
                    // In order: each its own marker, never merged.
                    ordered.pending = None;
                    ordered.forgotten((view, Vec::new()));
                }
                1 => {
                    let (target, source, args) = keys[next(4) as usize].clone();
                    let job = |reply| Job::Answer {
                        instance: None,
                        target: Some(target),
                        source: source.clone(),
                        args: args.clone(),
                        snapshot: Vec::new(),
                        clock: 0.0,
                        reply,
                    };
                    let _ = coalesced.turn(job(Reply::new(|_| {})));
                    let _ = ordered.turn(job(Reply::new(|_| {})));
                }
                _ => {
                    drain(&coalesce_rx, &mut parked_c, &mut gone_c, &mut ids_c);
                    drain(&order_rx, &mut parked_o, &mut gone_o, &mut ids_o);
                }
            }
        }
        drain(&coalesce_rx, &mut parked_c, &mut gone_c, &mut ids_c);
        drain(&order_rx, &mut parked_o, &mut gone_o, &mut ids_o);
        // The same calls let go (one merged marker lets go at once what two did one after the other).
        gone_c.sort_unstable();
        gone_o.sort_unstable();
        assert_eq!(gone_c, gone_o);
        assert_eq!(parked_c, parked_o);
    }
}

/// LLP 1016.000 D8 in a worker: a long poll attached to the worker's own
/// work is refused before that work runs.
struct PollsOtherWork(Arc<Mutex<bool>>);

impl DataSource for PollsOtherWork {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::Number(0.0))
    }

    fn answer(&mut self, _: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
        Ok(Answer::Later(
            Request::continuation(1).long_poll("since", "seq"),
        ))
    }

    fn continuation(&mut self, _: u64) -> Option<Box<dyn FnOnce() -> Outcome + Send>> {
        let ran = self.0.clone();
        Some(Box::new(move || {
            *ran.lock().unwrap() = true;
            Outcome::Storage(vec![])
        }))
    }
}

#[test]
fn a_long_poll_on_a_worker_s_own_work_is_refused_before_it_runs() {
    let ran = Arc::new(Mutex::new(false));
    let mut placed = Placed::new(PollsOtherWork(ran.clone()), Placement::Worker);
    placed.activate().unwrap();
    let mut store = Store::new("", []);
    let token = match placed.answer(&mut store, "polled", &[]).unwrap() {
        Answer::Later(request) => request.continuation.unwrap(),
        _ => panic!("a worker answer"),
    };
    let outcome = send(placed.dispatch(token, &store))
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    let refused = crate::envelope::apply(outcome, &mut store, &mut Vec::new()).unwrap_err();
    assert!(
        format!("{refused:?}").contains("exactLongPoll"),
        "{refused:?}"
    );
    assert!(!*ran.lock().unwrap(), "its work never ran");
}

/// LLP 1016.003 in a worker: a Rust source's two-way socket is refused by
/// name, not opened to only listen.
struct Subscribes;

impl DataSource for Subscribes {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::Number(0.0))
    }

    fn answer(&mut self, _: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
        Ok(Answer::Later(Request::socket("wss://stream.example/ws")))
    }
}

#[test]
fn a_rust_socket_in_a_worker_is_refused_by_name() {
    let mut placed = Placed::new(Subscribes, Placement::Worker);
    placed.activate().unwrap();
    let mut store = Store::new("", []);
    let token = match placed.answer(&mut store, "book", &[]).unwrap() {
        Answer::Later(request) => request.continuation.unwrap(),
        _ => panic!("a worker answer"),
    };
    let outcome = send(placed.dispatch(token, &store))
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    let refused = crate::envelope::apply(outcome, &mut store, &mut Vec::new()).unwrap_err();
    assert_eq!(
        format!("{refused:?}"),
        format!(
            "{:?}",
            DataError::Unavailable(
                "Request::socket is unavailable in a worker-placed source; place it on main".into()
            )
        )
    );
}

#[test]
fn a_native_storage_change_is_reported_while_the_source_is_on_its_worker() {
    let mut placed = Placed::new(Aborting::default(), Placement::Worker);
    placed.activate().unwrap();
    assert!(!placed.take_storage_changed());
    for _ in 0..2 {
        placed.note_storage_changed();
        assert!(placed.take_storage_changed());
        assert!(!placed.take_storage_changed());
    }
}

#[test]
fn an_inline_kept_reply_writes_the_store() {
    let (started, _) = channel();
    let (_, release) = channel();
    let mut placed = Placed::new(
        Slow {
            started,
            release,
            retired: Default::default(),
        },
        Placement::Main,
    );
    placed.activate().unwrap();
    let mut store = Store::new("secret.keep document", []);
    store.set_clock_ms(5000.);
    placed
        .module_landed(&mut store, 9, Dispatch::again_outcome())
        .unwrap();
    assert_eq!(store.get("document"), Some("kept at 5000"));
    assert!(store.take_writes()[0].durable);
}

#[test]
fn a_kept_reply_waits_off_the_host_while_its_owner_has_unrelated_work() {
    let (started, running) = channel();
    let (release, proceed) = channel();
    let mut placed = Placed::new(
        Slow {
            started,
            release: proceed,
            retired: Default::default(),
        },
        Placement::Worker,
    );
    placed.activate().unwrap();
    let mut store = Store::new("secret.keep document", []);
    let Answer::Later(request) = placed.answer(&mut store, "slow", &[]).unwrap() else {
        panic!("owner turn")
    };
    let slow = send(placed.dispatch(request.continuation.unwrap(), &store));
    running.recv_timeout(Duration::from_secs(5)).unwrap();
    let (wake, woke) = channel();
    placed.abort_wake(Arc::new(move || {
        let _ = wake.send(());
    }));
    placed.kept.insert(17, Some(9));
    store.set_clock_ms(5000.);
    // Only this thread can release the unrelated owner turn. Delivery must
    // return without waiting for it, and nothing enters ordered admission.
    let request = placed
        .module_delivery(&mut store, 17, Dispatch::again_outcome())
        .unwrap()
        .unwrap();
    let token = request.continuation.unwrap();
    assert!(matches!(placed.dispatch(token, &store), Dispatch::Held));
    assert!(placed.release(&store).is_empty());
    release.send(()).unwrap();
    let outcome = slow.recv_timeout(Duration::from_secs(5)).unwrap();
    // The kept reply reads and writes the Store too: it goes to the owner
    // once the turn before it is parsed (`Placed::running`).
    placed.parse(&mut store, "slow", &[], outcome).unwrap();
    assert!(placed.release(&store).is_empty());
    woke.recv_timeout(Duration::from_secs(5)).unwrap();
    let ready = placed.release(&store);
    assert_eq!(ready.len(), 1);
    let (released, Dispatch::Run(Work::Now(reply))) = ready.into_iter().next().unwrap() else {
        panic!("completed envelope")
    };
    assert_eq!(released, token);
    assert!(placed
        .module_delivery(&mut store, 17, reply())
        .unwrap()
        .is_none());
    assert_eq!(store.get("document"), Some("kept at 5000"));
    assert!(store.take_writes()[0].durable);
}

struct Retiring {
    started: Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
    identity: exact_data_seam::ModuleIdentity,
}
impl DataSource for Retiring {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
    fn answer(&mut self, _: &mut Store, source: &str, _: &[Value]) -> Result<Answer, DataError> {
        if source == "timer" {
            return Ok(Answer::Later(Request::continuation(700).due(10000)));
        }
        self.started.send(()).unwrap();
        self.release.recv_timeout(Duration::from_secs(5)).unwrap();
        self.identity.retire("heap exhausted".into());
        Err(DataError::Failed(
            exact_data_seam::failure::FailureCode::Error,
            "heap exhausted".into(),
            String::new(),
        ))
    }
    fn module_identity(&self, _: &str) -> Option<exact_data_seam::ModuleIdentity> {
        Some(self.identity.clone())
    }
}

fn worker_heap_failures(forgotten: bool) {
    let (started, running) = channel();
    let (release, proceed) = channel();
    let mut placed = Placed::new(
        Retiring {
            started,
            release: proceed,
            identity: Default::default(),
        },
        Placement::Worker,
    );
    // Generation cleanup with two turns on the owner at once (unordered); the
    // ordered set's cleanup with a waiter is order_tests.rs's VM-failure test.
    placed.unordered = true;
    placed.activate().unwrap();
    let instance = placed.module_identity("").unwrap().instance();
    let mut store = Store::new("", []);
    let Answer::Later(turn) = placed
        .answer_for(Target::Resource(0), &mut store, "timer", &[])
        .unwrap()
    else {
        panic!("turn")
    };
    let envelope = send(placed.dispatch(turn.continuation.unwrap(), &store))
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    if forgotten {
        placed
            .parse_for(
                Target::Resource(0),
                &mut store,
                "timer",
                &[],
                envelope.clone(),
            )
            .unwrap();
        assert_eq!(placed.recorded.len(), 1);
    }
    let Answer::Later(crash) = placed
        .answer_for(Target::Resource(1), &mut store, "crash", &[])
        .unwrap()
    else {
        panic!("turn")
    };
    let reply = send(placed.dispatch(crash.continuation.unwrap(), &store));
    running.recv_timeout(Duration::from_secs(5)).unwrap();
    if forgotten {
        placed.forgotten(&store, &[]);
    }
    release.send(()).unwrap();
    let failed_turn = reply.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(instance.failure(), Some("heap exhausted"));
    if !forgotten {
        let Answer::Later(timer) = placed
            .parse_for(Target::Resource(0), &mut store, "timer", &[], envelope)
            .unwrap()
        else {
            panic!("timer")
        };
        placed.discard(timer.continuation.unwrap());
        assert!(placed
            .parse_for(Target::Resource(1), &mut store, "crash", &[], failed_turn)
            .is_err());
    }
    placed.take_aborted();
    assert!(placed.recorded.is_empty());
    assert!(placed.stages.is_empty());
    assert!(placed.hosted.is_empty());
    assert!(placed.sent.is_empty());
    assert!(placed.kept.is_empty());
    assert!(placed.deliveries.is_empty());
    assert!(placed.delivery_waiters.is_empty());
    assert!(placed.more.is_empty());
    assert!(placed
        .owner
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .unqueued
        .is_empty());
    assert!(placed
        .module_identity("")
        .unwrap()
        .instance()
        .failure()
        .is_none());
}

#[test]
fn worker_retirement_precedes_envelope_delivery() {
    worker_heap_failures(false);
}

#[test]
fn worker_retirement_needs_no_forgotten_continuation_records() {
    worker_heap_failures(true);
}

#[test]
fn repeated_successful_worker_timers_and_discards_leave_no_bookkeeping() {
    struct Timer;
    impl DataSource for Timer {
        fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
            unreachable!()
        }
        fn answer(&mut self, _: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
            Ok(Answer::Later(Request::continuation(1).due(10)))
        }
        fn parse(
            &mut self,
            _: &mut Store,
            _: &str,
            _: &[Value],
            _: Outcome,
        ) -> Result<Answer, DataError> {
            Ok(Answer::Now(Value::str("done")))
        }
    }
    let mut placed = Placed::new(Timer, Placement::Worker);
    placed.activate().unwrap();
    let mut store = Store::default();
    for cancel in [false, true] {
        for _ in 0..32 {
            let Answer::Later(turn) = placed
                .answer_for(Target::Resource(0), &mut store, "timer", &[])
                .unwrap()
            else {
                panic!("turn")
            };
            let outcome = send(placed.dispatch(turn.continuation.unwrap(), &store))
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            let Answer::Later(timer) = placed
                .parse_for(Target::Resource(0), &mut store, "timer", &[], outcome)
                .unwrap()
            else {
                panic!("timer")
            };
            if cancel {
                placed.discard(timer.continuation.unwrap());
            } else {
                let outcome = send(placed.dispatch(timer.continuation.unwrap(), &store))
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                assert_eq!(
                    placed
                        .parse_for(Target::Resource(0), &mut store, "timer", &[], outcome)
                        .unwrap(),
                    Answer::Now(Value::str("done"))
                );
            }
            assert!(placed.recorded.is_empty());
            assert!(placed.stages.is_empty());
            assert!(placed.hosted.is_empty());
            assert!(placed.sent.is_empty());
            assert!(placed.kept.is_empty());
            assert!(placed.more.is_empty());
            assert!(placed
                .owner
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .unqueued
                .is_empty());
        }
    }
}

/// A read-modify-write turn: `bump` reads the kept `count` and keeps one more.
struct Bump;
impl DataSource for Bump {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::Number(0.0))
    }
    fn app_id(&self) -> &str {
        "com.exact.test"
    }
    fn grants(&self) -> &str {
        "secret.keep count"
    }
    fn answer(&mut self, store: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
        let count: u32 = store.get("count").unwrap_or("0").parse().unwrap();
        store.set("count", &(count + 1).to_string())?;
        Ok(Answer::Now(Value::Number(f64::from(count + 1))))
    }
}

/// Two `bump` turns through a worker, the second dispatched before the
/// first's reply is parsed (the Apple pump hands out every request before
/// their replies commit), or after it. `ordered: false` switches the
/// worker's order off, the seed the check below must refuse. Returns the
/// kept count.
fn two_bumps(second_after_first_reply: bool, ordered: bool) -> String {
    let mut placed = Placed::new(Bump, Placement::Worker);
    placed.unordered = !ordered;
    placed.activate().unwrap();
    let mut store = Store::new("secret.keep count", []);
    let turn = |placed: &mut Placed<Bump>, store: &mut Store, target| {
        let Answer::Later(request) = placed.answer_for(target, store, "bump", &[]).unwrap() else {
            panic!("an owner turn")
        };
        request.continuation.unwrap()
    };
    let parse = |placed: &mut Placed<Bump>,
                 store: &mut Store,
                 target,
                 rx: std::sync::mpsc::Receiver<Outcome>| {
        let outcome = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        placed
            .parse_for(target, store, "bump", &[], outcome)
            .unwrap();
    };
    let (first, second) = (Target::Mutation(0), Target::Mutation(1));
    let a = turn(&mut placed, &mut store, first);
    let first_reply = send(placed.dispatch(a, &store));
    if second_after_first_reply {
        parse(&mut placed, &mut store, first, first_reply);
        let b = turn(&mut placed, &mut store, second);
        let second_reply = send(placed.dispatch(b, &store));
        parse(&mut placed, &mut store, second, second_reply);
    } else {
        // Dispatched before the first's reply is parsed, the second waits
        // for it, and `release` hands it out once that reply is parsed.
        let b = turn(&mut placed, &mut store, second);
        let early = match placed.dispatch(b, &store) {
            Dispatch::Held => None,
            dispatch => Some(send(dispatch)),
        };
        assert_eq!(early.is_none(), ordered, "an ordered worker holds it");
        parse(&mut placed, &mut store, first, first_reply);
        let second_reply = early.unwrap_or_else(|| {
            let mut released = placed.release(&store);
            assert_eq!(released.len(), 1);
            let (token, dispatch) = released.remove(0);
            assert_eq!(token, b);
            send(dispatch)
        });
        parse(&mut placed, &mut store, second, second_reply);
    }
    store.get("count").unwrap_or("").to_string()
}

/// A lone `Placed` worker's turn reads the Store as it is at its dispatch, so
/// a second read-modify-write dispatched before the first's reply commits
/// would read the old value and lose one update; the worker's order holds
/// the second until that reply is parsed.
#[test]
fn two_read_modify_write_turns_through_a_worker_keep_both_updates() {
    assert_eq!(
        two_bumps(true, true),
        "2",
        "the second dispatched after the first's reply"
    );
    assert_eq!(
        two_bumps(false, true),
        "2",
        "the second dispatched before the first's reply"
    );
}

/// The seed: with the order off, the interleaved turns both read the old
/// count and one update is lost, which the check above refuses.
#[test]
fn seeded_an_unordered_worker_loses_an_interleaved_update() {
    assert_eq!(two_bumps(true, false), "2");
    assert_eq!(two_bumps(false, false), "1", "one update is lost");
}

/// Turns held behind a running one go in the order they were dispatched, one
/// at a time; one whose running turn is discarded unrun, or let go, goes next.
#[test]
fn held_turns_go_in_order_and_after_a_discarded_or_let_go_turn() {
    fn started(placed: &mut Placed<Bump>, store: &mut Store, target: Target) -> u64 {
        let Answer::Later(request) = placed.answer_for(target, store, "bump", &[]).unwrap() else {
            panic!("an owner turn")
        };
        request.continuation.unwrap()
    }
    let finish = |placed: &mut Placed<Bump>, store: &mut Store, target, dispatch| {
        let outcome = send(dispatch).recv_timeout(Duration::from_secs(5)).unwrap();
        placed
            .parse_for(target, store, "bump", &[], outcome)
            .unwrap();
    };
    let targets = [
        Target::Mutation(0),
        Target::Mutation(1),
        Target::Mutation(2),
    ];
    let mut placed = Placed::new(Bump, Placement::Worker);
    placed.activate().unwrap();
    let mut store = Store::new("secret.keep count", []);
    let tokens = targets.map(|target| started(&mut placed, &mut store, target));
    let first = placed.dispatch(tokens[0], &store);
    assert!(matches!(placed.dispatch(tokens[1], &store), Dispatch::Held));
    assert!(matches!(placed.dispatch(tokens[2], &store), Dispatch::Held));
    assert!(
        placed.release(&store).is_empty(),
        "the first is still running"
    );
    finish(&mut placed, &mut store, targets[0], first);
    for i in [1, 2] {
        let mut released = placed.release(&store);
        assert_eq!(released.len(), 1, "one at a time");
        let (token, dispatch) = released.remove(0);
        assert_eq!(token, tokens[i], "in order");
        finish(&mut placed, &mut store, targets[i], dispatch);
    }
    assert_eq!(store.get("count"), Some("3"));

    // The running turn's closure is dropped unrun and discarded.
    let mut placed = Placed::new(Bump, Placement::Worker);
    placed.activate().unwrap();
    let mut store = Store::new("secret.keep count", []);
    let a = started(&mut placed, &mut store, targets[0]);
    let b = started(&mut placed, &mut store, targets[1]);
    drop(placed.dispatch(a, &store));
    assert!(matches!(placed.dispatch(b, &store), Dispatch::Held));
    placed.discard(a);
    let released = placed.release(&store);
    assert_eq!(released.iter().map(|(t, _)| *t).collect::<Vec<_>>(), [b]);

    // The running turn's call is let go.
    let mut placed = Placed::new(Bump, Placement::Worker);
    placed.activate().unwrap();
    let mut store = Store::new("secret.keep count", []);
    let a = started(&mut placed, &mut store, targets[0]);
    let b = started(&mut placed, &mut store, targets[1]);
    let _running = placed.dispatch(a, &store);
    assert!(matches!(placed.dispatch(b, &store), Dispatch::Held));
    placed.forgotten(
        &store,
        &[InFlight {
            target: targets[1],
            source: "bump",
            args: &[],
            fetch: None,
            continuation: Some(b),
        }],
    );
    let released = placed.release(&store);
    assert_eq!(released.iter().map(|(t, _)| *t).collect::<Vec<_>>(), [b]);
}

/// A running untargeted call (a tool's) is never let
/// go; a turn dispatched while others wait goes behind them; a held turn the
/// runner keeps in flight under its key alone keeps its call; a kept reply's
/// delivery waits for the running turn and holds the Store in its turn.
#[test]
fn a_lone_worker_s_order_survives_let_go_newcomers_and_kept_replies() {
    fn started(placed: &mut Placed<Bump>, store: &mut Store, target: Option<Target>) -> u64 {
        let answer = match target {
            Some(target) => placed.answer_for(target, store, "bump", &[]),
            None => placed.answer(store, "bump", &[]),
        };
        let Answer::Later(request) = answer.unwrap() else {
            panic!("an owner turn")
        };
        request.continuation.unwrap()
    }
    fn fresh() -> (Placed<Bump>, Store) {
        let mut placed = Placed::new(Bump, Placement::Worker);
        placed.activate().unwrap();
        (placed, Store::new("secret.keep count", []))
    }
    let (m0, m1, m2) = (
        Target::Mutation(0),
        Target::Mutation(1),
        Target::Mutation(2),
    );
    let tokens =
        |released: Vec<(u64, Dispatch)>| released.iter().map(|(t, _)| *t).collect::<Vec<_>>();

    // An untargeted call is running; letting other calls go does not end it.
    let (mut placed, mut store) = fresh();
    let tool = started(&mut placed, &mut store, None);
    let b = started(&mut placed, &mut store, Some(m1));
    let running = placed.dispatch(tool, &store);
    assert!(matches!(placed.dispatch(b, &store), Dispatch::Held));
    placed.forgotten(
        &store,
        &[InFlight {
            target: m1,
            source: "bump",
            args: &[],
            fetch: None,
            continuation: Some(b),
        }],
    );
    assert!(
        tokens(placed.release(&store)).is_empty(),
        "the tool still holds the Store"
    );
    let outcome = send(running).recv_timeout(Duration::from_secs(5)).unwrap();
    placed.parse(&mut store, "bump", &[], outcome).unwrap();
    assert_eq!(tokens(placed.release(&store)), [b]);

    // A turn dispatched after the running one ends, before `release`, goes
    // behind the turn already waiting.
    let (mut placed, mut store) = fresh();
    let a = started(&mut placed, &mut store, Some(m0));
    let b = started(&mut placed, &mut store, Some(m1));
    let c = started(&mut placed, &mut store, Some(m2));
    let running = placed.dispatch(a, &store);
    assert!(matches!(placed.dispatch(b, &store), Dispatch::Held));
    let outcome = send(running).recv_timeout(Duration::from_secs(5)).unwrap();
    placed
        .parse_for(m0, &mut store, "bump", &[], outcome)
        .unwrap();
    assert!(
        matches!(placed.dispatch(c, &store), Dispatch::Held),
        "c waits behind b"
    );
    assert_eq!(tokens(placed.release(&store)), [b]);

    // A held turn whose call the runner keeps in flight by key alone (a
    // stream mapper's continuation) survives a let-go.
    let (mut placed, mut store) = fresh();
    let a = started(&mut placed, &mut store, Some(m0));
    let b = started(&mut placed, &mut store, Some(m1));
    let running = placed.dispatch(a, &store);
    assert!(matches!(placed.dispatch(b, &store), Dispatch::Held));
    placed.forgotten(
        &store,
        &[
            InFlight {
                target: m0,
                source: "bump",
                args: &[],
                fetch: None,
                continuation: Some(a),
            },
            InFlight {
                target: m1,
                source: "bump",
                args: &[],
                fetch: None,
                continuation: None,
            },
        ],
    );
    let outcome = send(running).recv_timeout(Duration::from_secs(5)).unwrap();
    placed
        .parse_for(m0, &mut store, "bump", &[], outcome)
        .unwrap();
    assert_eq!(tokens(placed.release(&store)), [b]);

    // A kept reply delivered while a turn runs waits for it; once sent to
    // the owner it holds the Store until its envelope is applied.
    let (mut placed, mut store) = fresh();
    let a = started(&mut placed, &mut store, Some(m0));
    let b = started(&mut placed, &mut store, Some(m1));
    let running = placed.dispatch(a, &store);
    placed.kept.insert(17, Some(9));
    let delivery = placed
        .module_delivery(&mut store, 17, Dispatch::again_outcome())
        .unwrap()
        .unwrap()
        .continuation
        .unwrap();
    assert!(matches!(placed.dispatch(delivery, &store), Dispatch::Held));
    assert!(
        matches!(placed.dispatch(b, &store), Dispatch::Held),
        "b waits behind the delivery"
    );
    let outcome = send(running).recv_timeout(Duration::from_secs(5)).unwrap();
    placed
        .parse_for(m0, &mut store, "bump", &[], outcome)
        .unwrap();
    assert!(
        tokens(placed.release(&store)).is_empty(),
        "the delivery goes to the owner, b waits"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let reply = loop {
        let mut ready = placed.release(&store);
        if let Some(i) = ready.iter().position(|(t, _)| *t == delivery) {
            let (_, Dispatch::Run(Work::Now(reply))) = ready.remove(i) else {
                panic!("the delivery's envelope")
            };
            break reply;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the delivery never came back"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(placed
        .module_delivery(&mut store, 17, reply())
        .unwrap()
        .is_none());
    assert_eq!(tokens(placed.release(&store)), [b]);
}
