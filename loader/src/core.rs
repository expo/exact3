use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
#[cfg(test)]
use crate::tests::Seed;
use alloc::{
    collections::{BTreeMap, VecDeque},
    rc::Rc,
};
use rust_core::cell::RefCell;

#[derive(Debug)]
struct Life {
    verdict: Verdict,
    failure: Option<Reply>,
}
/// A transport token, tied to one loader. It contains no engine authority.
#[derive(Clone, Debug)]
pub struct Exchange {
    id: u64,
    info: CapabilityInfo,
    origin: Rc<()>,
    life: Rc<RefCell<Life>>,
}
impl Exchange {
    pub fn info(&self) -> CapabilityInfo {
        self.info.clone()
    }
    /// Teardown is observable even by a parked transport retaining this token.
    pub fn failure(&self) -> Option<Reply> {
        self.life.borrow().failure.clone()
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.life, &other.life)
    }
    pub(crate) fn live(&self) -> bool {
        self.life.borrow().verdict == Verdict::Queued
    }
}
type Key = (String, Vec<(String, String)>);
struct Stored {
    reply: Reply,
    at: Time,
    age: Time,
}
struct Flight<C> {
    exchange: Exchange,
    capability: C,
    request: Request,
    answer: Option<(Reply, Time)>,
    remembered: bool,
    invalidates: bool,
}
pub(crate) struct State<C> {
    origin: Rc<()>,
    next: u64,
    bound: usize,
    closed: bool,
    flights: BTreeMap<u64, Flight<C>>,
    store: BTreeMap<Key, Stored>,
    ready: VecDeque<u64>,
    #[cfg(test)]
    pub(crate) seed: Option<Seed>,
    #[cfg(test)]
    late: BTreeMap<u64, Flight<C>>,
}
impl<C> State<C> {
    pub fn new(bound: usize) -> Self {
        Self {
            origin: Rc::new(()),
            next: 0,
            bound,
            closed: false,
            flights: BTreeMap::new(),
            store: BTreeMap::new(),
            ready: VecDeque::new(),
            #[cfg(test)]
            seed: None,
            #[cfg(test)]
            late: BTreeMap::new(),
        }
    }
    pub fn complete(&mut self, x: &Exchange, mut reply: Reply, now: Time) -> Verdict {
        if !Rc::ptr_eq(&self.origin, &x.origin) {
            return Verdict::WrongSession;
        }
        #[cfg(test)]
        if self.seed == Some(Seed::LateReply) {
            if let Some(flight) = self.late.remove(&x.id) {
                self.flights.insert(x.id, flight);
            }
        }
        let Some(flight) = self.flights.get_mut(&x.id) else {
            return x.life.borrow().verdict;
        };
        if flight.answer.is_some() {
            return Verdict::Consumed;
        }
        flight.invalidates = matches!(&reply, Reply::Response { status, .. } if (200..400).contains(status))
            && !matches!(
                flight.request.method.as_str(),
                "GET" | "HEAD" | "OPTIONS" | "TRACE"
            );
        if let Reply::Response { body, .. } = &reply {
            let exceeds = body.len() > self.bound;
            #[cfg(test)]
            let exceeds = exceeds && self.seed != Some(Seed::NoBodyBound);
            if exceeds {
                #[cfg(test)]
                if self.seed == Some(Seed::LoseOversizedInvalidation) {
                    flight.invalidates = false;
                }
                reply = Reply::Failed {
                    kind: exact_engine_api::FailureKind::Refused,
                    message: format!(
                        "body-ceiling: {} bytes exceeds bound {}; raise Loader::new(body_ceiling)",
                        body.len(),
                        self.bound
                    ),
                };
            }
        }
        flight.answer = Some((reply, now));
        self.ready.push_back(x.id);
        Verdict::Queued
    }
    pub fn close(&mut self) {
        self.closed = true;
        for (_, flight) in rust_core::mem::take(&mut self.flights) {
            let mut life = flight.exchange.life.borrow_mut();
            life.verdict = Verdict::Ended;
            life.failure = Some(Reply::Failed {
                kind: exact_engine_api::FailureKind::Refused,
                message: "loader closed: start a new loader before issuing work".into(),
            });
        }
        self.store.clear();
        self.ready.clear();
    }
    fn remember(&mut self, flight: &Flight<C>) {
        let stored = flight.remembered;
        #[cfg(test)]
        let stored = stored && self.seed != Some(Seed::RememberStored);
        if stored {
            return;
        }
        let request = &flight.request;
        if flight.invalidates {
            self.store.retain(|(url, _), _| url != &request.url);
        }
        let Some((reply @ Reply::Response { headers, .. }, at)) = &flight.answer else {
            return;
        };
        let get = request.method == "GET";
        #[cfg(test)]
        let get = get || self.seed == Some(Seed::StorePatch);
        if !get {
            return;
        }
        let key = (request.url.clone(), request.headers.clone());
        self.store.remove(&key);
        if let Some(age) = max_age(headers) {
            self.store.insert(
                key,
                Stored {
                    reply: reply.clone(),
                    at: *at,
                    age,
                },
            );
        }
    }
}
impl<C: Clone + rust_core::fmt::Debug> State<C> {
    pub fn pump<E: Engine<Capability = C>, T: Transport>(
        &mut self,
        engine: &mut E,
        transport: &mut T,
        now: Time,
    ) -> Vec<(Exchange, Verdict)> {
        self.pump_ready(engine, transport, now, &mut 0)
    }

