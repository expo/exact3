//! W1 seeded tests and benchmarks for LLP 1240.001 D1/D2/D3:
//! in-flight GET coalescing, RFC 9111 caching (`304`, `Age`, `no-cache`, `Vary: *`,
//! `stale-while-revalidate`, `must-revalidate`, bounded LRU), and `Loaded::set_now` live clock.
use super::*;
use crate::tests::{Seed, Stub};
use faults::Faults;

#[derive(Default)]
struct SpyWire {
    started: Vec<(Exchange, Request)>,
    aborted: Vec<Exchange>,
}

impl Transport for SpyWire {
    fn start(&mut self, e: Exchange, r: &Request) {
        self.started.push((e, r.clone()));
    }
    fn abort(&mut self, e: &Exchange) {
        self.aborted.push(e.clone());
    }
}

fn resp(status: u16, headers: &[(&str, &str)], body: &str) -> Reply {
    Reply::Response {
        status,
        headers: headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        body: body.as_bytes().to_vec(),
    }
}

fn coalesce_check(seed: Option<Seed>) -> Result<(), String> {
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
    l.state.seed = seed;
    for _ in 0..16 {
        e.ask_with_headers(
            "GET",
            "https://api.example/feed",
            vec![("Accept".into(), "application/json".into())],
            false,
        );
    }
    // Same logical request with different header casing must coalesce too.
    e.ask_with_headers(
        "GET",
        "https://api.example/feed",
        vec![("accept".into(), "application/json".into())],
        false,
    );
    l.pump(&mut e, &mut w, 0);
    if w.started.len() != 1 {
        return Err(format!(
            "expected 1 coalesced wire start, got {}",
            w.started.len()
        ));
    }
    // Cancel 16 of the 17 consumers (including the leader, ticket 1): wire stays alive!
    for ticket in 1..=16 {
        e.cancel_ticket(ticket);
    }
    l.pump(&mut e, &mut w, 0);
    if !w.aborted.is_empty() {
        return Err("wire aborted while consumer 17 was still alive".into());
    }
    let wire_x = w.started[0].0.clone();
    assert_eq!(
        l.complete(
            &wire_x,
            resp(200, &[("Cache-Control", "max-age=60")], "ok"),
            10
        ),
        Verdict::Queued
    );
    let verdicts = l.pump(&mut e, &mut w, 10);
    if verdicts.len() != 1 || verdicts[0].1 != Verdict::Accepted || !verdicts[0].0.same(&wire_x) {
        return Err(format!("unexpected wire verdict: {verdicts:?}"));
    }
    if e.delivered.len() != 1 || e.delivered[0].0 != 17 {
        return Err(format!(
            "expected only waiter 17 delivered, got {:?}",
            e.delivered
        ));
    }
    Ok(())
}

#[test]
fn inflight_get_coalescing_with_independent_leases_and_w1_seed() {
    coalesce_check(None).unwrap();
    let err = coalesce_check(Some(Seed::NoCoalesce)).unwrap_err();
    assert!(
        err.contains("expected 1 coalesced wire start, got 17"),
        "{err}"
    );
}

#[test]
fn cancelling_last_coalesced_waiter_aborts_wire_once() {
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
    e.ask("GET", false);
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 0);
    assert_eq!(w.started.len(), 1);
    e.cancel_ticket(1);
    l.pump(&mut e, &mut w, 0);
    assert!(w.aborted.is_empty());
    e.cancel_ticket(2);
    l.pump(&mut e, &mut w, 0);
    assert_eq!(w.aborted.len(), 1);
}

fn forced_join_check(seed: Option<Seed>) -> Result<(), String> {
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
    l.state.seed = seed;
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 0);
    e.ask("GET", true);
    l.pump(&mut e, &mut w, 1);
    if w.started.len() != 2 {
        return Err(format!(
            "forced GET must not join older flight; started {}",
            w.started.len()
        ));
    }
    // A subsequent non-forced GET joins the newer forced flight, and completing the old
    // flight must NOT clobber the forced flight's wire_index entry.
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 2);
    if w.started.len() != 2 {
        return Err(format!(
            "non-forced GET should join newer forced flight; started {}",
            w.started.len()
        ));
    }
    let old_x = w.started[0].0.clone();
    let forced_x = w.started[1].0.clone();
    // Complete forced refresh FIRST with cacheable "new", then older GET with cacheable "old".
    l.complete(
        &forced_x,
        resp(200, &[("Cache-Control", "max-age=60")], "new"),
        3,
    );
    l.pump(&mut e, &mut w, 3);
    l.complete(
        &old_x,
        resp(200, &[("Cache-Control", "max-age=60")], "old"),
        4,
    );
    l.pump(&mut e, &mut w, 4);
    assert_eq!(e.delivered.len(), 3);
    assert_eq!(e.delivered[0].0, 2);
    assert_eq!(e.delivered[1].0, 3);
    assert_eq!(e.delivered[2].0, 1);
    assert!(matches!(
        &e.delivered[0].1,
        Reply::Response { body, .. } if body == b"new"
    ));
    assert!(matches!(
        &e.delivered[1].1,
        Reply::Response { body, .. } if body == b"new"
    ));
    assert!(matches!(
        &e.delivered[2].1,
        Reply::Response { body, .. } if body == b"old"
    ));
    // A subsequent ordinary GET must serve the newer forced refresh ("new") from cache
    // without starting a third wire exchange.
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 5);
    if w.started.len() != 2 {
        return Err(format!(
            "subsequent GET should hit cache with forced refresh; started {}",
            w.started.len()
        ));
    }
    match &e.delivered.last().unwrap().1 {
        Reply::Response { body, .. } if body == b"new" => {}
        other => {
            return Err(format!(
                "late GET overwrote forced refresh in cache: got {other:?}"
            ))
        }
    }
    Ok(())
}

