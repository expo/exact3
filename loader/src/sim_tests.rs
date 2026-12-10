//! Multi-seed deterministic fault simulation for `exact-loader` (`LLP 1247.001` D3).
use super::*;
use crate::core::GroupPhase;
use exact_engine_api::*;
use std::collections::{BTreeMap, BTreeSet};

struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }
}

#[derive(Default)]
struct SimEngine {
    next_ticket: u64,
    work: Vec<Work<CapabilityInfo>>,
    cancelled: Vec<Ticket>,
    live_tickets: BTreeSet<Ticket>,
    settled_tickets: BTreeSet<Ticket>,
    holds: bool,
}

impl SimEngine {
    fn issue(&mut self, method: &str, url: &str, forced: bool) -> Ticket {
        self.next_ticket += 1;
        let ticket = self.next_ticket;
        self.live_tickets.insert(ticket);
        self.work.push(Work {
            capability: CapabilityInfo {
                ticket,
                session: 1,
                generation: 1,
                owner: 1,
                kind: exact_model::Kind::OneShot,
            },
            target: "sim".into(),
            method: method.into(),
            url: url.into(),
            headers: vec![],
            body: if method == "GET" {
                vec![]
            } else {
                b"{}".to_vec()
            },
            forced,
            cacheable: method == "GET",
        });
        ticket
    }

    fn cancel(&mut self, ticket: Ticket) {
        if self.live_tickets.remove(&ticket) {
            self.cancelled.push(ticket);
            self.settled_tickets.insert(ticket);
        }
    }
}

impl Engine for SimEngine {
    type Capability = CapabilityInfo;
    fn info(c: &CapabilityInfo) -> CapabilityInfo {
        c.clone()
    }
    fn post(&mut self, _: Event) -> Verdict {
        Verdict::Queued
    }
    fn run(&mut self) -> Verdict {
        Verdict::Idle
    }
    fn sync(&mut self, _: Question) -> Result<Answered, Verdict> {
        Err(Verdict::Ended)
    }
    fn resize(&mut self, _: Viewport) -> Verdict {
        Verdict::Accepted
    }
    fn refuse(&mut self, _: Acknowledgement) -> Verdict {
        Verdict::Accepted
    }
    fn acknowledge(&mut self, _: Acknowledgement) -> Verdict {
        Verdict::Accepted
    }
    fn completions_held(&self) -> bool {
        self.holds
    }
    fn deliver(&mut self, c: &CapabilityInfo, _: Reply) -> Verdict {
        assert!(
            !self.holds,
            "loader delivered ticket {} while completions were held",
            c.ticket
        );
        assert!(
            self.live_tickets.remove(&c.ticket),
            "duplicate or unknown capability delivery for ticket {}",
            c.ticket
        );
        assert!(
            self.settled_tickets.insert(c.ticket),
            "ticket {} settled more than once",
            c.ticket
        );
        Verdict::Accepted
    }
    fn take_work(&mut self) -> Vec<Work<CapabilityInfo>> {
        std::mem::take(&mut self.work)
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        std::mem::take(&mut self.cancelled)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        Ok(None)
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        Ok(url.into())
    }
    fn url(&self) -> String {
        "/".into()
    }
    fn turns(&self, _: u64) -> Vec<Turn> {
        vec![]
    }
}

#[derive(Default)]
struct SimWire {
    in_flight: Vec<(Exchange, Request)>,
    historical: Vec<Exchange>,
}

impl Transport for SimWire {
    fn start(&mut self, exchange: Exchange, request: &Request) {
        self.historical.push(exchange.clone());
        self.in_flight.push((exchange, request.clone()));
    }
    fn abort(&mut self, exchange: &Exchange) {
        self.in_flight.retain(|(x, _)| !x.same(exchange));
    }
}

