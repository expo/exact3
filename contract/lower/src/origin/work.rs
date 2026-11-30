//! Count visits in the selected descriptor's preparation, lowering and encoding.

use super::Origin;
use crate::{entry::lower_origin, tags, CaptureSites, LoweredPlan};
use exact_plan::collection::{Admission, CollectionPlan};
use std::{fmt::Write, time::Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Work {
    pub declaration: u32,
    pub schema_fields: u32,
    pub bounded_sites: u32,
    pub argument_fields: u32,
    pub status_slots: u32,
    pub status_reads: u32,
    pub window: u32,
    pub sites: u32,
    pub encodes: u32,
}

fn source(controls: u32) -> String {
    let mut source = String::from(
        "shape Entry\n  id: string\n  title: string\ncollection entries: Entry key id origin\n  order (id)\ncomponent App\n",
    );
    for i in 0..controls {
        writeln!(
            source,
            "  action edit{i}\n    write result{i} = entries.add(Entry(title=\"{i}\"))"
        )
        .unwrap();
    }
    source += "  view\n    column\n";
    for i in 0..controls {
        writeln!(
            source,
            "      button \"Edit\" press=edit{i} disabled=pending(result{i})"
        )
        .unwrap();
    }
    source += "      list virtualized=true height=384 estimated-item-height=48\n        for row in entries\n          row height=48\n            text row.title\n";
    source
}

fn visits(controls: u32, passes: u32) -> Work {
    let file = contract_syntax::parse(&source(controls)).unwrap();
    let checked = contract_types::check(&file, tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let start = Instant::now();
    let mut work = Work::default();
    for _ in 0..passes {
        let mut origin = Origin::new(&file).unwrap().unwrap();
        origin.work = work;
        let (LoweredPlan::Collection(plan, bytes), _) =
            lower_origin(&checked, &analysis, None, CaptureSites::None, &mut origin).unwrap()
        else {
            panic!("the generated controls must select a collection plan");
        };
        assert_eq!(plan.declaration().sites.len(), controls as usize);
        assert_eq!(
            CollectionPlan::decode(&bytes, Admission::Open).unwrap(),
            plan
        );
        work = origin.work;
    }
    println!(
        "controls={controls}, passes={passes}, {work:?}, {:?}",
        start.elapsed()
    );
    work
}

fn within_descriptor_bound(work: Work, controls: u32) -> bool {
    work == Work {
        declaration: 1,
        schema_fields: 2,
        bounded_sites: controls,
        argument_fields: controls,
        status_slots: 3 + 2 * controls,
        status_reads: controls,
        window: 1,
        sites: controls,
        encodes: 1,
    }
}

#[test]
fn selected_descriptor_visits_each_row_once() {
    for controls in [32, 256] {
        assert!(within_descriptor_bound(visits(controls, 1), controls));
    }
    let file = contract_syntax::parse("component Hello\n  view\n    text \"Hello\"\n").unwrap();
    let checked = contract_types::check(&file, tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    assert!(matches!(
        super::super::lower_with_collection_port(&checked, &analysis, None).unwrap(),
        LoweredPlan::Ordinary(_)
    ));
    assert!(Origin::new(&file).unwrap().is_none());
    println!("Hello has no selected declaration or descriptor pass");
}

#[test]
fn seeded_repeated_descriptor_pass_exceeds_the_same_bound() {
    for controls in [32, 256] {
        assert!(!within_descriptor_bound(visits(controls, 2), controls));
    }
}