#[test]
fn forced_get_never_joins_older_flight_and_w1_seed() {
    forced_join_check(None).unwrap();
    let err = forced_join_check(Some(Seed::CoalesceForced)).unwrap_err();
    assert!(err.contains("forced GET must not join"), "{err}");
}

fn status_cacheability_check(seed: Option<Seed>) -> Result<(), String> {
    for bad_status in [206u16, 401, 403, 500, 503] {
        let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
        l.state.seed = seed;
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 0);
        let x = w.started[0].0.clone();
        l.complete(
            &x,
            resp(bad_status, &[("Cache-Control", "max-age=60")], "err"),
            0,
        );
        l.pump(&mut e, &mut w, 0);
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 10);
        if w.started.len() != 2 {
            return Err(format!(
                "non-cacheable status {bad_status} was served from cache"
            ));
        }
    }
    Ok(())
}

#[test]
fn rfc9111_refuses_non_cacheable_and_206_statuses_with_w1_seed() {
    status_cacheability_check(None).unwrap();
    let err = status_cacheability_check(Some(Seed::CacheNon2xx)).unwrap_err();
    assert!(err.contains("206 was served from cache"), "{err}");
}

fn age_and_304_check(seed: Option<Seed>) -> Result<(), String> {
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
    l.state.seed = seed;
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 0);
    let x1 = w.started[0].0.clone();
    // CDN served max-age=60 with Age: 55 -> only 5s (5000ms) remaining!
    l.complete(
        &x1,
        resp(
            200,
            &[
                ("Cache-Control", "max-age=60"),
                ("Age", "55"),
                ("ETag", "W/\"v1\""),
                ("Content-Type", "application/json"),
            ],
            "{\"v\":1}",
        ),
        1000,
    );
    l.pump(&mut e, &mut w, 1000);
    // At t=5999 (4999ms elapsed < 5000ms) -> cache hit!
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 5999);
    if w.started.len() != 1 {
        return Err("expected fresh cache hit before Age-adjusted expiry".into());
    }
    // At t=6000 (5000ms elapsed >= 5000ms) -> stale, sends conditional If-None-Match!
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 6000);
    if w.started.len() != 2 {
        return Err("Age header was ignored: stale response served past max-age - Age".into());
    }
    let (x2, req2) = w.started[1].clone();
    if !req2
        .headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("if-none-match") && v == "W/\"v1\"")
    {
        return Err(format!(
            "missing If-None-Match validator: {:?}",
            req2.headers
        ));
    }
    // 304 Not Modified without Age -> must drop old Age: 55 so fresh TTL is full 60s!
    l.complete(
        &x2,
        resp(
            304,
            &[("Cache-Control", "max-age=60"), ("ETag", "W/\"v1\"")],
            "",
        ),
        6100,
    );
    l.pump(&mut e, &mut w, 6100);
    match &e.delivered.last().unwrap().1 {
        Reply::Response { status, body, .. } if *status == 200 && body == b"{\"v\":1}" => {}
        other => return Err(format!("304 did not synthesize 200 cached body: {other:?}")),
    }
    // At t=20_000 (13.9s after 304): still fresh ONLY if stale Age: 55 was cleared on 304!
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 20_000);
    if w.started.len() != 2 {
        return Err("stale Age header carried forward across 304 Not Modified".into());
    }
    Ok(())
}

#[test]
fn rfc9111_age_subtraction_and_304_revalidation_with_w1_seeds() {
    age_and_304_check(None).unwrap();
    let e1 = age_and_304_check(Some(Seed::IgnoreAge)).unwrap_err();
    assert!(e1.contains("Age header was ignored"), "{e1}");
    let e2 = age_and_304_check(Some(Seed::Stale304Age)).unwrap_err();
    assert!(e2.contains("stale Age header carried forward"), "{e2}");
}

#[test]
fn rfc9111_no_cache_with_etag_revalidates_via_304() {
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 0);
    let x1 = w.started[0].0.clone();
    l.complete(
        &x1,
        resp(
            200,
            &[("Cache-Control", "no-cache"), ("ETag", "\"a\"")],
            "body-a",
        ),
        0,
    );
    l.pump(&mut e, &mut w, 0);
    // Must revalidate (not serve fresh), sending If-None-Match!
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 1);
    assert_eq!(w.started.len(), 2);
    assert!(w.started[1]
        .1
        .headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("if-none-match") && v == "\"a\""));
    let x2 = w.started[1].0.clone();
    l.complete(
        &x2,
        resp(304, &[("Cache-Control", "no-cache"), ("ETag", "\"a\"")], ""),
        2,
    );
    l.pump(&mut e, &mut w, 2);
    assert!(matches!(
        &e.delivered[1].1,
        Reply::Response { status: 200, body, .. } if body == b"body-a"
    ));
}

