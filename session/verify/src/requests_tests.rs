use super::*;
use crate::{child::Journal, replay, urls::Projection, Options};
use exact_engine_api::Reply;
use exact_session::Compiled;
use std::time::Instant;

fn failure_law(seed: Option<Seed>) -> Result<(), String> {
    let mut errors = vec![];
    for requests in [1, 8] {
        let dir = replay::Dir(replay::fresh()?);
        let app = dir.0.join("app.contract");
        let mut text = String::from("shape Item\n  title: string\n\nsource load(id: string) as shape Item\n  url \"https://fixture.example/{id}\"\n\ncomponent Requests\n");
        for n in 0..requests {
            text += &format!("  resource item{n} = load(\"{n}\") as shape Item else empty()\n");
        }
        text += "  view\n    column\n";
        for n in 0..requests {
            text += &format!("      text `${{failed(item{n})}}`\n");
        }
        std::fs::write(&app, text).map_err(|e| e.to_string())?;
        let compiled = Compiled::new(&app)?;
        let plan = compiled.plan();
        let projection = Projection::new(plan)?;
        let journal = Journal::default();
        let context = walk::Context::new("", &journal, &projection, plan);
        let opts = Options { depth: 0, budget: 1, seed, ..Options::default() };
        let make = || compiled.engine(crate::SESSION);
        let start = Instant::now();
        let walk = walk::walk(&make, &mut World::new(None), &["/".into()], &context, &opts)?;
        let w = &walk.requests;
        let actual = (w.requests, w.forks, w.replayed_inputs, w.outcomes);
        let bound = 5 * requests;
        let expected = (requests, bound, bound, bound);
        println!(
            "HTTP releases, forks, replayed inputs and deliveries {actual:?}, {:?} elapsed",
            start.elapsed()
        );
        if actual != expected || !w.candidates.is_empty() || w.gap.is_some() {
            errors.push(format!("expected {expected:?}, counted {actual:?}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

#[test]
fn failure_work_is_bounded_by_releases_and_the_length_of_their_paths() {
    failure_law(None).unwrap();
}

#[test]
fn seeded_extra_failure_is_refused_at_both_sizes() {
    assert_eq!(
        failure_law(Some(Seed::RequestExtraFailure)).unwrap_err(),
        "expected (1, 5, 5, 5), counted (1, 6, 6, 6); expected (8, 40, 40, 40), counted (8, 48, 48, 48)"
    );
}

// For N independent calls from one open: 3N probe forks, 3N opens and 3N
// injected deliveries. The first batch is held, so there are no carrier
// deliveries in these replays, irrespective of the size of that batch.
fn app_failure_law(seed: Option<Seed>, dependent: bool) -> Result<(), String> {
    let mut errors = vec![];
    for calls in [1, 8] {
        let dir = replay::Dir(replay::fresh()?);
        let app = dir.0.join("app.contract");
        let mut text = String::from("shape Item\n  title: string\n\ncomponent Calls\n");
        for n in 0..calls {
            if dependent {
                text += &format!("  resource first{n} = load(\"{n}\") as shape Item else empty(title=\"Pending\")\n");
                text += &format!(
                    "  resource item{n} = load(first{n}.title) as shape Item else empty()\n"
                );
            } else {
                text += &format!("  resource item{n} = load(\"{n}\") as shape Item else empty()\n");
            }
        }
        text += "  view\n    column\n";
        for n in 0..calls {
            if dependent {
                text += &format!("      text `${{failed(first{n})}}`\n");
            }
            text += &format!("      text `${{failed(item{n})}}`\n");
        }
        std::fs::write(&app, text).map_err(|e| e.to_string())?;
        let compiled = Compiled::new(&app)?;
        let plan = compiled.plan();
        let projection = Projection::new(plan)?;
        let journal = Journal::default();
        let ctx = walk::Context::new("", &journal, &projection, plan);
        let opts = Options { depth: 0, budget: 1, seed, ..Options::default() };
        let make = || compiled.calling::<exact_engine_calls::AppSources>(crate::SESSION);
        let answer = |_: &str, _: &[u8]| {
            Reply::Called(Ok(
                exact_plan::Value::record(vec![exact_plan::Value::from("Loaded")]).to_bytes()
            ))
        };
        let start = Instant::now();
        let walked =
            walk::walk(&make, &mut World::new(Some(Box::new(answer))), &["/".into()], &ctx, &opts)?;
        let checks = &walked.requests;
        let claim = checks.claim(
            &walked,
            &|_, _| Err("the passing fixture needs no replay".into()),
            &dir.0,
            exact_session::built_carrier(),
            &ctx,
            true,
        );
        // Each dependent pair releases two calls on open and one after the first answer.
        // Reaching that final release in a probe processes the initial batch of 2N replies.
        let (releases, carrier) =
            if dependent { (3 * calls, 6 * calls * calls) } else { (calls, 0) };
        let bound = 3 * releases;
        let expected = format!(
            "{bound} app-call failure outcomes delivered for {releases} live app-call releases"
        );
        let actual = (checks.app.work, checks.app.outcomes);
        let counts = ((bound, bound, carrier), bound);
        println!(
            "{releases} releases: {actual:?} (forks, opens, carrier deliveries; failures), {:?}",
            start.elapsed()
        );
        if claim.verdict() != "held" || !claim.to_string().contains(&expected) || actual != counts {
            errors.push(format!("expected {counts:?}; counted {actual:?}; {claim}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

#[test]
fn app_call_failure_work_is_bounded_by_releases() {
    app_failure_law(None, false).unwrap();
    app_failure_law(None, true).unwrap();
}

#[test]
fn seeded_an_extra_app_call_failure_is_refused() {
    let why = app_failure_law(Some(Seed::CallExtraFailure), false).unwrap_err();
    assert!(why.contains("expected ((3, 3, 0), 3); counted ((4, 4, 0), 4)"), "{why}");
    assert!(why.contains("expected ((24, 24, 0), 24); counted ((32, 32, 0), 32)"), "{why}");
    println!("{why}");
}

#[test]
fn seeded_skipping_live_calls_cancelled_by_later_replies_is_refused() {
    let why = app_failure_law(Some(Seed::CallSkipsLaterCancelled), true).unwrap_err();
    assert!(why.contains("expected ((9, 9, 6), 9); counted ((6, 6, 6), 6)"), "{why}");
    assert!(why.contains("expected ((72, 72, 384), 72); counted ((48, 48, 384), 48)"), "{why}");
    println!("{why}");
}

// At most one prefix replay per admitted failure candidate, followed by
// at most one fresh test replay if that prefix reaches the expected state.
fn witness_work(seed: Option<Seed>) -> Result<(), String> {
    let mut errors = vec![];
    for releases in [1, 8] {
        let dir = replay::Dir(replay::fresh()?);
        let app = dir.0.join("app.contract");
        let mut text = String::from("shape Item\n  title: string\n\nsource load(id: string) as shape Item\n  url \"https://fixture.example/{id}\"\n\ncomponent Requests\n");
        for n in 0..releases {
            text += &format!("  resource item{n} = load(\"{n}\") as shape Item else empty()\n");
        }
        text += "  view\n    column\n";
        for n in 0..releases {
            text += &format!(
                "      if item{n}.title == \"Loaded\"\n        if failed(item{n})\n          text \"Failed\" testId=\"failure{n}\"\n"
            );
        }
        std::fs::write(&app, text).map_err(|e| e.to_string())?;
        let compiled = Compiled::new(&app)?;
        let plan = compiled.plan();
        let projection = Projection::new(plan)?;
        let journal = Journal::default();
        let ctx = walk::Context::new("", &journal, &projection, plan);
        let options = Options { depth: 0, budget: 1, seed, ..Options::default() };
        let make = || compiled.engine(crate::SESSION);
        let timer = Instant::now();
        let walked = walk::walk(&make, &mut World::new(None), &["/".into()], &ctx, &options)?;
        let checks = &walked.requests;
        let attempts = std::cell::Cell::new(0);
        let prefix = |_: &[walk::Input], _: bool| {
            attempts.set(attempts.get() + 1);
            Err("the fixture refuses the prefix replay".into())
        };
        let claim =
            checks.claim(&walked, &prefix, &dir.0, exact_session::built_carrier(), &ctx, false);
        let actual = (checks.outcomes, checks.candidates.len() as u64, attempts.get());
        let expected = (5 * releases, 5 * releases, 5 * releases);
        println!(
            "{releases} releases: {actual:?} (deliveries, candidates, prefix replays), {:?}",
            timer.elapsed()
        );
        if actual != expected
            || claim.verdict() != "unknown"
            || !claim.to_string().contains("fixture refuses the prefix replay")
        {
            errors.push(format!("expected {expected:?}; counted {actual:?}; {claim}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

#[test]
fn failure_witness_work_is_bounded_by_candidates() {
    witness_work(None).unwrap();
}

#[test]
fn seeded_a_second_replay_of_the_same_failure_witness_is_refused() {
    let why = witness_work(Some(Seed::RequestExtraWitness)).unwrap_err();
    assert!(why.contains("expected (5, 5, 5); counted (5, 5, 10)"), "{why}");
    assert!(why.contains("expected (40, 40, 40); counted (40, 40, 80)"), "{why}");
    println!("{why}");
}

#[test]
fn a_spent_commit_refusal_completes_the_http_probes() {
    use exact_session::built_carrier;

    let dir = replay::Dir(replay::fresh().unwrap());
    let app = dir.0.join("app.contract");
    std::fs::write(&app, include_str!("../../tests/refused-reply.contract")).unwrap();
    let compiled = Compiled::new(&app).unwrap();
    let plan = compiled.plan();
    let projection = Projection::new(plan).unwrap();
    let journal = Journal::default();
    let ctx = walk::Context::new("", &journal, &projection, plan);
    let options = Options { depth: 1, budget: 1, ..Options::default() };
    let make = || compiled.engine(crate::SESSION);
    let walked = walk::walk(&make, &mut World::new(None), &["/".into()], &ctx, &options).unwrap();
    let results = walked.results.claim(&walked.walked, &dir.0, built_carrier(), &ctx, false);
    assert_eq!(
        (walked.requests.outcomes, walked.requests.gap.is_none(), results.verdict()),
        (5, true, "held"),
        "failure gap {:?}; result probe {results}",
        walked.requests.gap
    );
}

#[test]
fn a_spent_commit_refusal_completes_the_app_call_probes() {
    let dir = replay::Dir(replay::fresh().unwrap());
    let app = dir.0.join("app.contract");
    let source = include_str!("../../tests/refused-reply.contract");
    let fetch = "source load() as shape Item\n  url \"https://fixture.example/item\"\n\n";
    assert_eq!(source.matches(fetch).count(), 1);
    let source = source.replacen(fetch, "", 1);
    std::fs::write(&app, source).unwrap();
    let compiled = Compiled::new(&app).unwrap();
    let plan = compiled.plan();
    let projection = Projection::new(plan).unwrap();
    let journal = Journal::default();
    let ctx = walk::Context::new("", &journal, &projection, plan);
    let options = Options { depth: 1, budget: 1, ..Options::default() };
    let make = || compiled.calling::<exact_engine_calls::AppSources>(crate::SESSION);
    let answer = |_: &str, _: &[u8]| {
        Reply::Called(Ok(
            exact_plan::Value::record(vec![exact_plan::Value::from("Loaded")]).to_bytes()
        ))
    };
    let walked =
        walk::walk(&make, &mut World::new(Some(Box::new(answer))), &["/".into()], &ctx, &options)
            .unwrap();
    let requests = &walked.requests.app;
    let results = &walked.results.app;
    assert_eq!(
        (requests.outcomes, requests.gap.is_none(), results.gap.is_none()),
        (3, true, true),
        "failure gap {:?}; ordering gap {:?}",
        requests.gap,
        results.gap
    );
    assert!(results.coverage().starts_with("1 app-call schedules, 1 late, 1 duplicate"));
    assert!(results.violation.is_none(), "{:?}", results.violation);
}
