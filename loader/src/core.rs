use super::*;
use crate::cache::{self, Cache, CanonicalKey, Lookup, Stored, DEFAULT_CACHE_BYTES};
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

/// High-bit prefix for loader-originated synthetic tickets (background `stale-while-revalidate`),
/// disjoint from engine-minted tickets (`LLP 1240.001` D1).
pub(crate) const SYNTHETIC_TICKET_BIT: u64 = 1u64 << 63;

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

struct Waiter<C> {
    exchange: Exchange,
    capability: C,
}

pub(crate) enum GroupPhase {
    InFlight,
    Ready {
        reply: Reply,
        at: Time,
        remembered: bool,
    },
}

pub(crate) struct WireGroup<C> {
    wire_id: u64,
    wire_exchange: Exchange,
    key: CanonicalKey,
    request: Request,
    revalidating: Option<Stored>,
    waiters: Vec<Waiter<C>>,
    pub(crate) background_swr: bool,
    shareable: bool,
    caller_conditional: bool,
    pub(crate) phase: GroupPhase,
    invalidates: bool,
    invalidation_headers: Vec<(String, String)>,
    from_cache: bool,
}

pub(crate) struct State<C> {
    origin: Rc<()>,
    next: u64,
    next_swr: u64,
    bound: usize,
    cache_cap: usize,
    closed: bool,
    pub(crate) groups: BTreeMap<u64, WireGroup<C>>,
    pub(crate) wire_index: Option<Box<BTreeMap<CanonicalKey, u64>>>,
    cache: Option<Box<Cache>>,
    pub(crate) ready: VecDeque<u64>,
    #[cfg(test)]
    pub(crate) seed: Option<Seed>,
    #[cfg(test)]
    late: BTreeMap<u64, WireGroup<C>>,
}

impl<C> State<C> {
    pub fn new(bound: usize) -> Self {
        Self::with_cache_ceiling(bound, DEFAULT_CACHE_BYTES)
    }

