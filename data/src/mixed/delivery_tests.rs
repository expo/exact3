//! A kept reply's delivery in an ordered set: it reserves the set from
//! its first module turn until its last outcome is delivered.
use super::*;

/// What a delivering child's `module_delivery` yields next.
#[derive(Clone, Copy)]
enum Yield {
    /// The delivery is over.
    Done,
    /// A local continuation the child holds.
    Continue,
    /// A fetch that names the child's continuation: not a local one, so
    /// a route error.
    Fetch,
    /// No continuation at all: a route error.
    Bare,
    /// A surface request with no URL that names the child's continuation:
    /// not a local one, so a route error.
    Surface,
    /// A local continuation on a long poll, which no envelope carries.
    LongPoll,
    /// The child refuses the outcome.
    Fail,
}

/// A worker child that keeps `shared` and delivers kept replies as scripted.
struct Deliverer {
    identity: exact_data_seam::ModuleIdentity,
    next: u64,
    yields: VecDeque<Yield>,
    /// Continuations the child no longer holds: their dispatch is missing.
    gone: HashSet<u64>,
    /// Held continuations `release` hands back.
    held: Vec<u64>,
    /// Held continuations the next `release` hands back still held.
    rehold: HashSet<u64>,
    /// Each continuation runs once: a second dispatch of it is missing.
    once: bool,
    discarded: Vec<u64>,
    /// How many times `module_delivery` ran.
    delivered: usize,
    /// The continuations it ran, in order.
    ran: Vec<u64>,
    /// The delivery continuation it holds its Store for, as a worker's
    /// ordered set does: any other turn waits until the delivery's outcome
    /// lands or that continuation is discarded.
    reserved: Option<u64>,
    placement: Placement,
}

impl Deliverer {
    fn new(yields: &[Yield]) -> Self {
        Self {
            identity: Default::default(),
            next: 100,
            yields: yields.iter().copied().collect(),
            gone: HashSet::new(),
            held: Vec::new(),
            rehold: HashSet::new(),
            once: false,
            discarded: Vec::new(),
            delivered: 0,
            ran: Vec::new(),
            reserved: None,
            placement: Placement::Worker,
        }
    }
}

impl DataSource for Deliverer {
    fn grants(&self) -> &str {
        "secret.keep shared"
    }
    fn placement(&self) -> Placement {
        self.placement
    }
    fn module_identity(&self, _: &str) -> Option<exact_data_seam::ModuleIdentity> {
        Some(self.identity.clone())
    }
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::Unit)
    }
    fn answer(&mut self, _: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
        self.next += 1;
        Ok(Answer::Later(Request::continuation(self.next)))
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
    fn dispatch(&mut self, child: u64, _: &Store) -> Dispatch {
        if self.gone.contains(&child) {
            return Dispatch::Missing;
        }
        if self.held.contains(&child) || self.reserved.is_some_and(|r| r != child) {
            return Dispatch::Held;
        }
        self.ran.push(child);
        if self.once {
            self.gone.insert(child);
        }
        Dispatch::Run(Work::Now(Box::new(Dispatch::again_outcome)))
    }
    fn release(&mut self, _: &Store) -> Vec<(u64, Dispatch)> {
        let released = std::mem::take(&mut self.held);
        released
            .into_iter()
            .map(|child| {
                let dispatch = if self.rehold.remove(&child) {
                    self.held.push(child);
                    Dispatch::Held
                } else if self.gone.contains(&child) {
                    Dispatch::Missing
                } else {
                    Dispatch::Run(Work::Now(Box::new(Dispatch::again_outcome)))
                };
                (child, dispatch)
            })
            .collect()
    }
    fn module_delivery(
        &mut self,
        _: &mut Store,
        _: u64,
        _: Outcome,
    ) -> Result<Option<Request>, DataError> {
        self.delivered += 1;
        self.reserved = None;
        match self.yields.pop_front().unwrap_or(Yield::Done) {
            Yield::Done => Ok(None),
            Yield::Continue => {
                self.next += 1;
                self.reserved = Some(self.next);
                Ok(Some(Request::continuation(self.next)))
            }
            Yield::LongPoll => {
                self.next += 1;
                self.reserved = Some(self.next);
                Ok(Some(
                    Request::continuation(self.next).long_poll("since", "seq"),
                ))
            }
            Yield::Fail => Err(unavailable("the child refuses the outcome")),
            Yield::Fetch => {
                self.next += 1;
                let mut request = Request::get("https://test.invalid/");
                request.continuation = Some(self.next);
                Ok(Some(request))
            }
            Yield::Bare => Ok(Some(Request::get("https://test.invalid/"))),
            Yield::Surface => {
                self.next += 1;
                let mut request = Request::capture_surface("canvas");
                request.continuation = Some(self.next);
                Ok(Some(request))
            }
        }
    }
    fn discard(&mut self, child: u64) {
        self.discarded.push(child);
        if self.reserved == Some(child) {
            self.reserved = None;
        }
    }
}

