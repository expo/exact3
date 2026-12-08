//! A kept reply's delivery through `Storage` (LLP 1146 D2).

use super::*;

/// A child whose answers wait on its continuation 40 and whose kept reply's
/// delivery waits on its continuation 1; it records what it dispatches.
struct Delivering(std::rc::Rc<std::cell::RefCell<Vec<u64>>>);

impl DataSource for Delivering {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::Unit)
    }
    fn answer(&mut self, _: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
        Ok(Answer::Later(Request::continuation(40)))
    }
    fn module_delivery(
        &mut self,
        _: &mut Store,
        _: u64,
        _: Outcome,
    ) -> Result<Option<Request>, DataError> {
        Ok(Some(Request::continuation(1)))
    }
    fn host_continuation(&self, token: u64) -> bool {
        token == 1
    }
    fn dispatch(&mut self, token: u64, _: &Store) -> exact_runner::Dispatch {
        self.0.borrow_mut().push(token);
        exact_runner::Dispatch::Host(token)
    }
}

/// LLP 1146 D2: a kept reply's delivery continuation goes out under one of
/// `Storage`'s tokens, which names the child's on every call, and a commit
/// that lets requests go does not let it go: the runner holds it as module
/// work, not in flight.
#[test]
fn a_kept_replys_delivery_dispatches_the_childs_continuation() {
    let dispatched = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut host = Storage::new(Delivering(dispatched.clone()));
    host.activate().unwrap();
    let mut store = Store::default();
    let target = exact_runner::Target::Resource(0);
    // An answer in flight takes `Storage`'s first token for the child's 40.
    let Ok(Answer::Later(waiting)) = host.answer_for(target, &mut store, "wait", &[]) else {
        panic!("a continuation");
    };
    let waiting = waiting.continuation.expect("a continuation");
    let delivery = host
        .module_delivery(&mut store, 7, exact_runner::Dispatch::again_outcome())
        .unwrap()
        .expect("a request")
        .continuation
        .expect("a continuation");
    assert_ne!(
        delivery, waiting,
        "each continuation has a token of its own"
    );
    assert!(
        host.host_continuation(delivery),
        "the child's 1 is host work"
    );
    assert!(!host.host_continuation(waiting), "the child's 40 is not");
    host.forgotten(
        &store,
        &[exact_runner::InFlight {
            target,
            source: "wait",
            args: &[],
            fetch: None,
            continuation: Some(waiting),
        }],
    );
    assert!(matches!(
        host.dispatch(delivery, &store),
        exact_runner::Dispatch::Host(1)
    ));
    assert!(matches!(
        host.dispatch(waiting, &store),
        exact_runner::Dispatch::Host(40)
    ));
    assert_eq!(dispatched.borrow().as_slice(), [1, 40]);
}

/// A worker child in one ordered set with its partner (they keep the same
/// name). A kept reply's delivery holds its Store, as a worker's does,
/// from the turn that yields its continuation until the delivery's next
/// outcome lands or that continuation is discarded; any other turn of its
/// own waits until then.
struct Holding {
    discarded: std::rc::Rc<std::cell::RefCell<Vec<u64>>>,
    ran: std::rc::Rc<std::cell::RefCell<Vec<u64>>>,
    identity: exact_runner::ModuleIdentity,
    reserved: Option<u64>,
    next: u64,
}

impl Holding {
    fn new() -> Self {
        Self {
            discarded: Default::default(),
            ran: Default::default(),
            identity: exact_runner::ModuleIdentity::default(),
            reserved: None,
            next: 100,
        }
    }
}