fn swr_and_must_revalidate_check(seed: Option<Seed>) -> Result<(), String> {
    // Part A: stale-while-revalidate serves in 0ms and fires 1 background refresh with synthetic ticket.
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
    l.state.seed = seed;
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 0);
    let x1 = w.started[0].0.clone();
    l.complete(
        &x1,
        resp(
            200,
            &[
                ("Cache-Control", "max-age=1, stale-while-revalidate=10"),
                ("ETag", "\"e1\""),
            ],
            "v1",
        ),
        0,
    );
    l.pump(&mut e, &mut w, 0);
    // At t=2000ms (past 1s max-age, inside 11s SWR window): immediate cached delivery + 1 bg refresh!
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 2000);
    if e.delivered.len() != 2 {
        return Err("SWR hit did not deliver immediately".into());
    }
    if w.started.len() != 2 {
        return Err("SWR hit did not trigger background revalidation".into());
    }
    let bg_x = w.started[1].0.clone();
    assert!(
        bg_x.info().ticket & crate::core::SYNTHETIC_TICKET_BIT != 0,
        "SWR background ticket must live in disjoint synthetic namespace"
    );
    // A second SWR hit while bg refresh is in flight must NOT spawn a 3rd wire request!
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 2100);
    if w.started.len() != 2 {
        return Err("duplicate background SWR request started".into());
    }
    // Complete background refresh with v2: returns Verdict::Accepted with zero extra Engine::deliver!
    l.complete(
        &bg_x,
        resp(
            200,
            &[("Cache-Control", "max-age=10"), ("ETag", "\"e2\"")],
            "v2",
        ),
        2200,
    );
    let bg_verdicts = l.pump(&mut e, &mut w, 2200);
    assert_eq!(bg_verdicts.len(), 1);
    assert_eq!(bg_verdicts[0].1, Verdict::Accepted);
    assert_eq!(
        e.delivered.len(),
        3,
        "bg SWR must not double-deliver to engine"
    );
    // Next ask gets fresh v2 from cache!
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 2300);
    assert_eq!(w.started.len(), 2);
    assert!(matches!(
        &e.delivered[3].1,
        Reply::Response { status: 200, body, .. } if body == b"v2"
    ));

    // Part B: must-revalidate MUST override stale-while-revalidate.
    let (mut l2, mut e2, mut w2) = (Loader::new(1024), Stub::default(), SpyWire::default());
    l2.state.seed = seed;
    e2.ask("GET", false);
    l2.pump(&mut e2, &mut w2, 0);
    let x = w2.started[0].0.clone();
    l2.complete(
        &x,
        resp(
            200,
            &[(
                "Cache-Control",
                "max-age=1, must-revalidate, stale-while-revalidate=60",
            )],
            "strict",
        ),
        0,
    );
    l2.pump(&mut e2, &mut w2, 0);
    e2.ask("GET", false);
    l2.pump(&mut e2, &mut w2, 2000);
    if e2.delivered.len() != 1 || w2.started.len() != 2 {
        return Err("must-revalidate entry was served stale".into());
    }
    Ok(())
}

#[test]
fn rfc9111_stale_while_revalidate_and_must_revalidate_with_w1_seed() {
    swr_and_must_revalidate_check(None).unwrap();
    let err = swr_and_must_revalidate_check(Some(Seed::IgnoreMustRevalidate)).unwrap_err();
    assert!(
        err.contains("must-revalidate entry was served stale"),
        "{err}"
    );
}

fn vary_star_check(seed: Option<Seed>) -> Result<(), String> {
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
    l.state.seed = seed;
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 0);
    let x = w.started[0].0.clone();
    l.complete(
        &x,
        resp(
            200,
            &[("Cache-Control", "max-age=60"), ("Vary", "*")],
            "secret",
        ),
        0,
    );
    l.pump(&mut e, &mut w, 0);
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 10);
    if w.started.len() != 2 {
        return Err("Vary: * response was reused from cache".into());
    }
    Ok(())
}

#[test]
fn rfc9111_vary_star_never_reused_with_w1_seed() {
    vary_star_check(None).unwrap();
    let err = vary_star_check(Some(Seed::NoVaryStar)).unwrap_err();
    assert!(err.contains("Vary: *"), "{err}");
}

fn bounded_lru_check(seed: Option<Seed>) -> Result<(), String> {
    // 256-byte cache cap; insert 100 entries of ~64 bytes each + touch hot entry repeatedly.
    let mut l = Loader::with_cache_ceiling(1024, 256);
    l.state.seed = seed;
    let (mut e, mut w) = (Stub::default(), SpyWire::default());
    // Prime hot entry /hot
    e.ask_url("GET", "https://api.example/hot", false);
    l.pump(&mut e, &mut w, 0);
    let hx = w.started.last().unwrap().0.clone();
    l.complete(
        &hx,
        resp(200, &[("Cache-Control", "max-age=600")], "HOT-DATA-1234567"),
        0,
    );
    l.pump(&mut e, &mut w, 0);

    for i in 0..50 {
        // Keep touching /hot every iteration so true LRU keeps it resident!
        e.ask_url("GET", "https://api.example/hot", false);
        l.pump(&mut e, &mut w, i * 10);

        let url = format!("https://api.example/item/{i}");
        e.ask_url("GET", &url, false);
        l.pump(&mut e, &mut w, i * 10);
        let x = w.started.last().unwrap().0.clone();
        l.complete(
            &x,
            resp(200, &[("Cache-Control", "max-age=600")], &"x".repeat(48)),
            i * 10,
        );
        l.pump(&mut e, &mut w, i * 10);
    }
    let (_entries, used) = l.state.cache_stats();
    if used > 256 {
        return Err(format!("cache exceeded byte ceiling: {used} > 256"));
    }
    // Verify /hot stayed in cache despite 50 transient items!
    let before = w.started.len();
    e.ask_url("GET", "https://api.example/hot", false);
    l.pump(&mut e, &mut w, 600);
    if w.started.len() != before {
        return Err("hot entry was evicted from LRU cache".into());
    }
    Ok(())
}