type Delivering = Mixed<Deliverer, Deliverer>;

const KEPT: u64 = 7;
/// The JavaScript child's continuation in its first delivery turn.
const CHILD: u64 = 101;
const FEED: Target = Target::Resource(0);

/// One set, both children in it: they keep the same name.
fn delivering(yields: &[Yield]) -> (Delivering, Store) {
    let mixed = Mixed::new(
        Deliverer::new(yields),
        Deliverer::new(&[]),
        &["feed"],
        &["rust"],
    )
    .unwrap();
    assert_eq!(mixed.set_of, [Some(0), Some(0)], "one ordered set");
    let store = Store::new(mixed.grants(), []);
    (mixed, store)
}

fn run(dispatch: Dispatch) -> Outcome {
    match dispatch {
        Dispatch::Run(Work::Now(work)) => work(),
        _ => panic!("a turn to run"),
    }
}

/// The kept reply is handed over and its first module turn starts: the
/// set is reserved for it until its last outcome is delivered.
fn start(mixed: &mut Delivering, store: &mut Store) -> Outcome {
    let request = mixed
        .module_delivery(store, KEPT, Dispatch::again_outcome())
        .unwrap()
        .expect("a delivery takes a turn");
    run(mixed.dispatch(request.continuation.unwrap(), store))
}

/// A turn of the set's Rust member, asked while the set may be reserved.
fn ask(mixed: &mut Delivering, store: &mut Store) -> (u64, Dispatch) {
    let token = match mixed.answer_for(FEED, store, "rust", &[]).unwrap() {
        Answer::Later(request) => request.continuation.unwrap(),
        Answer::Now(_) => panic!("an ordered call"),
    };
    (token, mixed.dispatch(token, store))
}

/// No delivery is in flight and nothing of one is left.
fn settled(mixed: &Delivering) {
    assert!(mixed.sets.iter().all(|set| set.running.is_none()));
    assert!(mixed.deliveries.is_empty());
    assert!(mixed.delivery_children.is_empty());
    assert!(mixed.delivery_waiters.is_empty());
    assert!(mixed.delivery_phases.is_empty());
    assert!(mixed.delivery_routes.is_empty());
    assert!(mixed.sets.iter().all(|set| set.held.is_empty()));
    assert!(mixed.stages.is_empty());
    assert!(mixed.recorded.is_empty());
    assert!(mixed.continuations.is_empty());
}

/// A turn of the set's JavaScript member, the delivering child: it runs at
/// once (the child holds no delivery), ends, and leaves nothing.
fn javascript_runs(mixed: &mut Delivering, store: &mut Store) {
    let token = match mixed.answer_for(FEED, store, "feed", &[]).unwrap() {
        Answer::Later(request) => request.continuation.unwrap(),
        Answer::Now(_) => panic!("an ordered call"),
    };
    let dispatch = mixed.dispatch(token, store);
    assert!(
        matches!(dispatch, Dispatch::Run(_)),
        "the child's own turn runs: it holds no delivery"
    );
    assert_eq!(
        mixed
            .parse_for(FEED, store, "feed", &[], run(dispatch))
            .unwrap(),
        Answer::Now(Value::str("done"))
    );
    settled(mixed);
}

/// The turns each stage names, in order.
fn staged(mixed: &Delivering) -> Vec<u64> {
    mixed
        .stages
        .values()
        .flatten()
        .map(|stage| match stage {
            Stage::Turn(token) => *token,
            Stage::Yielded(_) => panic!("a turn's stage"),
        })
        .collect()
}

/// The turn held behind the delivery runs once it is free, and ends.
fn drains(mixed: &mut Delivering, store: &mut Store, held: u64) {
    let released = mixed.release(store);
    finishes(mixed, store, held, released);
}