impl DataSource for Holding {
    fn grants(&self) -> &str {
        "secret.keep shared"
    }
    fn placement(&self) -> Placement {
        Placement::Worker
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
    fn module_delivery(
        &mut self,
        _: &mut Store,
        _: u64,
        _: Outcome,
    ) -> Result<Option<Request>, DataError> {
        self.next += 1;
        self.reserved = Some(self.next);
        Ok(Some(Request::continuation(self.next)))
    }
    fn dispatch(&mut self, child: u64, _: &Store) -> Dispatch {
        if self.reserved.is_some_and(|r| r != child) {
            return Dispatch::Held;
        }
        self.ran.borrow_mut().push(child);
        Dispatch::Run(exact_runner::Work::Now(Box::new(Dispatch::again_outcome)))
    }
    fn module_identity(&self, _: &str) -> Option<exact_runner::ModuleIdentity> {
        Some(self.identity.clone())
    }
    fn discard(&mut self, child: u64) {
        self.discarded.borrow_mut().push(child);
        if self.reserved == Some(child) {
            self.reserved = None;
        }
    }
}

fn run(dispatch: Dispatch) -> Outcome {
    match dispatch {
        Dispatch::Run(exact_runner::Work::Now(work)) => work(),
        _ => panic!("a turn to run"),
    }
}

/// A routed delivery turn `Storage` dispatched, discarded before its
/// outcome lands: the token still reaches the composer, which ends the
/// delivery and tells the child, so the child lets its Store go and its
/// next turn runs. A second dispatch of the turn is missing, and runs
/// nothing.
#[test]
fn a_delivery_turn_discarded_after_dispatch_releases_the_childs_store() {
    let javascript = Holding::new();
    let (discarded, ran) = (javascript.discarded.clone(), javascript.ran.clone());
    let mixed = exact_data::Mixed::new(javascript, Holding::new(), &["feed"], &["rust"]).unwrap();
    let mut host = Storage::new(mixed);
    host.activate().unwrap();
    let mut store = Store::new(host.grants(), []);
    let first = host
        .module_delivery(&mut store, 7, Dispatch::again_outcome())
        .unwrap()
        .expect("a delivery takes a turn")
        .continuation
        .unwrap();
    let outcome = run(host.dispatch(first, &store));
    let next = host
        .module_delivery(&mut store, 7, outcome)
        .unwrap()
        .expect("the child continues")
        .continuation
        .unwrap();
    run(host.dispatch(next, &store));
    assert!(
        matches!(host.dispatch(next, &store), Dispatch::Missing),
        "a turn runs once"
    );
    assert_eq!(ran.borrow().as_slice(), [101], "the child ran it once");
    host.discard(next);
    assert_eq!(discarded.borrow().as_slice(), [101], "the child hears it");
    let target = exact_runner::Target::Resource(0);
    let Ok(Answer::Later(request)) = host.answer_for(target, &mut store, "feed", &[]) else {
        panic!("an ordered call");
    };
    let dispatch = host.dispatch(request.continuation.unwrap(), &store);
    assert!(
        matches!(dispatch, Dispatch::Run(_)),
        "the child's own turn runs: it holds no delivery"
    );
    assert_eq!(
        host.parse_for(target, &mut store, "feed", &[], run(dispatch))
            .unwrap(),
        Answer::Now(Value::str("done"))
    );
}

/// Retiring a module generation after `Storage` has dispatched a delivery
/// continuation drops the outer token mapping so it does not leak for the
/// remainder of the session.
#[test]
fn retiring_a_module_generation_drops_dispatched_delivery_tokens() {
    let javascript = Holding::new();
    let identity = javascript.identity.clone();
    let mixed = exact_data::Mixed::new(javascript, Holding::new(), &["feed"], &["rust"]).unwrap();
    let mut host = Storage::new(mixed);
    host.activate().unwrap();
    let mut store = Store::new(host.grants(), []);
    let first = host
        .module_delivery(&mut store, 7, Dispatch::again_outcome())
        .unwrap()
        .expect("a delivery takes a turn")
        .continuation
        .unwrap();
    let outcome = run(host.dispatch(first, &store));
    let next = host
        .module_delivery(&mut store, 7, outcome)
        .unwrap()
        .expect("the child continues")
        .continuation
        .unwrap();
    run(host.dispatch(next, &store));
    assert!(
        host.pending.contains_key(&next),
        "dispatched delivery token stays mapped before retirement"
    );
    identity.retire("generation retired".into());
    let _ = host.take_aborted();
    assert!(
        !host.pending.contains_key(&next),
        "retiring the generation drops the dispatched delivery token"
    );
    assert!(
        host.pending.is_empty(),
        "no delivery mapping survives generation retirement"
    );
}

/// If the child retires its module generation while `module_delivery` is
/// running and still returns a continuation with `module: None`, `Storage`
/// captured the pre-call generation and `take_aborted()` drops the mapping.
#[test]
fn retiring_during_module_delivery_drops_the_returned_token_on_take_aborted() {
    struct RetiringInDelivery(exact_runner::ModuleIdentity);
    impl DataSource for RetiringInDelivery {
        fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
            Ok(Value::Unit)
        }
        fn module_identity(&self, _: &str) -> Option<exact_runner::ModuleIdentity> {
            Some(self.0.clone())
        }
        fn module_delivery(
            &mut self,
            _: &mut Store,
            _: u64,
            _: Outcome,
        ) -> Result<Option<Request>, DataError> {
            self.0.retire("retired mid-delivery".into());
            Ok(Some(Request::continuation(55)))
        }
    }
    let identity = exact_runner::ModuleIdentity::default();
    let mut host = Storage::new(RetiringInDelivery(identity));
    host.activate().unwrap();
    let mut store = Store::default();
    let token = host
        .module_delivery(&mut store, 9, Dispatch::again_outcome())
        .unwrap()
        .expect("returned a continuation")
        .continuation
        .unwrap();
    assert!(host.pending.contains_key(&token));
    let _ = host.take_aborted();
    assert!(
        host.pending.is_empty(),
        "mid-delivery retirement drops the outer mapping on take_aborted"
    );
}
