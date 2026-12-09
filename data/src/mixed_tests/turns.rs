use super::*;

struct PendingCall {
    ticket: u64,
    target: String,
    source: String,
    args: Vec<Value>,
    continuation: Option<u64>,
}

struct Driver<D> {
    data: D,
    store: Store,
    next_ticket: u64,
    pending: Vec<PendingCall>,
    outbox: Vec<PendingCall>,
    values: std::collections::BTreeMap<String, Value>,
}

impl<D: DataSource> Driver<D> {
    fn new(data: D) -> Self {
        let store = Store::new("secret.keep rust\nsecret.keep shared", []);
        Self {
            data,
            store,
            next_ticket: 1,
            pending: Vec::new(),
            outbox: Vec::new(),
            values: std::collections::BTreeMap::new(),
        }
    }

    fn target_id(&self, target: &str) -> exact_data_seam::Target {
        let index = match target {
            "first" => 0,
            "second" => 1,
            _ => 0,
        };
        exact_data_seam::Target::Resource(index)
    }

    fn ask(&mut self, target: &str, source: &str, args: Vec<Value>) {
        let tid = self.target_id(target);
        // Supersede any earlier in-flight request for this target (LLP 1016 D5).
        let mut old = Vec::new();
        self.pending.retain(|item| {
            if item.target == target {
                if let Some(tok) = item.continuation {
                    old.push(tok);
                }
                false
            } else {
                true
            }
        });
        for tok in old {
            self.data.discard(tok);
        }
        match self
            .data
            .answer_for(tid, &mut self.store, source, &args)
            .unwrap()
        {
            Answer::Now(v) => {
                self.values.insert(target.to_string(), v);
            }
            Answer::Later(req) => {
                let ticket = self.next_ticket;
                self.next_ticket += 1;
                let entry = PendingCall {
                    ticket,
                    target: target.to_string(),
                    source: source.to_string(),
                    args,
                    continuation: req.continuation,
                };
                self.outbox.push(PendingCall {
                    ticket: entry.ticket,
                    target: entry.target.clone(),
                    source: entry.source.clone(),
                    args: entry.args.clone(),
                    continuation: entry.continuation,
                });
                self.pending.push(entry);
            }
        }
    }

    fn take_requests(&mut self) -> Vec<PendingCall> {
        std::mem::take(&mut self.outbox)
    }

    fn dispatch_work(&mut self, token: u64) -> Dispatch {
        self.data.dispatch(token, &self.store)
    }

    fn release_work(&mut self) -> Vec<(u64, Dispatch)> {
        self.data.release(&self.store)
    }

    fn fulfill(&mut self, ticket: u64, outcome: Outcome) -> Result<Option<()>, DataError> {
        let Some(pos) = self.pending.iter().position(|p| p.ticket == ticket) else {
            return Ok(None);
        };
        let item = self.pending.remove(pos);
        let tid = self.target_id(&item.target);
        match self
            .data
            .parse_for(tid, &mut self.store, &item.source, &item.args, outcome)?
        {
            Answer::Now(v) => {
                self.values.insert(item.target, v);
            }
            Answer::Later(req) => {
                let next = self.next_ticket;
                self.next_ticket += 1;
                let entry = PendingCall {
                    ticket: next,
                    target: item.target,
                    source: item.source,
                    args: item.args,
                    continuation: req.continuation,
                };
                self.outbox.push(PendingCall {
                    ticket: entry.ticket,
                    target: entry.target.clone(),
                    source: entry.source.clone(),
                    args: entry.args.clone(),
                    continuation: entry.continuation,
                });
                self.pending.push(entry);
            }
        }
        Ok(Some(()))
    }

    fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    fn pending(&self) -> &[PendingCall] {
        &self.pending
    }

    fn data(&self) -> &D {
        &self.data
    }

    fn resource(&self, name: &str) -> String {
        self.values
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }
}

fn names(requests: &[PendingCall]) -> Vec<&str> {
    requests.iter().map(|q| q.target.as_str()).collect()
}

fn turn_token(request: &PendingCall) -> u64 {
    request.continuation.expect("a turn")
}