/// `released` is the held turn alone, which runs and ends, and the set
/// then takes the next turn at once.
fn finishes(
    mixed: &mut Delivering,
    store: &mut Store,
    held: u64,
    mut released: Vec<(u64, Dispatch)>,
) {
    assert_eq!(released.len(), 1, "the held turn is released");
    let (token, dispatch) = released.remove(0);
    assert_eq!(token, held);
    let outcome = run(dispatch);
    assert_eq!(
        mixed.parse_for(FEED, store, "rust", &[], outcome).unwrap(),
        Answer::Now(Value::str("done"))
    );
    settled(mixed);
    let (_, dispatch) = ask(mixed, store);
    assert!(
        matches!(dispatch, Dispatch::Run(_)),
        "the set takes the next turn at once"
    );
}

#[test]
fn an_active_delivery_holds_an_overlapping_turn_until_it_settles() {
    let (mut mixed, mut store) = delivering(&[Yield::Continue, Yield::Done]);
    let outcome = start(&mut mixed, &mut store);
    assert!(matches!(
        mixed.sets[0].running,
        Some(Running::Delivery { kept: KEPT })
    ));
    let (held, dispatch) = ask(&mut mixed, &mut store);
    assert!(matches!(dispatch, Dispatch::Held), "one turn at a time");
    let next = mixed
        .module_delivery(&mut store, KEPT, outcome)
        .unwrap()
        .expect("the child continues");
    assert!(mixed.release(&store).is_empty(), "still delivering");
    let outcome = run(mixed.dispatch(next.continuation.unwrap(), &store));
    assert!(mixed.release(&store).is_empty(), "still delivering");
    assert!(mixed
        .module_delivery(&mut store, KEPT, outcome)
        .unwrap()
        .is_none());
    drains(&mut mixed, &mut store, held);
}

#[test]
fn a_delivery_waits_for_a_running_turn_and_then_takes_the_set() {
    let (mut mixed, mut store) = delivering(&[Yield::Done]);
    let (turn, dispatch) = ask(&mut mixed, &mut store);
    let request = mixed
        .module_delivery(&mut store, KEPT, Dispatch::again_outcome())
        .unwrap()
        .unwrap();
    let delivery = request.continuation.unwrap();
    assert!(matches!(mixed.dispatch(delivery, &store), Dispatch::Held));
    mixed
        .parse_for(FEED, &mut store, "rust", &[], run(dispatch))
        .unwrap();
    let mut released = mixed.release(&store);
    assert_eq!(released.len(), 1);
    let (token, dispatch) = released.remove(0);
    assert_eq!(token, delivery);
    assert!(matches!(
        mixed.sets[0].running,
        Some(Running::Delivery { kept: KEPT })
    ));
    let (held, again) = ask(&mut mixed, &mut store);
    assert!(matches!(again, Dispatch::Held) && held != turn);
    assert!(mixed
        .module_delivery(&mut store, KEPT, run(dispatch))
        .unwrap()
        .is_none());
    drains(&mut mixed, &mut store, held);
}

/// A reply of a turn let go, arriving while a delivery holds the set, ends
/// nothing and takes no queued turn's place: once the delivery settles,
/// each queued turn runs in order and nothing of any of them is left.
#[test]
fn a_stale_turn_reply_does_not_end_a_delivery() {
    let (mut mixed, mut store) = delivering(&[Yield::Done]);
    let (_, stale) = ask(&mut mixed, &mut store);
    // The turn's request is let go: the set is free, and the delivery takes it.
    mixed.forgotten(&store, &[]);
    let outcome = start(&mut mixed, &mut store);
    let (held, dispatch) = ask(&mut mixed, &mut store);
    assert!(matches!(dispatch, Dispatch::Held));
    let stale = mixed.parse_for(FEED, &mut store, "rust", &[], run(stale));
    assert!(stale.is_err(), "a stale reply answers nothing");
    assert_eq!(staged(&mixed), [held], "the queued turn keeps its stage");
    assert!(
        matches!(
            mixed.sets[0].running,
            Some(Running::Delivery { kept: KEPT })
        ),
        "the delivery still holds the set"
    );
    let (overlapping, dispatch) = ask(&mut mixed, &mut store);
    assert!(matches!(dispatch, Dispatch::Held), "one turn at a time");
    assert!(mixed
        .module_delivery(&mut store, KEPT, outcome)
        .unwrap()
        .is_none());
    for queued in [held, overlapping] {
        let mut released = mixed.release(&store);
        assert_eq!(released.len(), 1, "one turn at a time");
        let (token, dispatch) = released.remove(0);
        assert_eq!(token, queued, "in order");
        assert_eq!(
            mixed
                .parse_for(FEED, &mut store, "rust", &[], run(dispatch))
                .unwrap(),
            Answer::Now(Value::str("done"))
        );
    }
    assert!(mixed.release(&store).is_empty());
    settled(&mixed);
}