#[test]
fn bounded_lru_evicts_cold_entries_retains_hot_and_w1_seed() {
    bounded_lru_check(None).unwrap();
    let err = bounded_lru_check(Some(Seed::UnboundedStore)).unwrap_err();
    assert!(err.contains("cache exceeded byte ceiling"), "{err}");
}

#[test]
fn loaded_live_clock_expires_max_age_and_monotonic_guard_holds() {
    let mut loaded = Loaded::new(Stub::default(), Faults::default(), 1024);
    loaded.engine.ask("GET", false);
    let reqs = loaded.take_work();
    assert_eq!(reqs.len(), 1);
    loaded.set_now(100);
    assert_eq!(
        loaded.deliver(
            &reqs[0].capability,
            resp(200, &[("Cache-Control", "max-age=1")], "v1")
        ),
        Verdict::Accepted
    );
    // Monotonic guard: set_now(50) cannot roll clock back below 100.
    loaded.set_now(50);
    assert_eq!(loaded.now(), 100);

    // At t=500 (< 1100): cache hit (0 new wire requests).
    loaded.set_now(500);
    loaded.engine.ask("GET", false);
    assert!(loaded.take_work().is_empty());

    // At t=1100 (>= 1100): expired! Must emit a new network request.
    loaded.set_now(1100);
    loaded.engine.ask("GET", false);
    let reqs2 = loaded.take_work();
    assert_eq!(
        reqs2.len(),
        1,
        "expired max-age must refetch once live clock advances"
    );
}

#[test]
fn seeded_1240_001_all_loader_mutations_refused() {
    for (name, res) in [
        ("NoCoalesce", coalesce_check(Some(Seed::NoCoalesce))),
        (
            "CoalesceForced",
            forced_join_check(Some(Seed::CoalesceForced)),
        ),
        (
            "CacheNon2xx",
            status_cacheability_check(Some(Seed::CacheNon2xx)),
        ),
        ("IgnoreAge", age_and_304_check(Some(Seed::IgnoreAge))),
        ("Stale304Age", age_and_304_check(Some(Seed::Stale304Age))),
        (
            "IgnoreMustRevalidate",
            swr_and_must_revalidate_check(Some(Seed::IgnoreMustRevalidate)),
        ),
        ("NoVaryStar", vary_star_check(Some(Seed::NoVaryStar))),
        (
            "UnboundedStore",
            bounded_lru_check(Some(Seed::UnboundedStore)),
        ),
    ] {
        assert!(res.is_err(), "W1 seed {name} escaped");
    }
}

