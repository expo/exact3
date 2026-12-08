//! Acceptance A: the notes slice over a client of a session on a Unix socket holds exactly
//! as it does over the interim engine directly. The seeds of the transport live here too.
mod support;

use exact_engine_slice::Report;
use exact_session::client::Client;
use std::path::Path;
use support::{copy_app, proxy, Scratch, Seed};

/// Each step's name, whether it holds, and the observations that failed.
fn outcomes(report: &Report) -> Vec<(String, bool, Vec<String>)> {
    let names = |o: &exact_engine_slice::Outcome| o.failed.iter().map(|f| f.0.clone()).collect();
    report
        .0
        .iter()
        .map(|o| (o.name.clone(), o.holds, names(o)))
        .collect()
}

fn session(scratch: &Scratch, app: &Path, seed: Option<Seed>) -> Client {
    let backend = scratch.0.join("s");
    let backend = scratch.start_with("s", exact_session::core_engine_for(app, &backend));
    let front = if let Some(seed) = seed {
        let front = scratch.0.join("front");
        proxy(&front, &backend, seed);
        front
    } else {
        backend
    };
    Client::connect(&front).unwrap()
}

#[test]
fn notes_slice() {
    let scratch = Scratch::new("slice");
    let direct_app = scratch.0.join("direct");
    let served_app = scratch.0.join("served");
    copy_app(&direct_app);
    copy_app(&served_app);
    let mut interim = exact_session::core_engine(&direct_app).expect("the notes app compiles");
    let direct = exact_engine_slice::run(&mut interim, &direct_app).expect("slice.toml reads");
    let mut client = session(&scratch, &served_app, None);
    let report = exact_engine_slice::run(&mut client, &served_app).expect("slice.toml reads");
    support::print(&report);
    let failures = report.failures();
    assert!(failures.is_empty(), "{failures:#?}");
    assert_eq!(outcomes(&report), outcomes(&direct));
    assert_eq!(client.refusals(), []);
    let holding = report.0.iter().filter(|o| o.failed.is_empty()).count();
    assert_eq!((holding, report.0.len() - holding), (45, 1));
}

/// The carrier delivers a post after the request behind it: the session refuses the
/// request that arrives early, and the step that posted both fails where it posts.
#[test]
fn seeded_the_transport_delivers_two_requests_out_of_order() {
    let scratch = Scratch::new("reorder");
    let app = scratch.0.join("served");
    copy_app(&app);
    let mut client = session(&scratch, &app, Some(Seed::Reorders));
    let report = exact_engine_slice::run(&mut client, &app).expect("slice.toml reads");
    let wrong: Vec<_> = report.0.iter().filter(|o| o.wrong().is_some()).collect();
    assert_eq!(
        wrong
            .first()
            .map(|o| (o.name.as_str(), o.failed[0].0.as_str())),
        Some(("type and save, posted together, run in order", "do"))
    );
    let codes: Vec<_> = client.refusals().iter().map(|r| r.code).collect();
    assert!(
        codes.contains(&exact_session_api::Code::OutOfOrder),
        "{codes:?}"
    );
}