#[test]
fn retirement_during_a_delivery_frees_its_set() {
    for continued in [false, true] {
        let (mut mixed, mut store) = delivering(&[Yield::Continue]);
        let outcome = start(&mut mixed, &mut store);
        if continued {
            mixed
                .module_delivery(&mut store, KEPT, outcome)
                .unwrap()
                .unwrap();
        }
        let (held, dispatch) = ask(&mut mixed, &mut store);
        assert!(matches!(dispatch, Dispatch::Held));
        mixed.javascript.identity.retire("heap exhausted".into());
        mixed.take_aborted();
        drains(&mut mixed, &mut store, held);
    }
}

#[test]
fn retirement_before_a_delivery_starts_leaves_nothing_of_it() {
    let (mut mixed, mut store) = delivering(&[]);
    let (_, dispatch) = ask(&mut mixed, &mut store);
    let request = mixed
        .module_delivery(&mut store, KEPT, Dispatch::again_outcome())
        .unwrap()
        .unwrap();
    let delivery = request.continuation.unwrap();
    assert!(matches!(mixed.dispatch(delivery, &store), Dispatch::Held));
    mixed.javascript.identity.retire("heap exhausted".into());
    mixed.take_aborted();
    mixed
        .parse_for(FEED, &mut store, "rust", &[], run(dispatch))
        .unwrap();
    assert!(mixed.release(&store).is_empty());
    assert!(matches!(
        mixed.dispatch(delivery, &store),
        Dispatch::Missing
    ));
    settled(&mixed);
}

#[test]
fn a_discarded_delivery_frees_its_set() {
    // Discarded while it waits for the set, and once its child continues.
    let (mut mixed, mut store) = delivering(&[]);
    let (_, dispatch) = ask(&mut mixed, &mut store);
    let request = mixed
        .module_delivery(&mut store, KEPT, Dispatch::again_outcome())
        .unwrap()
        .unwrap();
    let delivery = request.continuation.unwrap();
    assert!(matches!(mixed.dispatch(delivery, &store), Dispatch::Held));
    mixed.discard(delivery);
    mixed
        .parse_for(FEED, &mut store, "rust", &[], run(dispatch))
        .unwrap();
    assert!(mixed.release(&store).is_empty(), "nothing waits");
    settled(&mixed);
    assert!(mixed.javascript.discarded.is_empty(), "no child turn began");

    let (mut mixed, mut store) = delivering(&[Yield::Continue]);
    let outcome = start(&mut mixed, &mut store);
    let next = mixed
        .module_delivery(&mut store, KEPT, outcome)
        .unwrap()
        .unwrap();
    let (held, dispatch) = ask(&mut mixed, &mut store);
    assert!(matches!(dispatch, Dispatch::Held));
    mixed.discard(next.continuation.unwrap());
    assert_eq!(mixed.javascript.discarded, [CHILD], "the child hears it");
    drains(&mut mixed, &mut store, held);
}

#[test]
fn a_delivery_route_error_frees_its_set() {
    for (yielded, discarded) in [(Yield::Fetch, &[CHILD][..]), (Yield::Bare, &[][..])] {
        let (mut mixed, mut store) = delivering(&[yielded]);
        let outcome = start(&mut mixed, &mut store);
        let (held, dispatch) = ask(&mut mixed, &mut store);
        assert!(matches!(dispatch, Dispatch::Held));
        let refused = mixed.module_delivery(&mut store, KEPT, outcome);
        assert!(refused
            .unwrap_err()
            .to_string()
            .contains("must yield a local continuation"));
        assert_eq!(
            mixed.javascript.discarded, discarded,
            "the child lets it go"
        );
        drains(&mut mixed, &mut store, held);
    }
}