#[test]
fn graphql_post_coalesces_caches_revalidates_and_isolates_bodies_1240_004() {
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
    let q_a = br#"{"query":"query P($id:ID!){product(id:$id){title}}","variables":{"id":"1"}}"#;
    let q_b = br#"{"query":"query P($id:ID!){product(id:$id){title}}","variables":{"id":"2"}}"#;
    let hdrs = vec![("Content-Type".into(), "application/json".into())];

    // 1. Two concurrent identical read-only GraphQL POSTs coalesce to 1 wire start.
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        q_a.to_vec(),
        false,
        true,
    );
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        q_a.to_vec(),
        false,
        true,
    );
    // Distinct GraphQL body on the exact same URL starts its own wire call (never collides).
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        q_b.to_vec(),
        false,
        true,
    );
    l.pump(&mut e, &mut w, 0);
    assert_eq!(
        w.started.len(),
        2,
        "two identical POSTs coalesce; distinct body gets its own flight"
    );

    // 2. 200 OK with max-age + ETag + SWR caches under body SHA-256 and delivers to both waiters.
    let xa = w.started[0].0.clone();
    let xb = w.started[1].0.clone();
    l.complete(
        &xa,
        resp(
            200,
            &[
                ("Cache-Control", "max-age=5, stale-while-revalidate=30"),
                ("ETag", "\"prod-1\""),
            ],
            "{\"data\":{\"id\":\"1\"}}",
        ),
        100,
    );
    // 404 on cacheable POST must NOT be heuristically cached (POST allows only 200 | 203).
    l.complete(
        &xb,
        resp(404, &[("Cache-Control", "max-age=60")], "{\"errors\":[]}"),
        100,
    );
    l.pump(&mut e, &mut w, 100);
    assert_eq!(e.delivered.len(), 3);

    // 3. Re-asking q_a at t=1000 hits fresh cache (0 new wire starts); re-asking q_b misses (404 not cached).
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        q_a.to_vec(),
        false,
        true,
    );
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        q_b.to_vec(),
        false,
        true,
    );
    l.pump(&mut e, &mut w, 1000);
    assert_eq!(
        w.started.len(),
        3,
        "q_a must hit fresh cache; q_b 404 must miss"
    );
    assert_eq!(w.started[2].1.body, q_b);

    // 4. Read-only cacheable POST completing on /graphql must NOT invalidate sibling cached query q_a!
    let xb2 = w.started[2].0.clone();
    l.complete(
        &xb2,
        resp(
            203,
            &[("Cache-Control", "max-age=60")],
            "{\"data\":{\"id\":\"2\"}}",
        ),
        1100,
    );
    l.pump(&mut e, &mut w, 1100);
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        q_a.to_vec(),
        false,
        true,
    );
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        q_b.to_vec(),
        false,
        true,
    );
    l.pump(&mut e, &mut w, 1200);
    assert_eq!(
        w.started.len(),
        3,
        "read-only POST must not invalidate sibling queries, and 203 is cached"
    );

    // 5. After max-age expires (t=6000), q_a serves stale-while-revalidate immediately & fires conditional bg 304.
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        q_a.to_vec(),
        false,
        true,
    );
    l.pump(&mut e, &mut w, 6000);
    assert_eq!(w.started.len(), 4);
    assert!(
        w.started[3]
            .1
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("if-none-match") && v == "\"prod-1\""),
        "SWR background revalidation for GraphQL POST must send If-None-Match"
    );
    let bg_x = w.started[3].0.clone();
    l.complete(
        &bg_x,
        resp(
            304,
            &[("Cache-Control", "max-age=60"), ("ETag", "\"prod-1\"")],
            "",
        ),
        6100,
    );
    l.pump(&mut e, &mut w, 6100);
    // Refreshed entry serves fresh again with 0 wire starts.
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        q_a.to_vec(),
        false,
        true,
    );
    l.pump(&mut e, &mut w, 10_000);
    assert_eq!(w.started.len(), 4);

    // 6. Mutation POST (cacheable = false) to /graphql bypasses cache AND invalidates all cached queries at /graphql!
    let mut_body = br#"{"query":"mutation M{updateProduct}"}"#;
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        mut_body.to_vec(),
        false,
        false,
    );
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        mut_body.to_vec(),
        false,
        false,
    );
    l.pump(&mut e, &mut w, 10_100);
    assert_eq!(
        w.started.len(),
        6,
        "non-cacheable mutations must never coalesce"
    );
    let xm1 = w.started[4].0.clone();
    l.complete(
        &xm1,
        resp(200, &[("Cache-Control", "max-age=60")], "{\"data\":{}}"),
        10_200,
    );
    l.pump(&mut e, &mut w, 10_200);
    // Both q_a and q_b at /graphql must now miss cache!
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs.clone(),
        q_a.to_vec(),
        false,
        true,
    );
    e.ask_full(
        "POST",
        "https://shop.example/graphql",
        hdrs,
        q_b.to_vec(),
        false,
        true,
    );
    l.pump(&mut e, &mut w, 10_300);
    assert_eq!(
        w.started.len(),
        8,
        "mutation POST must invalidate all cached GraphQL queries at /graphql"
    );
}