#[test]
fn two_targets_asking_a_placed_source_with_equal_arguments_keep_their_own_turns() {
    let mut placed = Placed::new(
        Threaded {
            calls: Default::default(),
        },
        Placement::Worker,
    );
    placed.activate().unwrap();
    let mut r = Driver::new(placed);
    r.ask("first", "yield", vec![]);
    r.ask("second", "yield", vec![]);
    let asked = r.take_requests();
    assert_eq!(names(&asked), ["first", "second"]);
    let first = run(r.dispatch_work(turn_token(&asked[0])));
    assert!(matches!(
        r.dispatch_work(turn_token(&asked[1])),
        Dispatch::Held
    ));
    r.fulfill(asked[0].ticket, first).unwrap();
    let storage = r.take_requests();
    assert_eq!(names(&storage), ["first"]);
    let mut released = r.release_work();
    assert_eq!(released.len(), 1);
    let (token, dispatch) = released.remove(0);
    assert_eq!(token, turn_token(&asked[1]));
    let second = run(dispatch);
    r.fulfill(storage[0].ticket, Outcome::Storage(b"one".to_vec()))
        .expect("the first call's storage reply resumes the first call");
    let resumed = r.take_requests();
    assert_eq!(names(&resumed), ["first"]);
    r.fulfill(asked[1].ticket, second).unwrap();
    let storage = r.take_requests();
    assert_eq!(names(&storage), ["second"]);
    let outcome = run(r.dispatch_work(turn_token(&resumed[0])));
    r.fulfill(resumed[0].ticket, outcome).unwrap();
    r.fulfill(storage[0].ticket, Outcome::Storage(b"two".to_vec()))
        .unwrap();
    let resumed = r.take_requests();
    assert_eq!(names(&resumed), ["second"]);
    let outcome = run(r.dispatch_work(turn_token(&resumed[0])));
    r.fulfill(resumed[0].ticket, outcome).unwrap();
    assert_eq!(r.resource("first"), "one");
    assert_eq!(r.resource("second"), "two");
    assert!(!r.has_pending());
    assert_eq!(r.data().staged_keys(), 0);
}

#[test]
fn two_targets_asking_an_ordered_member_with_equal_arguments_keep_their_own_stages() {
    let mixed = Mixed::new(
        Proxy::new(Source::new("js")),
        Threaded {
            calls: Default::default(),
        },
        &["js"],
        &["yield"],
    )
    .unwrap();
    let mut r = Driver::new(mixed);
    r.ask("first", "yield", vec![]);
    r.ask("second", "yield", vec![]);
    let asked = r.take_requests();
    assert_eq!(names(&asked), ["first", "second"]);
    let first = run(r.dispatch_work(turn_token(&asked[0])));
    assert!(matches!(
        r.dispatch_work(turn_token(&asked[1])),
        Dispatch::Held
    ));
    r.fulfill(asked[0].ticket, first).unwrap();
    let storage = r.take_requests();
    assert_eq!(names(&storage), ["first"]);
    let (released, dispatch) = r.release_work().pop().expect("the second turn");
    assert_eq!(released, turn_token(&asked[1]));
    let second = run(dispatch);
    r.fulfill(storage[0].ticket, Outcome::Storage(b"one".to_vec()))
        .expect("the first call's storage reply resumes the first call");
    let resumed = r.take_requests();
    assert_eq!(names(&resumed), ["first"]);
    assert!(matches!(
        r.dispatch_work(turn_token(&resumed[0])),
        Dispatch::Held
    ));
    r.fulfill(asked[1].ticket, second).unwrap();
    let storage = r.take_requests();
    assert_eq!(names(&storage), ["second"]);
    let (released, dispatch) = r.release_work().pop().expect("the first resumes");
    assert_eq!(released, turn_token(&resumed[0]));
    r.fulfill(resumed[0].ticket, run(dispatch)).unwrap();
    r.fulfill(storage[0].ticket, Outcome::Storage(b"two".to_vec()))
        .unwrap();
    let resumed = r.take_requests();
    assert_eq!(names(&resumed), ["second"]);
    let outcome = run(r.dispatch_work(turn_token(&resumed[0])));
    r.fulfill(resumed[0].ticket, outcome).unwrap();
    assert_eq!(r.resource("first"), "one");
    assert_eq!(r.resource("second"), "two");
    assert!(!r.has_pending());
    assert_eq!(r.data().staged_keys(), 0);
}