/// A child continuation gone missing, at dispatch or at release: the host
/// refuses its turn, and that failure is the delivery's next outcome. The
/// set stays reserved until it lands, the child hears it as its own
/// delivery's (no second one starts), and the held turn then runs.
#[test]
fn a_missing_child_continuation_ends_its_delivery() {
    for released in [false, true] {
        let (mut mixed, mut store) = delivering(&[Yield::Continue]);
        let outcome = start(&mut mixed, &mut store);
        let next = mixed
            .module_delivery(&mut store, KEPT, outcome)
            .unwrap()
            .unwrap();
        let (held, dispatch) = ask(&mut mixed, &mut store);
        assert!(matches!(dispatch, Dispatch::Held));
        let next = next.continuation.unwrap();
        if released {
            // The child held it, then let it go missing.
            mixed.javascript.held.push(CHILD);
            assert!(matches!(mixed.dispatch(next, &store), Dispatch::Held));
            mixed.javascript.gone.insert(CHILD);
            let released = mixed.release(&store);
            assert_eq!(released.len(), 1, "the route alone: the set is reserved");
            assert_eq!(released[0].0, next);
            assert!(matches!(released[0].1, Dispatch::Missing), "it is gone");
        } else {
            mixed.javascript.gone.insert(CHILD);
            assert!(matches!(mixed.dispatch(next, &store), Dispatch::Missing));
        }
        assert!(
            matches!(
                mixed.sets[0].running,
                Some(Running::Delivery { kept: KEPT })
            ),
            "reserved until the refusal lands"
        );
        assert!(mixed.delivery_routes.is_empty(), "the route is gone");
        assert!(mixed.release(&store).is_empty(), "the held turn waits");
        let refused = Outcome::Failed {
            kind: exact_data_seam::FailureKind::Unsupported,
            message: "missing or consumed browser continuation".into(),
        };
        assert!(
            mixed
                .module_delivery(&mut store, KEPT, refused)
                .unwrap()
                .is_none(),
            "the refusal ends the delivery, and starts no second one"
        );
        assert_eq!(mixed.javascript.delivered, 2, "the child heard it");
        drains(&mut mixed, &mut store, held);
    }
}

/// A delivery's turn the runner lets go after it ran, first or routed: its
/// token still ends the delivery, and the set is free.
#[test]
fn a_delivery_turn_discarded_after_it_ran_frees_its_set() {
    let (mut mixed, mut store) = delivering(&[Yield::Continue]);
    let first = mixed
        .module_delivery(&mut store, KEPT, Dispatch::again_outcome())
        .unwrap()
        .unwrap()
        .continuation
        .unwrap();
    run(mixed.dispatch(first, &store));
    assert!(
        matches!(mixed.dispatch(first, &store), Dispatch::Missing),
        "a turn runs once"
    );
    let (held, dispatch) = ask(&mut mixed, &mut store);
    assert!(matches!(dispatch, Dispatch::Held));
    mixed.discard(first);
    assert_eq!(mixed.javascript.discarded, [CHILD], "the child lets it go");
    drains(&mut mixed, &mut store, held);

    let (mut mixed, mut store) = delivering(&[Yield::Continue]);
    let outcome = start(&mut mixed, &mut store);
    let next = mixed
        .module_delivery(&mut store, KEPT, outcome)
        .unwrap()
        .unwrap()
        .continuation
        .unwrap();
    run(mixed.dispatch(next, &store));
    let (held, dispatch) = ask(&mut mixed, &mut store);
    assert!(matches!(dispatch, Dispatch::Held));
    mixed.discard(next);
    assert_eq!(
        mixed.javascript.discarded,
        [CHILD],
        "the child ran it, still holds its delivery, and lets it go"
    );
    drains(&mut mixed, &mut store, held);
}