    // A drive can collect more answers from the transport after its first pass.
    // Only that first pass revisits replies already held for suspension.
    pub fn pump_ready<E: Engine<Capability = C>, T: Transport>(
        &mut self,
        engine: &mut E,
        transport: &mut T,
        now: Time,
        already_reported: &mut usize,
    ) -> Vec<(Exchange, Verdict)> {
        let mut verdicts = vec![];
        if self.closed {
            return verdicts;
        }
        let mut held = Vec::new();
        if *already_reported != 0 && engine.completions_held() {
            held.extend(self.ready.drain(..*already_reported));
        }
        loop {
            let cancelled = engine.take_cancelled();
            for ticket in &cancelled {
                let ids: Vec<_> = self
                    .flights
                    .iter()
                    .filter(|(_, f)| f.exchange.info.ticket == *ticket)
                    .map(|(id, _)| *id)
                    .collect();
                for id in ids {
                    let f = self.flights.remove(&id).unwrap();
                    self.remember(&f);
                    f.exchange.life.borrow_mut().verdict = Verdict::Cancelled;
                    #[cfg(test)]
                    if self.seed == Some(Seed::NoAbort) {
                        continue;
                    }
                    transport.abort(&f.exchange);
                    #[cfg(test)]
                    if self.seed == Some(Seed::LateReply) {
                        self.late.insert(id, f);
                    }
                }
            }
            let mut progressed = !self.ready.is_empty() || !cancelled.is_empty();
            if let Some(id) = self.ready.pop_front() {
                #[cfg(test)]
                if self.seed == Some(Seed::LoseReleasedCancellation)
                    && !self.flights.contains_key(&id)
                {
                    continue;
                }
                if engine.completions_held() {
                    // Every answer that has arrived reaches storage before work reads it.
                    let mut next = Some(id);
                    while let Some(id) = next {
                        if let Some(f) = self.flights.get(&id) {
                            let exchange = f.exchange.clone();
                            if !f.remembered {
                                let mut flight = self.flights.remove(&id).unwrap();
                                self.remember(&flight);
                                flight.remembered = true;
                                self.flights.insert(id, flight);
                            }
                            held.push(id);
                            verdicts.push((exchange, Verdict::Suspended));
                        }
                        next = self.ready.pop_front();
                    }
                    progressed = !cancelled.is_empty();
                } else if let Some(f) = self.flights.remove(&id) {
                    #[cfg(test)]
                    if self.seed == Some(Seed::StoreOnlyDelivered) {
                        let verdict =
                            engine.deliver(&f.capability, f.answer.as_ref().unwrap().0.clone());
                        if verdict.delivered() {
                            self.remember(&f);
                        }
                        f.exchange.life.borrow_mut().verdict = Verdict::Consumed;
                        verdicts.push((f.exchange, verdict));
                        continue;
                    }
                    self.remember(&f);
                    let (reply, _) = f.answer.unwrap();
                    f.exchange.life.borrow_mut().verdict = Verdict::Consumed;
                    let verdict = engine.deliver(&f.capability, reply);
                    // Unannounced suspension is a receiver defect and ends the exchange.
                    debug_assert_ne!(
                        verdict,
                        Verdict::Suspended,
                        "receiver failed to announce suspension"
                    );
                    verdicts.push((f.exchange, verdict));
                }
            }
            let work = engine.take_work();
            if work.is_empty() && !progressed {
                break;
            }
            for w in work {
                let info = E::info(&w.capability);
                if cancelled.contains(&info.ticket) {
                    continue;
                }
                self.next += 1;
                let x = Exchange {
                    id: self.next,
                    info,
                    origin: self.origin.clone(),
                    life: Rc::new(RefCell::new(Life {
                        verdict: Verdict::Queued,
                        failure: None,
                    })),
                };
                let request = Work {
                    capability: (),
                    target: w.target,
                    method: w.method,
                    url: w.url,
                    headers: w.headers,
                    body: w.body,
                    forced: w.forced,
                };
                let key = (request.url.clone(), request.headers.clone());
                let stored = self.store.get(&key).filter(|s| {
                    let fresh = now >= s.at && now - s.at < s.age;
                    #[cfg(test)]
                    let fresh = fresh || self.seed == Some(Seed::ServeStale);
                    fresh
                });
                let forced = request.forced;
                #[cfg(test)]
                let forced = forced && self.seed != Some(Seed::IgnoreForced);
                let answer = if request.method == "GET" && !forced {
                    stored.map(|s| (s.reply.clone(), s.at))
                } else {
                    None
                };
                let start = answer.is_none();
                if !start {
                    self.ready.push_back(x.id);
                }
                self.flights.insert(
                    x.id,
                    Flight {
                        exchange: x.clone(),
                        capability: w.capability,
                        request: request.clone(),
                        answer,
                        remembered: !start,
                        invalidates: false,
                    },
                );
                if start {
                    transport.start(x, &request);
                }
            }
        }
        if !held.is_empty() {
            *already_reported = held.len();
            self.ready.extend(held);
        }
        verdicts
    }
}
fn max_age(headers: &[(String, String)]) -> Option<Time> {
    let mut age = None;
    for (_, value) in headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("cache-control"))
    {
        for directive in value.split(',').map(str::trim) {
            if directive.eq_ignore_ascii_case("no-store")
                || directive.eq_ignore_ascii_case("no-cache")
            {
                return None;
            }
            if let Some((name, value)) = directive.split_once('=') {
                if name.trim().eq_ignore_ascii_case("max-age") {
                    if age.is_some() {
                        return None;
                    }
                    age = Some(
                        value
                            .trim()
                            .trim_matches('"')
                            .parse::<u64>()
                            .ok()?
                            .saturating_mul(1000),
                    );
                }
            }
        }
    }
    age
}