#[test]
fn unsafe_methods_with_cacheable_true_refused_and_caller_conditional_safe_1240_004() {
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());

    // W1 seed: even if a buggy caller marks PUT/DELETE/PATCH/GET-with-body as cacheable = true,
    // loader must refuse to coalesce or cache them.
    for (method, body) in [
        ("PUT", b"{\"x\":1}".as_slice()),
        ("DELETE", b"".as_slice()),
        ("PATCH", b"{\"x\":2}".as_slice()),
        ("GET", b"non-empty-get-body".as_slice()),
    ] {
        let before = w.started.len();
        e.ask_full(
            method,
            "https://api.example/item",
            vec![],
            body.to_vec(),
            false,
            true,
        );
        e.ask_full(
            method,
            "https://api.example/item",
            vec![],
            body.to_vec(),
            false,
            true,
        );
        l.pump(&mut e, &mut w, 0);
        assert_eq!(
            w.started.len(),
            before + 2,
            "{method} must never coalesce even when cacheable=true"
        );
        let x1 = w.started[before].0.clone();
        l.complete(&x1, resp(200, &[("Cache-Control", "max-age=60")], "ok"), 1);
        l.pump(&mut e, &mut w, 1);
        e.ask_full(
            method,
            "https://api.example/item",
            vec![],
            body.to_vec(),
            false,
            true,
        );
        l.pump(&mut e, &mut w, 2);
        assert_eq!(
            w.started.len(),
            before + 3,
            "{method} must never be cached even when cacheable=true"
        );
    }

    // Caller-conditional If-None-Match safety:
    // (a) Must NOT coalesce with a concurrent non-conditional waiter on the same URL.
    let before = w.started.len();
    e.ask_with_headers(
        "GET",
        "https://api.example/feed",
        vec![("If-None-Match".into(), "\"v1\"".into())],
        false,
    );
    e.ask_with_headers("GET", "https://api.example/feed", vec![], false);
    l.pump(&mut e, &mut w, 100);
    assert_eq!(
        w.started.len(),
        before + 2,
        "caller-conditional request must not coalesce with non-conditional waiter"
    );
    // Complete conditional request with 200 OK -> populates validator-free CanonicalKey!
    let x_cond = w.started[before].0.clone();
    let x_plain = w.started[before + 1].0.clone();
    l.complete(
        &x_cond,
        resp(
            200,
            &[("Cache-Control", "max-age=60"), ("ETag", "\"v2\"")],
            "{\"fresh\":2}",
        ),
        110,
    );
    l.complete(
        &x_plain,
        resp(
            200,
            &[("Cache-Control", "max-age=60"), ("ETag", "\"v2\"")],
            "{\"fresh\":2}",
        ),
        110,
    );
    l.pump(&mut e, &mut w, 110);

    // (b) Subsequent non-conditional GET hits the entry stored under validator-free CanonicalKey.
    let before_hit = w.started.len();
    e.ask_with_headers("GET", "https://api.example/feed", vec![], false);
    l.pump(&mut e, &mut w, 120);
    assert_eq!(
        w.started.len(),
        before_hit,
        "subsequent GET must hit validator-free cache entry"
    );

    // (c) A subsequent caller-conditional GET bypasses cache, receives 304, delivers 304 to caller,
    // and MUST NOT evict the cached 200 entry for future non-conditional readers!
    e.ask_with_headers(
        "GET",
        "https://api.example/feed",
        vec![("If-None-Match".into(), "\"v2\"".into())],
        false,
    );
    l.pump(&mut e, &mut w, 130);
    assert_eq!(w.started.len(), before_hit + 1);
    let x_304 = w.started[before_hit].0.clone();
    l.complete(&x_304, resp(304, &[("ETag", "\"v2\"")], ""), 140);
    l.pump(&mut e, &mut w, 140);
    assert!(matches!(
        &e.delivered.last().unwrap().1,
        Reply::Response { status: 304, .. }
    ));
    e.ask_with_headers("GET", "https://api.example/feed", vec![], false);
    l.pump(&mut e, &mut w, 150);
    assert_eq!(
        w.started.len(),
        before_hit + 1,
        "304 on caller-conditional request must not evict cached 200 entry"
    );
}

#[test]
fn late_get_with_no_store_does_not_evict_newer_forced_refresh() {
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 0);
    e.ask("GET", true);
    l.pump(&mut e, &mut w, 1);
    assert_eq!(w.started.len(), 2);
    let old_x = w.started[0].0.clone();
    let forced_x = w.started[1].0.clone();

    l.complete(
        &forced_x,
        resp(200, &[("Cache-Control", "max-age=60")], "new"),
        2,
    );
    l.pump(&mut e, &mut w, 2);
    // Older GET finishes later with no-store: must still deliver to waiter 1,
    // but must NOT evict the newer forced refresh from cache.
    l.complete(
        &old_x,
        resp(200, &[("Cache-Control", "no-store")], "old"),
        3,
    );
    l.pump(&mut e, &mut w, 3);
    assert_eq!(e.delivered.len(), 2);
    assert!(matches!(&e.delivered[1].1, Reply::Response { body, .. } if body == b"old"));

    e.ask("GET", false);
    l.pump(&mut e, &mut w, 4);
    assert_eq!(
        w.started.len(),
        2,
        "newer forced refresh must remain cached"
    );
    assert!(matches!(&e.delivered[2].1, Reply::Response { body, .. } if body == b"new"));
}