#[test]
fn a_placed_source_lets_go_of_a_call_newer_arguments_replaced() {
    let mut placed = Placed::new(
        Threaded {
            calls: Default::default(),
        },
        Placement::Worker,
    );
    placed.activate().unwrap();
    let mut r = Driver::new(placed);
    r.ask("found", "yield", vec![Value::str("a")]);
    r.ask("found", "yield", vec![Value::str("ab")]);
    let asked = r.take_requests();
    assert_eq!(names(&asked), ["found", "found"]);
    assert_eq!(r.pending().len(), 1);
    assert_eq!(r.data().staged_keys(), 1, "only the newest call is staged");
    assert!(matches!(
        r.dispatch_work(turn_token(&asked[0])),
        Dispatch::Missing
    ));
    let outcome = run(r.dispatch_work(turn_token(&asked[1])));
    r.fulfill(asked[1].ticket, outcome).unwrap();
    let storage = r.take_requests();
    r.fulfill(storage[0].ticket, Outcome::Storage(b"ab".to_vec()))
        .unwrap();
    let resumed = r.take_requests();
    let outcome = run(r.dispatch_work(turn_token(&resumed[0])));
    r.fulfill(resumed[0].ticket, outcome).unwrap();
    assert_eq!(r.resource("found"), "ab");
    assert!(!r.has_pending());
    assert_eq!(r.data().staged_keys(), 0);
}

#[test]
fn a_mixed_set_lets_go_of_a_call_newer_arguments_replaced() {
    let mixed = Mixed::new(
        Proxy::new(Source::new("js")),
        Threaded {
            calls: Default::default(),
        },
        &["js"],
        &["yield"],
    )
    .unwrap();
    let mut r = Driver::new(mixed);
    r.ask("found", "yield", vec![Value::str("a")]);
    r.ask("found", "yield", vec![Value::str("ab")]);
    let asked = r.take_requests();
    assert_eq!(names(&asked), ["found", "found"]);
    assert_eq!(r.data().staged_keys(), 1, "only the newest call is staged");
    assert!(matches!(
        r.dispatch_work(turn_token(&asked[0])),
        Dispatch::Missing
    ));
    let outcome = run(r.dispatch_work(turn_token(&asked[1])));
    r.fulfill(asked[1].ticket, outcome).unwrap();
    let storage = r.take_requests();
    r.fulfill(storage[0].ticket, Outcome::Storage(b"ab".to_vec()))
        .unwrap();
    let resumed = r.take_requests();
    let outcome = run(r.dispatch_work(turn_token(&resumed[0])));
    r.fulfill(resumed[0].ticket, outcome).unwrap();
    assert_eq!(r.resource("found"), "ab");
    assert!(!r.has_pending());
    assert_eq!(r.data().staged_keys(), 0);
}

#[test]
fn a_forgotten_running_turn_frees_its_mixed_set() {
    let mixed = Mixed::new(
        Proxy::new(Source::new("js")),
        Threaded {
            calls: Default::default(),
        },
        &["js"],
        &["yield"],
    )
    .unwrap();
    let mut r = Driver::new(mixed);
    r.ask("found", "yield", vec![Value::str("a")]);
    let first = r.take_requests();
    let envelope = run(r.dispatch_work(turn_token(&first[0])));
    r.ask("found", "yield", vec![Value::str("ab")]);
    let second = r.take_requests();
    let dispatch = r.dispatch_work(turn_token(&second[0]));
    assert!(
        matches!(dispatch, Dispatch::Run(_)),
        "the set still waits for a turn whose reply is dropped"
    );
    assert!(r.fulfill(first[0].ticket, envelope).unwrap().is_none());
    r.fulfill(second[0].ticket, run(dispatch)).unwrap();
    let storage = r.take_requests();
    r.fulfill(storage[0].ticket, Outcome::Storage(b"ab".to_vec()))
        .unwrap();
    let resumed = r.take_requests();
    let outcome = run(r.dispatch_work(turn_token(&resumed[0])));
    r.fulfill(resumed[0].ticket, outcome).unwrap();
    assert_eq!(r.resource("found"), "ab");
    assert!(!r.has_pending());
    assert_eq!(r.data().staged_keys(), 0);
}