    pub fn with_cache_ceiling(bound: usize, cache_cap: usize) -> Self {
        Self {
            origin: Rc::new(()),
            next: 0,
            next_swr: 0,
            bound,
            cache_cap,
            closed: false,
            groups: BTreeMap::new(),
            wire_index: None,
            cache: None,
            ready: VecDeque::new(),
            #[cfg(test)]
            seed: None,
            #[cfg(test)]
            late: BTreeMap::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn cache_stats(&self) -> (usize, usize) {
        self.cache
            .as_ref()
            .map_or((0, 0), |c| (c.len(), c.used_bytes()))
    }

    #[cfg(test)]
    pub(crate) fn cache_eviction_steps(&self) -> usize {
        self.cache.as_deref().map_or(0, Cache::eviction_steps)
    }

    #[cfg(test)]
    pub(crate) fn reset_cache_eviction_steps(&mut self) {
        if let Some(c) = self.cache.as_mut() {
            c.reset_eviction_steps();
        }
    }

    fn cache_mut(&mut self) -> &mut Cache {
        let cap = self.cache_cap;
        self.cache.get_or_insert_with(|| Box::new(Cache::new(cap)))
    }

    fn remove_index_if_owner(&mut self, key: &CanonicalKey, wire_id: u64) {
        if let Some(index) = self.wire_index.as_mut() {
            if index.get(key) == Some(&wire_id) {
                index.remove(key);
            }
        }
    }

    fn new_exchange(&mut self, info: CapabilityInfo) -> (u64, Exchange) {
        self.next += 1;
        let id = self.next;
        let x = Exchange {
            id,
            info,
            origin: self.origin.clone(),
            life: Rc::new(RefCell::new(Life {
                verdict: Verdict::Queued,
                failure: None,
            })),
        };
        (id, x)
    }

    pub fn complete(&mut self, x: &Exchange, mut reply: Reply, now: Time) -> Verdict {
        if !Rc::ptr_eq(&self.origin, &x.origin) {
            return Verdict::WrongSession;
        }
        #[cfg(test)]
        if self.seed == Some(Seed::LateReply) {
            if let Some(group) = self.late.remove(&x.id) {
                self.groups.insert(x.id, group);
            }
        }
        let Some(group) = self.groups.get_mut(&x.id) else {
            return x.life.borrow().verdict;
        };
        if !matches!(group.phase, GroupPhase::InFlight) {
            return Verdict::Consumed;
        }
        let key_to_unindex = group.key.clone();
        let wire_id = group.wire_id;

        if let Reply::Response {
            status: 304,
            headers,
            ..
        } = &reply
        {
            if let Some(stored) = &group.revalidating {
                #[cfg(test)]
                let keep_stale_age = self.seed == Some(Seed::Stale304Age);
                #[cfg(not(test))]
                let keep_stale_age = false;
                reply = cache::merge_304(stored, headers, keep_stale_age);
            }
        }

        group.invalidates = matches!(&reply, Reply::Response { status, .. } if (200..400).contains(status))
            && !group.shareable
            && !matches!(
                group.request.method.as_str(),
                "GET" | "HEAD" | "OPTIONS" | "TRACE"
            );
        group.invalidation_headers.clear();
        if group.invalidates {
            if let Reply::Response { headers, .. } = &reply {
                for (name, value) in headers {
                    if name.eq_ignore_ascii_case("location")
                        || name.eq_ignore_ascii_case("content-location")
                    {
                        group
                            .invalidation_headers
                            .push((name.clone(), value.clone()));
                    }
                }
            }
        }
        if let Reply::Response { body, .. } = &reply {
            let exceeds = body.len() > self.bound;
            #[cfg(test)]
            let exceeds = exceeds && self.seed != Some(Seed::NoBodyBound);
            if exceeds {
                #[cfg(test)]
                if self.seed == Some(Seed::LoseOversizedInvalidation) {
                    group.invalidates = false;
                    group.invalidation_headers.clear();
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
        group.phase = GroupPhase::Ready {
            reply,
            at: now,
            remembered: false,
        };
        self.remove_index_if_owner(&key_to_unindex, wire_id);
        self.ready.push_back(x.id);
        #[cfg(any(debug_assertions, test))]
        self.assert_invariants();
        Verdict::Queued
    }

    pub fn close(&mut self) {
        self.closed = true;
        for (_, group) in rust_core::mem::take(&mut self.groups) {
            let end = |ex: &Exchange| {
                let mut life = ex.life.borrow_mut();
                life.verdict = Verdict::Ended;
                life.failure = Some(Reply::Failed {
                    kind: exact_engine_api::FailureKind::Refused,
                    message: "loader closed: start a new loader before issuing work".into(),
                });
            };
            end(&group.wire_exchange);
            for w in &group.waiters {
                end(&w.exchange);
            }
        }
        if let Some(index) = self.wire_index.as_mut() {
            index.clear();
        }
        if let Some(cache) = self.cache.as_mut() {
            cache.clear();
        }
        self.ready.clear();
        #[cfg(any(debug_assertions, test))]
        self.assert_invariants();
    }

    #[cfg(any(debug_assertions, test))]
    pub(crate) fn assert_invariants(&self) {
        #[cfg(test)]
        if self.seed.is_some() {
            return;
        }
        // 1. Every wire_index entry maps to an existing InFlight group with matching key.
        if let Some(index) = self.wire_index.as_deref() {
            for (key, &wire_id) in index {
                let g = self
                    .groups
                    .get(&wire_id)
                    .expect("wire_index references missing group");
                assert_eq!(&g.key, key, "wire_index key disagrees with group key");
                assert!(
                    matches!(g.phase, GroupPhase::InFlight),
                    "wire_index references non-InFlight group"
                );
                assert!(
                    !g.from_cache,
                    "from_cache group must never occupy wire_index"
                );
            }
        }
        // 2. Every ready entry present in groups is Ready, and ready has no duplicate ids.
        for (idx, &id) in self.ready.iter().enumerate() {
            assert!(
                !self.ready.iter().skip(idx + 1).any(|&other| other == id),
                "duplicate id {id} in ready queue"
            );
            if let Some(g) = self.groups.get(&id) {
                assert!(
                    matches!(g.phase, GroupPhase::Ready { .. }),
                    "ready queue references non-Ready group {id}"
                );
            }
        }
        // 3. Per-group internal invariants.
        for (&map_id, g) in &self.groups {
            assert_eq!(g.wire_id, map_id, "group wire_id disagrees with map key");
            if g.from_cache {
                assert!(
                    matches!(
                        g.phase,
                        GroupPhase::Ready {
                            remembered: true,
                            ..
                        }
                    ),
                    "from_cache group must be Ready and remembered"
                );
            }
            if matches!(g.phase, GroupPhase::InFlight) && !g.background_swr {
                assert!(
                    !g.waiters.is_empty(),
                    "InFlight non-SWR group must have at least one waiter"
                );
                for w in &g.waiters {
                    assert!(
                        w.exchange.live(),
                        "InFlight group contains non-live waiter exchange"
                    );
                }
            }
        }
        // 4. Cache recency & byte accounting invariants.
        if let Some(cache) = self.cache.as_deref() {
            cache.assert_invariants();
        }
    }

    fn remember(&mut self, group: &WireGroup<C>) {
        let GroupPhase::Ready {
            reply,
            at,
            remembered,
        } = &group.phase
        else {
            return;
        };
        let stored = *remembered;
        #[cfg(test)]
        let stored = stored && self.seed != Some(Seed::RememberStored);
        if stored {
            return;
        }
        let request = &group.request;
        if group.invalidates {
            let resp_headers = if !group.invalidation_headers.is_empty() {
                group.invalidation_headers.as_slice()
            } else if let Reply::Response { headers, .. } = reply {
                headers.as_slice()
            } else {
                &[]
            };
            if let Some(cache) = self.cache.as_mut() {
                cache.invalidate_related(&request.url, resp_headers);
            }
        }
        let Reply::Response { status, .. } = reply else {
            return;
        };
        // A caller-conditional `304` with no loader `revalidating` entry has no body to store
        // and must never evict an existing cached `200` under the same `CanonicalKey` (LLP 1240.004 D1).
        if *status == 304 && group.caller_conditional {
            return;
        }
        let store_ok = group.shareable;
        #[cfg(test)]
        let store_ok = store_ok || self.seed == Some(Seed::StorePatch);
        if !store_ok {
            return;
        }
        #[cfg(test)]
        let (allow_non_2xx, ignore_age, allow_vary_star, unbounded) = (
            self.seed == Some(Seed::CacheNon2xx),
            self.seed == Some(Seed::IgnoreAge),
            self.seed == Some(Seed::NoVaryStar),
            self.seed == Some(Seed::UnboundedStore),
        );
        #[cfg(not(test))]
        let (allow_non_2xx, ignore_age, allow_vary_star, unbounded) = (false, false, false, false);
        #[cfg(test)]
        let store_key = if self.seed == Some(Seed::StorePatch) && !group.shareable {
            CanonicalKey::new("GET", &group.key.url, &group.key.headers, &[], true)
        } else {
            group.key.clone()
        };
        #[cfg(not(test))]
        let store_key = group.key.clone();
        self.cache_mut().store(
            store_key,
            reply,
            *at,
            group.wire_id,
            allow_non_2xx,
            ignore_age,
            allow_vary_star,
            unbounded,
        );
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
            let take = (*already_reported).min(self.ready.len());
            held.extend(self.ready.drain(..take));
        }
        loop {
            let cancelled = engine.take_cancelled();
            for ticket in &cancelled {
                let matched_groups: Vec<u64> = self
                    .groups
                    .iter()
                    .filter(|(_, g)| g.waiters.iter().any(|w| w.exchange.info.ticket == *ticket))
                    .map(|(id, _)| *id)
                    .collect();
                for wire_id in matched_groups {
                    let abort_wire = {
                        let g = self.groups.get_mut(&wire_id).unwrap();
                        let mut i = 0;
                        while i < g.waiters.len() {
                            if g.waiters[i].exchange.info.ticket == *ticket {
                                let w = g.waiters.remove(i);
                                w.exchange.life.borrow_mut().verdict = Verdict::Cancelled;
                            } else {
                                i += 1;
                            }
                        }
                        g.waiters.is_empty() && !g.background_swr
                    };
                    if abort_wire {
                        let g = self.groups.remove(&wire_id).unwrap();
                        self.remove_index_if_owner(&g.key, wire_id);
                        self.remember(&g);
                        g.wire_exchange.life.borrow_mut().verdict = Verdict::Cancelled;
                        #[cfg(test)]
                        if self.seed == Some(Seed::NoAbort) {
                            continue;
                        }
                        if !g.from_cache {
                            transport.abort(&g.wire_exchange);
                        }
                        #[cfg(test)]
                        if self.seed == Some(Seed::LateReply) {
                            self.late.insert(wire_id, g);
                        }
                    }
                }
            }
            let mut progressed = !self.ready.is_empty() || !cancelled.is_empty();
            if let Some(id) = self.ready.pop_front() {
                #[cfg(test)]
                if self.seed == Some(Seed::LoseReleasedCancellation)
                    && !self.groups.contains_key(&id)
                {
                    continue;
                }
                if engine.completions_held() {
                    let mut next = Some(id);
                    while let Some(id) = next {
                        if let Some(g) = self.groups.get(&id) {
                            let exchange = g.wire_exchange.clone();
                            let needs_remember = matches!(
                                g.phase,
                                GroupPhase::Ready {
                                    remembered: false,
                                    ..
                                }
                            );
                            if needs_remember {
                                let mut group = self.groups.remove(&id).unwrap();
                                self.remember(&group);
                                if let GroupPhase::Ready { remembered, .. } = &mut group.phase {
                                    *remembered = true;
                                }
                                self.groups.insert(id, group);
                            }
                            held.push(id);
                            verdicts.push((exchange, Verdict::Suspended));
                        }
                        next = self.ready.pop_front();
                    }
                    progressed = !cancelled.is_empty();
                } else if let Some(g) = self.groups.remove(&id) {
                    self.remove_index_if_owner(&g.key, id);
                    #[cfg(test)]
                    if self.seed == Some(Seed::StoreOnlyDelivered) {
                        let GroupPhase::Ready { reply, .. } = &g.phase else {
                            unreachable!("ready group must be in Ready phase");
                        };
                        let reply = reply.clone();
                        let mut primary = Verdict::Accepted;
                        let mut any_delivered = false;
                        for (idx, w) in g.waiters.iter().enumerate() {
                            let v = engine.deliver(&w.capability, reply.clone());
                            if v.delivered() {
                                any_delivered = true;
                            }
                            w.exchange.life.borrow_mut().verdict = Verdict::Consumed;
                            if idx == 0 || v == Verdict::Accepted {
                                primary = v;
                            }
                        }
                        if any_delivered {
                            self.remember(&g);
                        }
                        g.wire_exchange.life.borrow_mut().verdict = Verdict::Consumed;
                        verdicts.push((g.wire_exchange, primary));
                        continue;
                    }
                    self.remember(&g);
                    let GroupPhase::Ready { reply, .. } = g.phase else {
                        unreachable!("ready group must be in Ready phase");
                    };
                    g.wire_exchange.life.borrow_mut().verdict = Verdict::Consumed;
                    if g.waiters.is_empty() {
                        verdicts.push((g.wire_exchange, Verdict::Accepted));
                    } else {
                        let mut primary = None;
                        let last_idx = g.waiters.len() - 1;
                        let mut reply = Some(reply);
                        for (idx, w) in g.waiters.into_iter().enumerate() {
                            w.exchange.life.borrow_mut().verdict = Verdict::Consumed;
                            let payload = if idx == last_idx {
                                reply.take().unwrap()
                            } else {
                                reply.as_ref().unwrap().clone()
                            };
                            let v = engine.deliver(&w.capability, payload);
                            debug_assert_ne!(
                                v,
                                Verdict::Suspended,
                                "receiver failed to announce suspension"
                            );
                            if primary.is_none()
                                || (primary != Some(Verdict::Accepted) && v == Verdict::Accepted)
                            {
                                primary = Some(v);
                            }
                        }
                        verdicts.push((g.wire_exchange, primary.unwrap_or(Verdict::Accepted)));
                    }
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
                let request = Work {
                    capability: (),
                    target: w.target,
                    method: w.method,
                    url: w.url,
                    headers: w.headers,
                    body: w.body,
                    forced: w.forced,
                    cacheable: w.cacheable,
                };
                // Strictly restrict cacheable/coalesceable requests to empty-body GET or
                // engine-verified read-only GraphQL POST (LLP 1240.004 D1).
                let is_shareable = (request.method == "GET" && request.body.is_empty())
                    || (request.cacheable && request.method == "POST");
                let caller_conditional = request.headers.iter().any(|(k, _)| {
                    k.eq_ignore_ascii_case("if-none-match")
                        || k.eq_ignore_ascii_case("if-modified-since")
                });
                let key = CanonicalKey::new(
                    &request.method,
                    &request.url,
                    &request.headers,
                    &request.body,
                    is_shareable && request.method == "POST",
                );
                let forced = request.forced;
                #[cfg(test)]
                let forced = forced && self.seed != Some(Seed::IgnoreForced);

                #[cfg(test)]
                let coalescing_enabled = self.seed != Some(Seed::NoCoalesce);
                #[cfg(not(test))]
                let coalescing_enabled = true;
                #[cfg(test)]
                let force_joins_seed = self.seed == Some(Seed::CoalesceForced);
                #[cfg(not(test))]
                let force_joins_seed = false;

                // 1. Check in-memory RFC 9111 cache for non-forced, non-caller-conditional shareable requests.
                let mut revalidating = None;
                if is_shareable && !forced && !caller_conditional {
                    #[cfg(test)]
                    let (serve_stale, ignore_mr) = (
                        self.seed == Some(Seed::ServeStale),
                        self.seed == Some(Seed::IgnoreMustRevalidate),
                    );
                    #[cfg(not(test))]
                    let (serve_stale, ignore_mr) = (false, false);

                    let lookup = self.cache.as_mut().map_or(Lookup::Miss, |c| {
                        c.lookup(&key, now, serve_stale, ignore_mr)
                    });
                    match lookup {
                        Lookup::Fresh(reply, at) => {
                            let (id, x) = self.new_exchange(info);
                            self.ready.push_back(id);
                            self.groups.insert(
                                id,
                                WireGroup {
                                    wire_id: id,
                                    wire_exchange: x.clone(),
                                    key,
                                    request,
                                    revalidating: None,
                                    waiters: vec![Waiter {
                                        exchange: x,
                                        capability: w.capability,
                                    }],
                                    background_swr: false,
                                    shareable: true,
                                    caller_conditional: false,
                                    phase: GroupPhase::Ready {
                                        reply,
                                        at,
                                        remembered: true,
                                    },
                                    invalidates: false,
                                    invalidation_headers: Vec::new(),
                                    from_cache: true,
                                },
                            );
                            continue;
                        }
                        Lookup::StaleWhileRevalidate { reply, at, stored } => {
                            // Satisfy the caller immediately from cache...
                            let (id, x) = self.new_exchange(info.clone());
                            self.ready.push_back(id);
                            self.groups.insert(
                                id,
                                WireGroup {
                                    wire_id: id,
                                    wire_exchange: x.clone(),
                                    key: key.clone(),
                                    request: request.clone(),
                                    revalidating: None,
                                    waiters: vec![Waiter {
                                        exchange: x,
                                        capability: w.capability,
                                    }],
                                    background_swr: false,
                                    shareable: true,
                                    caller_conditional: false,
                                    phase: GroupPhase::Ready {
                                        reply,
                                        at,
                                        remembered: true,
                                    },
                                    invalidates: false,
                                    invalidation_headers: Vec::new(),
                                    from_cache: true,
                                },
                            );
                            // ...and spawn at most one coalesced background conditional revalidation.
                            let already_in_flight = self
                                .wire_index
                                .as_ref()
                                .and_then(|idx| idx.get(&key).copied())
                                .is_some_and(|wid| {
                                    self.groups
                                        .get(&wid)
                                        .is_some_and(|g| matches!(g.phase, GroupPhase::InFlight))
                                });
                            if !already_in_flight {
                                self.next_swr += 1;
                                let mut bg_info = info;
                                bg_info.ticket = SYNTHETIC_TICKET_BIT | self.next_swr;
                                let (bg_id, bg_x) = self.new_exchange(bg_info);
                                let mut bg_req = request;
                                cache::attach_validators(&mut bg_req.headers, &stored);
                                self.wire_index
                                    .get_or_insert_with(|| Box::new(BTreeMap::new()))
                                    .insert(key.clone(), bg_id);
                                self.groups.insert(
                                    bg_id,
                                    WireGroup {
                                        wire_id: bg_id,
                                        wire_exchange: bg_x.clone(),
                                        key,
                                        request: bg_req.clone(),
                                        revalidating: Some(stored),
                                        waiters: Vec::new(),
                                        background_swr: true,
                                        shareable: true,
                                        caller_conditional: false,
                                        phase: GroupPhase::InFlight,
                                        invalidates: false,
                                        invalidation_headers: Vec::new(),
                                        from_cache: false,
                                    },
                                );
                                transport.start(bg_x, &bg_req);
                            }
                            continue;
                        }
                        Lookup::Revalidate(stored) => {
                            revalidating = Some(stored);
                        }
                        Lookup::Miss => {}
                    }
                }

                // 2. Coalesce eligible non-caller-conditional shareable requests onto the newest active WireGroup.
                if is_shareable
                    && !caller_conditional
                    && coalescing_enabled
                    && (!forced || force_joins_seed)
                {
                    if let Some(wire_id) = self
                        .wire_index
                        .as_ref()
                        .and_then(|idx| idx.get(&key).copied())
                    {
                        let can_join = self
                            .groups
                            .get(&wire_id)
                            .is_some_and(|g| matches!(g.phase, GroupPhase::InFlight));
                        if can_join {
                            let (_, waiter_x) = self.new_exchange(info);
                            let group = self.groups.get_mut(&wire_id).unwrap();
                            group.waiters.push(Waiter {
                                exchange: waiter_x,
                                capability: w.capability,
                            });
                            continue;
                        }
                    }
                }

                // 3. Start a new wire exchange.
                let (id, x) = self.new_exchange(info);
                let mut outbound = request.clone();
                if let Some(stored) = &revalidating {
                    cache::attach_validators(&mut outbound.headers, stored);
                }
                if is_shareable && !caller_conditional && coalescing_enabled {
                    self.wire_index
                        .get_or_insert_with(|| Box::new(BTreeMap::new()))
                        .insert(key.clone(), id);
                }
                self.groups.insert(
                    id,
                    WireGroup {
                        wire_id: id,
                        wire_exchange: x.clone(),
                        key,
                        request,
                        revalidating,
                        waiters: vec![Waiter {
                            exchange: x.clone(),
                            capability: w.capability,
                        }],
                        background_swr: false,
                        shareable: is_shareable,
                        caller_conditional,
                        phase: GroupPhase::InFlight,
                        invalidates: false,
                        invalidation_headers: Vec::new(),
                        from_cache: false,
                    },
                );
                transport.start(x, &outbound);
            }
        }
        if !held.is_empty() {
            *already_reported = held.len();
            self.ready.extend(held);
        }
        #[cfg(any(debug_assertions, test))]
        self.assert_invariants();
        verdicts
    }
}