#[test]
fn age_exhausting_stale_while_revalidate_never_grants_fresh_stale_window() {
    // (1) Inside fresh: max-age=10, swr=20, Age=5 -> fresh for 5s, stale until 25s.
    {
        let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 0);
        let x1 = w.started[0].0.clone();
        l.complete(
            &x1,
            resp(
                200,
                &[
                    ("Cache-Control", "max-age=10, stale-while-revalidate=20"),
                    ("Age", "5"),
                    ("ETag", "\"v1\""),
                ],
                "v1",
            ),
            0,
        );
        l.pump(&mut e, &mut w, 0);
        // At 4999ms: still fresh (0 new wire starts).
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 4_999);
        assert_eq!(w.started.len(), 1);
        assert_eq!(e.delivered.len(), 2);
        // At 5000ms: stale-while-revalidate (delivers immediately + starts 1 bg refresh).
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 5_000);
        assert_eq!(w.started.len(), 2);
        assert_eq!(e.delivered.len(), 3);
        // At 24_999ms: still in SWR window (delivers immediately, bg already in flight).
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 24_999);
        assert_eq!(e.delivered.len(), 4);
        assert_eq!(w.started.len(), 2);
        // Complete bg refresh with a short non-storable reply to inspect boundary directly below.
    }

    // (2) Inside stale window on arrival: max-age=10, swr=20, Age=15 -> 0s fresh, 15s stale left.
    {
        let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 0);
        let x1 = w.started[0].0.clone();
        l.complete(
            &x1,
            resp(
                200,
                &[
                    ("Cache-Control", "max-age=10, stale-while-revalidate=20"),
                    ("Age", "15"),
                    ("ETag", "\"v1\""),
                ],
                "v1",
            ),
            0,
        );
        l.pump(&mut e, &mut w, 0);
        // At 14_999ms (< 15_000ms remaining): served via SWR immediately.
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 14_999);
        assert_eq!(e.delivered.len(), 2);
        assert_eq!(w.started.len(), 2);
        // Cancel nothing; test exact expiry in a fresh loader at t=15_000ms.
    }
    {
        let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 0);
        let x1 = w.started[0].0.clone();
        l.complete(
            &x1,
            resp(
                200,
                &[
                    ("Cache-Control", "max-age=10, stale-while-revalidate=20"),
                    ("Age", "15"),
                    ("ETag", "\"v1\""),
                ],
                "v1",
            ),
            0,
        );
        l.pump(&mut e, &mut w, 0);
        // At 15_000ms (== remaining stale allowance): must wait for wire, not serve stale.
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 15_000);
        assert_eq!(e.delivered.len(), 1, "expired SWR must wait for wire");
        assert_eq!(w.started.len(), 2);
        assert_eq!(
            w.started[1].0.info().ticket & crate::core::SYNTHETIC_TICKET_BIT,
            0,
            "expired SWR must trigger foreground revalidation, not background SWR"
        );
    }

    // (3) Exact max-age + swr boundary (Age: 30) and far beyond (Age: 100, Age: 120):
    // must NOT deliver cached body immediately at t=1ms; caller waits for foreground wire.
    for (cc, age) in [
        ("max-age=10, stale-while-revalidate=20", "30"),
        ("max-age=10, stale-while-revalidate=20", "120"),
        ("max-age=60, stale-while-revalidate=30", "100"),
    ] {
        let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 0);
        let x1 = w.started[0].0.clone();
        l.complete(
            &x1,
            resp(
                200,
                &[
                    ("Cache-Control", cc),
                    ("Age", age),
                    ("ETag", "\"stale-etag\""),
                ],
                "old-body",
            ),
            0,
        );
        l.pump(&mut e, &mut w, 0);
        assert_eq!(e.delivered.len(), 1);

        e.ask("GET", false);
        l.pump(&mut e, &mut w, 1);
        assert_eq!(
            e.delivered.len(),
            1,
            "exhausted response ({cc}, Age: {age}) must wait for wire instead of serving stale"
        );
        assert_eq!(w.started.len(), 2);
        assert!(
            w.started[1]
                .1
                .headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("if-none-match") && v == "\"stale-etag\""),
            "foreground revalidation should still attach stored ETag"
        );
    }
}

#[test]
fn oversized_mutation_preserves_related_location_and_content_location_invalidations() {
    let (mut l, mut e, mut w) = (Loader::new(16), Stub::default(), SpyWire::default());

    // Cache two target resources.
    for url in ["https://api.example/items/1", "https://api.example/items/2"] {
        e.ask_url("GET", url, false);
        l.pump(&mut e, &mut w, 0);
        let x = w.started.last().unwrap().0.clone();
        l.complete(&x, resp(200, &[("Cache-Control", "max-age=60")], "v1"), 0);
        l.pump(&mut e, &mut w, 0);
    }
    assert_eq!(w.started.len(), 2);

    // POST returning 201 with Location + Content-Location and a 32-byte body (> 16 B bound).
    e.ask_url("POST", "https://api.example/items", false);
    l.pump(&mut e, &mut w, 1);
    let post_x = w.started.last().unwrap().0.clone();
    l.complete(
        &post_x,
        resp(
            201,
            &[
                ("Location", "https://api.example/items/1"),
                ("Content-Location", "/items/2"),
            ],
            &"x".repeat(32),
        ),
        1,
    );
    l.pump(&mut e, &mut w, 1);

    // Caller receives the expected body-ceiling refusal.
    assert!(matches!(
        &e.delivered.last().unwrap().1,
        Reply::Failed {
            kind: exact_engine_api::FailureKind::Refused,
            message
        } if message.contains("body-ceiling") && message.contains("32") && message.contains("16")
    ));

    // Subsequent GETs for both related targets must miss cache and go to the wire.
    e.ask_url("GET", "https://api.example/items/1", false);
    e.ask_url("GET", "https://api.example/items/2", false);
    l.pump(&mut e, &mut w, 2);
    assert_eq!(
        w.started.len(),
        5,
        "oversized 201 mutation must invalidate Location and Content-Location targets"
    );
}