fn finish<D: DataSource>(r: &mut Driver<D>, asked: &PendingCall, turn: Outcome, stored: &[u8]) {
    r.fulfill(asked.ticket, turn)
        .expect("the turn's own envelope");
    let storage = r.take_requests();
    assert_eq!(names(&storage), ["found"]);
    r.fulfill(storage[0].ticket, Outcome::Storage(stored.to_vec()))
        .expect("the storage reply resumes the live call");
    let resumed = r.take_requests();
    assert_eq!(names(&resumed), ["found"]);
    let outcome = run(r.dispatch_work(turn_token(&resumed[0])));
    r.fulfill(resumed[0].ticket, outcome)
        .expect("the resumed turn's envelope");
}

#[test]
fn a_refresh_with_equal_arguments_frees_a_set_whose_turn_it_replaced() {
    let mixed = Mixed::new(
        Proxy::new(Source::new("js")),
        Threaded {
            calls: Default::default(),
        },
        &["js"],
        &["yield"],
    )
    .unwrap();
    let mut r = Driver::new(mixed);
    r.ask("found", "yield", vec![]);
    let first = r.take_requests();
    let envelope = run(r.dispatch_work(turn_token(&first[0])));
    r.ask("found", "yield", vec![]);
    let second = r.take_requests();
    let dispatch = r.dispatch_work(turn_token(&second[0]));
    assert!(
        matches!(dispatch, Dispatch::Run(_)),
        "the set still waits for the turn the refresh replaced"
    );
    assert!(r.fulfill(first[0].ticket, envelope).unwrap().is_none());
    finish(&mut r, &second[0], run(dispatch), b"again");
    assert_eq!(r.resource("found"), "again");
    assert!(!r.has_pending());
    assert_eq!(r.data().staged_keys(), 0);
}

#[test]
fn a_refresh_with_equal_arguments_replaces_a_placed_source_s_stage() {
    let mut placed = Placed::new(
        Threaded {
            calls: Default::default(),
        },
        Placement::Worker,
    );
    placed.activate().unwrap();
    let mut r = Driver::new(placed);
    r.ask("found", "yield", vec![]);
    let first = r.take_requests();
    let envelope = run(r.dispatch_work(turn_token(&first[0])));
    r.ask("found", "yield", vec![]);
    let second = r.take_requests();
    let turn = run(r.dispatch_work(turn_token(&second[0])));
    assert!(r.fulfill(first[0].ticket, envelope).unwrap().is_none());
    finish(&mut r, &second[0], turn, b"again");
    assert_eq!(r.resource("found"), "again");
    assert!(!r.has_pending());
    assert_eq!(r.data().staged_keys(), 0);
}

#[test]
fn a_refresh_with_equal_arguments_reaches_a_placed_member_of_a_set() {
    let mut placed = Placed::new(
        Threaded {
            calls: Default::default(),
        },
        Placement::Worker,
    );
    placed.activate().unwrap();
    let mixed = Mixed::new(placed, Source::new("rust"), &["yield"], &["rust"]).unwrap();
    let mut r = Driver::new(mixed);
    r.ask("found", "yield", vec![]);
    let first = r.take_requests();
    let envelope = run(r.dispatch_work(turn_token(&first[0])));
    r.ask("found", "yield", vec![]);
    let second = r.take_requests();
    let dispatch = r.dispatch_work(turn_token(&second[0]));
    assert!(
        matches!(dispatch, Dispatch::Run(_)),
        "the set still waits for the turn the refresh replaced"
    );
    assert!(r.fulfill(first[0].ticket, envelope).unwrap().is_none());
    finish(&mut r, &second[0], run(dispatch), b"again");
    assert_eq!(r.resource("found"), "again");
    assert!(!r.has_pending());
    assert_eq!(r.data().staged_keys(), 0);
}