/// A routed turn the child holds again at one release runs at a later one,
/// and its outcome continues the delivery.
#[test]
fn a_routed_turn_held_again_at_release_runs_at_a_later_one() {
    let (mut mixed, mut store) = delivering(&[Yield::Continue, Yield::Done]);
    let outcome = start(&mut mixed, &mut store);
    let next = mixed
        .module_delivery(&mut store, KEPT, outcome)
        .unwrap()
        .unwrap()
        .continuation
        .unwrap();
    let (held, dispatch) = ask(&mut mixed, &mut store);
    assert!(matches!(dispatch, Dispatch::Held));
    mixed.javascript.held.push(CHILD);
    mixed.javascript.rehold.insert(CHILD);
    assert!(matches!(mixed.dispatch(next, &store), Dispatch::Held));
    let released = mixed.release(&store);
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].0, next);
    assert!(matches!(released[0].1, Dispatch::Held), "held again");
    let mut released = mixed.release(&store);
    assert_eq!(released.len(), 1, "released under its own token");
    let (token, dispatch) = released.remove(0);
    assert_eq!(token, next);
    let outcome = run(dispatch);
    assert!(mixed
        .module_delivery(&mut store, KEPT, outcome)
        .unwrap()
        .is_none());
    assert_eq!(mixed.javascript.delivered, 2);
    drains(&mut mixed, &mut store, held);
}

/// A surface request with no URL that names the child's continuation is no
/// local continuation, in the first module turn (whose envelope carries no
/// surface) as in a later one: refused, the child lets it go, and the set
/// is free.
#[test]
fn a_surface_request_is_no_delivery_continuation() {
    for yields in [&[Yield::Surface][..], &[Yield::Continue, Yield::Surface]] {
        let (mut mixed, mut store) = delivering(yields);
        let mut outcome = start(&mut mixed, &mut store);
        let mut child = CHILD;
        if yields.len() == 2 {
            let next = mixed
                .module_delivery(&mut store, KEPT, outcome)
                .unwrap()
                .unwrap()
                .continuation
                .unwrap();
            outcome = run(mixed.dispatch(next, &store));
            child += 1;
        }
        let (held, dispatch) = ask(&mut mixed, &mut store);
        assert!(matches!(dispatch, Dispatch::Held));
        let refused = mixed.module_delivery(&mut store, KEPT, outcome);
        assert!(refused
            .unwrap_err()
            .to_string()
            .contains("must yield a local continuation"));
        assert_eq!(mixed.javascript.discarded, [child], "the child lets it go");
        drains(&mut mixed, &mut store, held);
    }
}

/// Neither child a worker: no ordered set, and each outcome of the
/// delivery goes straight to the JavaScript child.
fn unordered(yields: &[Yield]) -> (Delivering, Store) {
    let mut javascript = Deliverer::new(yields);
    javascript.placement = Placement::Main;
    let mut rust = Deliverer::new(&[]);
    rust.placement = Placement::Main;
    let mixed = Mixed::new(javascript, rust, &["feed"], &["rust"]).unwrap();
    assert_eq!(mixed.set_of, [None, None], "no ordered set");
    let store = Store::new(mixed.grants(), []);
    (mixed, store)
}

/// Unordered, each routed turn's route goes when its outcome lands, as the
/// child ends the delivery or refuses an outcome: only the outstanding
/// turn has one, and a settled turn's token, discarded late, ends nothing.
#[test]
fn an_unordered_delivery_lets_each_routed_turn_go_as_its_outcome_lands() {
    for last in [Yield::Done, Yield::Fail] {
        let yields = [Yield::Continue, Yield::Continue, Yield::Continue, last];
        let (mut mixed, mut store) = unordered(&yields);
        let mut outcome = Dispatch::again_outcome();
        let mut settled_turn = None;
        for _ in 0..3 {
            let token = mixed
                .module_delivery(&mut store, KEPT, outcome)
                .unwrap()
                .expect("the child continues")
                .continuation
                .unwrap();
            assert_eq!(
                mixed.delivery_routes.keys().copied().collect::<Vec<_>>(),
                [token],
                "only the outstanding turn has a route"
            );
            if let Some(settled_turn) = settled_turn {
                mixed.discard(settled_turn);
                assert!(mixed.delivery_routes.contains_key(&token));
                assert!(mixed.javascript.discarded.is_empty(), "nothing ends");
            }
            outcome = run(mixed.dispatch(token, &store));
            settled_turn = Some(token);
        }
        let ended = mixed.module_delivery(&mut store, KEPT, outcome);
        match last {
            Yield::Fail => assert!(ended.is_err(), "the child refuses it"),
            _ => assert!(ended.unwrap().is_none(), "the delivery is over"),
        }
        assert!(mixed.delivery_routes.is_empty(), "no route is left");
        mixed.discard(settled_turn.unwrap());
        assert!(mixed.javascript.discarded.is_empty(), "nothing ends");
        assert_eq!(mixed.javascript.delivered, 4);
        settled(&mixed);
    }
}

