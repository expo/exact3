use super::*;
use crate::{world::World, Options};
use exact_core_engine::{Compiled, CoreEngine};
use exact_session_verify_api::Merge;
use std::time::Instant;

fn cold_open_law(seed: Option<Seed>) -> Result<(), String> {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/apps/url-round-trip/app.contract");
    let compiled = Compiled::new(&app)?;
    let plan = compiled.plan();
    let projection = Projection::new(plan)?;
    let journal = crate::child::Journal::default();
    let context = walk::Context::new("nav", &journal, &projection, plan);
    let mut failures = vec![];
    for budget in [1, 8] {
        let mut world = World::new(None);
        let options = Options { budget, merge: Merge::Path, seed, ..Options::default() };
        let make = || CoreEngine::compiled(&compiled, crate::SESSION);
        let t = Instant::now();
        let w = walk::walk(&make, &mut world, &["/".into()], &context, &options)?;
        let states = w.walked.states;
        let opens = w.urls.opens;
        let projections = w.urls.projections;
        println!(
            "{states} states, {opens} cold opens, {projections} router projections in {:?}",
            t.elapsed()
        );
        if states != budget || opens != states || projections != 2 * states {
            failures.push(format!("{states} states, {opens} cold opens, {projections} projections, expected {budget} opens and {}", 2 * budget));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

#[test]
fn each_reached_state_has_one_cold_open() {
    cold_open_law(None).unwrap();
}

#[test]
fn seeded_extra_cold_open_is_refused_at_both_sizes() {
    assert_eq!(
        cold_open_law(Some(Seed::UrlExtraOpen)).unwrap_err(),
        "1 states, 2 cold opens, 2 projections, expected 1 opens and 2; 8 states, 16 cold opens, 16 projections, expected 8 opens and 16"
    );
}
