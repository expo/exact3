//! The account classification requirement on an ordinary start, and its cost law
//! (LLP 1177.010 W10). Workload: `b`, the boots of one program, or the preflight checks of one
//! admitted collection plan. Counted work: computations of the plan's requirement
//! ([`Plan::needs_account_classification`]), each a walk of its resource names, interned strings
//! and fetch declarations. Bound: one for the admitted plan, whatever `b`. A replacement plan is
//! another program, or admitted anew, and computes its own once.
use super::*;
use crate::{DataSource, Program, Runner};
use exact_kernel::Kernel;
use std::path::Path;

struct Data;

impl DataSource for Data {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
}

/// Notes, an ordinary plan whose declared fetches send no credential.
fn notes() -> Plan {
    contract::compile_path(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.contract"),
    )
    .unwrap()
}

fn boot(links: RunnerLinks, program: &Program) {
    Runner::boot_fresh_with_delivery_linked(
        links,
        program,
        Data,
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
}

/// How a host selects a program's links before its boots.
type Select = fn(&Program) -> RunnerLinks;

/// The selection hosts make: [`RunnerLinks::required`] of the program.
fn selected(program: &Program) -> RunnerLinks {
    RunnerLinks::required(program)
}

/// The selection's seed: the requirement computed past the program's cache, as a selection
/// that reads the bare plan does.
fn selected_again(program: &Program) -> RunnerLinks {
    requirements(program, false)
        .links()
        .for_resource_sources(|| program.classify_again())
}

/// The computations of one Notes program's requirement from its link selection by `select`
/// through `b` boots under `requests`.
fn booted(select: Select, requests: &'static RequestLinks, b: usize) -> usize {
    let program = Program::new(notes());
    let links = RunnerLinks {
        requests: Some(requests),
        ..select(&program)
    };
    for _ in 0..b {
        boot(links, &program);
    }
    program.classifications()
}

/// The computations of one admitted collection plan's requirement after `b` preflight checks
/// under the ordinary request link, each of which refuses the account collection.
fn checked(b: usize) -> usize {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../contract/tests/fixtures/account/app.contract");
    let collection = contract::compile_path_collection_mapped(&fixture)
        .unwrap()
        .plan;
    let links = RunnerLinks {
        requests: Some(&RequestLinks::ORDINARY),
        ..RunnerLinks::ALL
    };
    for _ in 0..b {
        assert_eq!(links.check_units(&collection), Err(UNCLASSIFIED.into()));
    }
    collection.classifications()
}

/// The law: one computation for the admitted plan, from its link selection by `select` through
/// 1 and through 8 boots under `requests`, else the counts.
fn law(select: Select, requests: &'static RequestLinks) -> Result<(), [usize; 2]> {
    let started = std::time::Instant::now();
    let counts = [1, 8].map(|b| booted(select, requests, b));
    eprintln!(
        "1 and 8 boots: {counts:?} computations, {:?}",
        started.elapsed()
    );
    match counts {
        [1, 1] => Ok(()),
        counts => Err(counts),
    }
}

#[test]
fn an_admitted_plan_is_classified_once_at_1_and_8_starts() {
    let request = RunnerLinks::required(&notes()).requests.unwrap();
    assert!(
        !request.classifies_accounts(),
        "Notes boots with the ordinary request link"
    );
    assert_eq!(law(selected, &RequestLinks::ORDINARY), Ok(()));
    assert_eq!([1, 8].map(checked), [1, 1]);
}

#[test]
fn link_selection_computes_the_program_requirement_its_boots_read() {
    let program = Program::new(notes());
    let links = RunnerLinks::required(&program);
    assert_eq!(program.classifications(), 1, "selection fills the cache");
    boot(links, &program);
    boot(links, &program);
    assert_eq!(program.classifications(), 1, "the boots read it");
}

#[test]
fn the_classification_law_refuses_a_boot_that_classifies_again() {
    // Selection computes it once; each boot computes it again in its check.
    assert_eq!(law(selected, &RequestLinks::RECOMPUTING), Err([2, 9]));
}

#[test]
fn the_classification_law_refuses_a_selection_past_the_cache() {
    // Selection computes it past the cache; the first boot then fills the cache.
    assert_eq!(law(selected_again, &RequestLinks::ORDINARY), Err([2, 2]));
}

#[test]
fn a_replacement_program_computes_its_own_and_an_admitted_one_none() {
    let links = RunnerLinks::required(&notes());
    let (first, replacement) = (Program::new(notes()), Program::new(notes()));
    boot(links, &first);
    boot(links, &replacement);
    assert_eq!(
        [first.classifications(), replacement.classifications()],
        [1, 1]
    );
    // An origin's boot reads what the admission of its plan computed.
    let admitted = Program::admitted(notes(), false);
    boot(links, &admitted);
    boot(links, &admitted);
    assert_eq!(admitted.classifications(), 0);
}