#[test]
fn relative_and_normalized_location_headers_invalidate_same_origin_entries_only() {
    let (mut l, mut e, mut w) = (Loader::new(1024), Stub::default(), SpyWire::default());

    let cached_urls = [
        "https://api.example/items/1",
        "https://api.example/items/nested/2",
        "https://api.example/sibling/3",
        "https://api.example/items/4",
        "https://api.example/items/5",
        "https://other.example/items/1",
    ];
    for url in cached_urls {
        e.ask_url("GET", url, false);
        l.pump(&mut e, &mut w, 0);
        let x = w.started.last().unwrap().0.clone();
        l.complete(
            &x,
            resp(200, &[("Cache-Control", "max-age=60")], "before"),
            0,
        );
        l.pump(&mut e, &mut w, 0);
    }
    let baseline = w.started.len();
    assert_eq!(baseline, cached_urls.len());

    // 1. Root-relative Location (`/items/1`) + cross-origin Content-Location (ignored).
    e.ask_url("POST", "https://api.example/items", false);
    l.pump(&mut e, &mut w, 1);
    let x = w.started.last().unwrap().0.clone();
    l.complete(
        &x,
        resp(
            201,
            &[
                ("Location", "/items/1"),
                ("Content-Location", "https://other.example/items/1"),
            ],
            "ok",
        ),
        1,
    );
    l.pump(&mut e, &mut w, 1);

    // 2. Path-relative Location (`nested/2`) and dot-segment Content-Location (`../sibling/3`).
    e.ask_url("POST", "https://api.example/items/create", false);
    l.pump(&mut e, &mut w, 2);
    let x = w.started.last().unwrap().0.clone();
    l.complete(
        &x,
        resp(
            201,
            &[
                ("Location", "nested/2"),
                ("Content-Location", "../sibling/3"),
            ],
            "ok",
        ),
        2,
    );
    l.pump(&mut e, &mut w, 2);

    // 3. Equivalent hostname casing and default port (`HTTPS://API.EXAMPLE:443/items/4`
    //    and scheme-relative `//Api.Example:443/items/5`).
    e.ask_url("POST", "https://api.example/items", false);
    l.pump(&mut e, &mut w, 3);
    let x = w.started.last().unwrap().0.clone();
    l.complete(
        &x,
        resp(
            200,
            &[
                ("Location", "HTTPS://API.EXAMPLE:443/items/4"),
                ("Content-Location", "//Api.Example:443/items/5"),
            ],
            "ok",
        ),
        3,
    );
    l.pump(&mut e, &mut w, 3);

    let after_mutations = w.started.len();
    // Every same-origin target must miss cache and go to the wire.
    for url in &cached_urls[..5] {
        let before = w.started.len();
        e.ask_url("GET", url, false);
        l.pump(&mut e, &mut w, 4);
        assert_eq!(
            w.started.len(),
            before + 1,
            "same-origin target {url} must be invalidated"
        );
    }
    assert_eq!(w.started.len(), after_mutations + 5);

    // Cross-origin control MUST remain cached (0 new wire starts).
    let before_cross = w.started.len();
    e.ask_url("GET", "https://other.example/items/1", false);
    l.pump(&mut e, &mut w, 4);
    assert_eq!(
        w.started.len(),
        before_cross,
        "cross-origin cached entry must not be invalidated"
    );
}

#[test]
fn lru_eviction_of_many_small_entries_by_large_entry_is_proportional_and_exact() {
    // 500 small entries (~32 B each -> 16_000 B) inside a 20_000 B cache, then one 19_900 B entry
    // that displaces nearly every entry. Victim selection must evict exact LRU order with
    // exactly one pop per evicted victim (O(K log N), not O(N^2)).
    let cap = 20_000;
    let mut l = Loader::with_cache_ceiling(32_768, cap);
    let (mut e, mut w) = (Stub::default(), SpyWire::default());
    let small_count = 500usize;
    for i in 0..small_count {
        let url = format!("https://api.example/small/{i}");
        e.ask_url("GET", &url, false);
        l.pump(&mut e, &mut w, i as u64);
        let x = w.started.last().unwrap().0.clone();
        l.complete(
            &x,
            resp(200, &[("Cache-Control", "max-age=600")], "12345678"),
            i as u64,
        );
        l.pump(&mut e, &mut w, i as u64);
    }
    assert_eq!(l.state.cache_stats().0, small_count);

    // Promote entry #0 to most-recently-used so it must survive while entries 1..499 are evicted first.
    let before_touch = w.started.len();
    e.ask_url("GET", "https://api.example/small/0", false);
    l.pump(&mut e, &mut w, 1000);
    assert_eq!(w.started.len(), before_touch);

    l.state.reset_cache_eviction_steps();

    // Insert one large response leaving room for exactly entry #0 (which is 31 B: "Cache-Control"(13)+"max-age=600"(11)+"12345678"(8) = 32 B).
    let small_entry_bytes = "Cache-Control".len() + "max-age=600".len() + 8;
    let large_body_len = cap - small_entry_bytes - ("Cache-Control".len() + "max-age=600".len());
    e.ask_url("GET", "https://api.example/large", false);
    l.pump(&mut e, &mut w, 1001);
    let lx = w.started.last().unwrap().0.clone();
    l.complete(
        &lx,
        resp(
            200,
            &[("Cache-Control", "max-age=600")],
            &"L".repeat(large_body_len),
        ),
        1001,
    );
    l.pump(&mut e, &mut w, 1001);

    // Exactly 499 cold entries evicted in 499 steps (not ~125,000 quadratic comparisons).
    assert_eq!(l.state.cache_eviction_steps(), small_count - 1);
    assert_eq!(l.state.cache_stats().0, 2);
    assert!(l.state.cache_stats().1 <= cap);

    // Promoted entry #0 and the new large entry are cached; entry #1 (oldest unpromoted) was evicted.
    let before_check = w.started.len();
    e.ask_url("GET", "https://api.example/small/0", false);
    e.ask_url("GET", "https://api.example/large", false);
    l.pump(&mut e, &mut w, 1002);
    assert_eq!(
        w.started.len(),
        before_check,
        "most-recently-used small/0 and large entry must stay resident"
    );
    e.ask_url("GET", "https://api.example/small/1", false);
    l.pump(&mut e, &mut w, 1003);
    assert_eq!(
        w.started.len(),
        before_check + 1,
        "oldest unpromoted small/1 must have been evicted"
    );
}