fn synthetic_reply(rng: &mut Rng, req: &Request, step: usize) -> Reply {
    match rng.next_usize(9) {
        0 => Reply::Response {
            status: 200,
            headers: vec![
                ("Cache-Control".into(), "max-age=5".into()),
                ("ETag".into(), format!("\"v{step}\"")),
            ],
            body: format!("fresh-{step}").into_bytes(),
        },
        1 => Reply::Response {
            status: 200,
            headers: vec![
                (
                    "Cache-Control".into(),
                    "max-age=2, stale-while-revalidate=10".into(),
                ),
                ("ETag".into(), format!("\"swr{step}\"")),
            ],
            body: format!("swr-{step}").into_bytes(),
        },
        2 => Reply::Response {
            status: 200,
            headers: vec![("Cache-Control".into(), "no-cache".into())],
            body: format!("reval-{step}").into_bytes(),
        },
        3 => Reply::Response {
            status: 304,
            headers: vec![("Cache-Control".into(), "max-age=4".into())],
            body: vec![],
        },
        4 => Reply::Response {
            status: 200,
            headers: vec![("Cache-Control".into(), "max-age=3".into())],
            // Exceeds body_ceiling = 64 to exercise body-ceiling refusal and unsafe invalidation.
            body: vec![b'x'; 80],
        },
        5 => Reply::Response {
            status: if req.method == "GET" { 503 } else { 204 },
            headers: vec![],
            body: vec![],
        },
        6 => Reply::Failed {
            kind: FailureKind::Network,
            message: "offline".into(),
        },
        7 => Reply::Failed {
            kind: FailureKind::Timeout,
            message: "timed out".into(),
        },
        _ => Reply::Response {
            status: 200,
            headers: vec![],
            body: format!("plain-{step}").into_bytes(),
        },
    }
}

#[test]
fn deterministic_fault_simulation_holds_paired_invariants() {
    const URLS: &[&str] = &[
        "https://sim.example/a",
        "https://sim.example/b",
        "https://sim.example/c",
        "https://sim.example/d",
    ];
    let foreign_loader: Loader<CapabilityInfo> = Loader::new(64);
    let foreign_exchange = {
        let mut fl = foreign_loader;
        let mut fe = SimEngine::default();
        let mut fw = SimWire::default();
        fe.issue("GET", URLS[0], false);
        fl.pump(&mut fe, &mut fw, 0);
        fw.in_flight.pop().unwrap().0
    };

    for seed in 1u64..=16 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut loader = Loader::with_cache_ceiling(64, 4096);
        let mut engine = SimEngine::default();
        let mut wire = SimWire::default();
        let mut now: Time = 0;

        for step in 0..500 {
            now += (rng.next_u64() % 3) * 1_000;
            match rng.next_usize(10) {
                0..=2 => {
                    let url = URLS[rng.next_usize(URLS.len())];
                    let forced = rng.next_usize(4) == 0;
                    engine.issue("GET", url, forced);
                }
                3 => {
                    let url = URLS[rng.next_usize(URLS.len())];
                    let method = match rng.next_usize(3) {
                        0 => "POST",
                        1 => "PUT",
                        _ => "DELETE",
                    };
                    engine.issue(method, url, false);
                }
                4..=5 => {
                    if !wire.in_flight.is_empty() {
                        let idx = rng.next_usize(wire.in_flight.len());
                        let (ex, req) = wire.in_flight.remove(idx);
                        let reply = synthetic_reply(&mut rng, &req, step);
                        let v = loader.complete(&ex, reply, now);
                        assert!(matches!(
                            v,
                            Verdict::Queued | Verdict::Cancelled | Verdict::Consumed
                        ));
                    }
                }
                6 => {
                    if !engine.live_tickets.is_empty() {
                        let pick = rng.next_usize(engine.live_tickets.len());
                        let ticket = *engine.live_tickets.iter().nth(pick).unwrap();
                        engine.cancel(ticket);
                    }
                }
                7 => {
                    engine.holds = !engine.holds;
                }
                8 => {
                    // Duplicate / late / foreign exchange completion checks.
                    if rng.next_usize(3) == 0 {
                        assert_eq!(
                            loader.complete(
                                &foreign_exchange,
                                Reply::Failed {
                                    kind: FailureKind::Network,
                                    message: "wrong".into(),
                                },
                                now
                            ),
                            Verdict::WrongSession
                        );
                    } else if !wire.historical.is_empty() {
                        let idx = rng.next_usize(wire.historical.len());
                        let ex = wire.historical[idx].clone();
                        let _ = loader.complete(
                            &ex,
                            Reply::Failed {
                                kind: FailureKind::Network,
                                message: "late".into(),
                            },
                            now,
                        );
                    }
                }
                _ => {}
            }

            let _ = loader.pump(&mut engine, &mut wire, now);
            loader.state.assert_invariants();

            // Derived engine-bounded group cardinality: every live group either carries >=1
            // live engine waiter or is a background SWR group or a Ready group awaiting release.
            let live_swr_groups = loader
                .state
                .groups
                .values()
                .filter(|g| g.background_swr)
                .count();
            let ready_groups = loader
                .state
                .groups
                .values()
                .filter(|g| matches!(g.phase, GroupPhase::Ready { .. }))
                .count();
            assert!(
                loader.state.groups.len()
                    <= engine.live_tickets.len() + live_swr_groups + ready_groups,
                "seed {seed} step {step}: group count {} exceeded bound",
                loader.state.groups.len()
            );
        }

        // Lift suspension, drain every remaining wire flight, and assert clean quiescence.
        engine.holds = false;
        while !wire.in_flight.is_empty() {
            let (ex, req) = wire.in_flight.remove(0);
            let reply = synthetic_reply(&mut rng, &req, 999);
            let _ = loader.complete(&ex, reply, now);
            let _ = loader.pump(&mut engine, &mut wire, now);
        }
        let _ = loader.pump(&mut engine, &mut wire, now);
        loader.state.assert_invariants();

        assert!(
            engine.live_tickets.is_empty(),
            "seed {seed}: unsettled live tickets remain: {:?}",
            engine.live_tickets
        );
        assert_eq!(
            engine.settled_tickets.len() as u64,
            engine.next_ticket,
            "seed {seed}: every issued ticket must settle exactly once"
        );
        assert!(
            loader.state.groups.is_empty(),
            "seed {seed}: live groups leaked after quiescence: {}",
            loader.state.groups.len()
        );
        assert!(
            loader
                .state
                .wire_index
                .as_deref()
                .is_none_or(BTreeMap::is_empty),
            "seed {seed}: wire_index leaked entries"
        );
        loader.close();
        loader.state.assert_invariants();
    }
}