/// A routed turn dispatched a second time is missing, whether the child
/// would run its continuation again or call it missing: the child runs it
/// once, its route stays, and its outcome still continues the delivery.
#[test]
fn a_routed_turn_runs_once_and_keeps_its_route() {
    for once in [false, true] {
        let (mut mixed, mut store) = delivering(&[Yield::Continue, Yield::Done]);
        mixed.javascript.once = once;
        let outcome = start(&mut mixed, &mut store);
        let next = mixed
            .module_delivery(&mut store, KEPT, outcome)
            .unwrap()
            .unwrap()
            .continuation
            .unwrap();
        let outcome = run(mixed.dispatch(next, &store));
        assert!(
            matches!(mixed.dispatch(next, &store), Dispatch::Missing),
            "a turn runs once"
        );
        assert_eq!(mixed.javascript.ran, [CHILD], "the child ran it once");
        assert!(
            mixed
                .delivery_routes
                .get(&next)
                .is_some_and(|r| r.dispatched && r.child == CHILD && r.kept == KEPT),
            "its route stays"
        );
        assert!(matches!(
            mixed.sets[0].running,
            Some(Running::Delivery { kept: KEPT })
        ));
        assert!(mixed
            .module_delivery(&mut store, KEPT, outcome)
            .unwrap()
            .is_none());
        assert_eq!(mixed.javascript.delivered, 2, "its outcome continued it");
        assert!(mixed.javascript.discarded.is_empty());
        settled(&mixed);
        javascript_runs(&mut mixed, &mut store);
    }
}

/// A routed turn discarded after it ran, before its outcome lands: the
/// child still holds its delivery, hears the discard, and lets its Store
/// go, so its own next turn runs.
#[test]
fn a_routed_turn_discarded_after_it_ran_releases_the_childs_store() {
    let (mut mixed, mut store) = delivering(&[Yield::Continue]);
    let outcome = start(&mut mixed, &mut store);
    let next = mixed
        .module_delivery(&mut store, KEPT, outcome)
        .unwrap()
        .unwrap()
        .continuation
        .unwrap();
    run(mixed.dispatch(next, &store));
    assert_eq!(mixed.javascript.reserved, Some(CHILD));
    mixed.discard(next);
    assert_eq!(mixed.javascript.discarded, [CHILD], "the child hears it");
    settled(&mixed);
    javascript_runs(&mut mixed, &mut store);
}

/// A first turn's continuation travels in its envelope alone. Its token
/// discarded after it ran, before the envelope is routed, the delivery
/// lets the child's continuation go, and the child's own next turn runs.
#[test]
fn a_first_turn_discarded_before_routing_lets_the_childs_continuation_go() {
    let (mut mixed, mut store) = delivering(&[Yield::Continue]);
    let first = mixed
        .module_delivery(&mut store, KEPT, Dispatch::again_outcome())
        .unwrap()
        .unwrap()
        .continuation
        .unwrap();
    run(mixed.dispatch(first, &store));
    assert_eq!(mixed.javascript.reserved, Some(CHILD));
    mixed.discard(first);
    assert_eq!(mixed.javascript.discarded, [CHILD], "the child hears it");
    settled(&mixed);
    javascript_runs(&mut mixed, &mut store);
}

/// A first turn whose envelope refuses its continuation (a long poll, which
/// no envelope carries): the delivery ends, lets the child's continuation
/// go, once, and the child's own next turn runs.
#[test]
fn a_first_turn_s_refused_envelope_lets_the_childs_continuation_go() {
    let (mut mixed, mut store) = delivering(&[Yield::LongPoll]);
    let outcome = start(&mut mixed, &mut store);
    assert_eq!(mixed.javascript.reserved, Some(CHILD));
    let refused = mixed
        .module_delivery(&mut store, KEPT, outcome)
        .unwrap_err();
    assert!(
        format!("{refused:?}").contains("exactLongPoll"),
        "{refused:?}"
    );
    assert_eq!(mixed.javascript.discarded, [CHILD], "the child hears it");
    assert_eq!(mixed.javascript.delivered, 1, "no outcome reached it");
    settled(&mixed);
    javascript_runs(&mut mixed, &mut store);
}