#[test]
#[should_panic(expected = "wire_index references missing group")]
fn seeded_stale_wire_index_trips_paired_invariants() {
    let mut loader: Loader<CapabilityInfo> = Loader::new(64);
    let mut engine = SimEngine::default();
    let mut wire = SimWire::default();
    engine.issue("GET", "https://sim.example/a", false);
    loader.pump(&mut engine, &mut wire, 0);
    // Corrupt state directly: remove group without removing its wire_index owner.
    loader.state.groups.clear();
    loader.state.assert_invariants();
}

#[test]
#[should_panic(expected = "duplicate id")]
fn seeded_duplicate_ready_id_trips_paired_invariants() {
    let mut loader: Loader<CapabilityInfo> = Loader::new(64);
    let mut engine = SimEngine::default();
    let mut wire = SimWire::default();
    engine.issue("GET", "https://sim.example/a", false);
    loader.pump(&mut engine, &mut wire, 0);
    let (ex, _) = wire.in_flight.pop().unwrap();
    loader.complete(
        &ex,
        Reply::Response {
            status: 200,
            headers: vec![],
            body: b"ok".to_vec(),
        },
        0,
    );
    let id = *loader.state.ready.front().unwrap();
    loader.state.ready.push_back(id);
    loader.state.assert_invariants();
}

#[test]
fn seeded_unpruned_refused_history_exceeds_o1_bound() {
    let mut e = SimEngine::default();
    let _ = e.issue("GET", "https://sim.example/a", false);
    let mut loaded = Loaded::new(e, faults::Faults::default(), 64);
    let work = loaded.take_work().pop().unwrap();
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: b"ok".to_vec(),
    };
    assert_eq!(
        loaded.deliver(&work.capability, reply.clone()),
        Verdict::Accepted
    );
    loaded.seed_skip_prune_refused = true;
    for _ in 0..50 {
        assert_eq!(
            loaded.deliver(&work.capability, reply.clone()),
            Verdict::Consumed
        );
        loaded.forget_turns(loaded.next_turn_index());
    }
    assert_eq!(
        loaded.retained_refused_len(),
        50,
        "seeded skip must retain all 50 refusals"
    );
    loaded.seed_skip_prune_refused = false;
    loaded.forget_turns(loaded.next_turn_index());
    assert!(
        loaded.retained_refused_len() <= 2,
        "enabling pruning must bound retained refusals to <= 2, got {}",
        loaded.retained_refused_len()
    );
}
