#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
mod cases;
mod grouped;
mod nested;
mod owners;
mod prefix;
mod properties;
mod regressions;
mod seeded_tests;
mod tie;

use crate::*;
use cases::*;
use core::fmt::Write;

fn candidates() -> Vec<Box<dyn Spelling>> {
    vec![
        Box::new(Query),
        Box::new(nested::Nested),
        Box::new(prefix::Prefix),
        Box::new(grouped::Grouped),
    ]
}

fn round_trip(codec: &dyn Spelling, table: &Routes, value: &Location) {
    let url = codec.encode(table, value).unwrap();
    let opened = codec.parse(table, &url).unwrap();
    assert_eq!(&opened, value, "URL round trip: {} {url}", codec.name());
    assert_eq!(codec.encode(table, &opened).unwrap(), url);
    // A fresh table and URL are the complete cold-launch inputs.
    let cold = codec.parse(&table.clone(), &url).unwrap();
    assert_eq!(&cold, value, "cold URL round trip");
    let restored = seeded_tests::check_restore(table, value, &value.serialize(table).unwrap());
    for width in [Width::Phone, Width::Wide] {
        let projection = table.project(&opened, width).unwrap();
        let expected: Vec<_> = projection
            .modals
            .iter()
            .rev()
            .chain(projection.columns.iter().rev())
            .flat_map(|pane| pane.stack.iter().rev().cloned())
            .collect();
        let mut remaining = projection;
        let mut visited = Vec::new();
        while let Some(active) = remaining.active().cloned() {
            assert_eq!(remaining.pop(), Some(active.clone()));
            visited.push(active);
            if visited.len() == 1 {
                assert_eq!(remaining, table.cold_back(&opened, width).unwrap());
            }
        }
        assert_eq!(visited, expected);
        assert_eq!(remaining, Projection::default());
        assert_eq!(
            table.project(value, width).unwrap(),
            table.project(&cold, width).unwrap()
        );
        assert_eq!(
            table.project(value, width).unwrap(),
            table.project(&restored, width).unwrap()
        );
    }
}

fn measurements() -> String {
    let mut out = String::new();
    writeln!(
        out,
        "<!-- location-trial:begin -->\n\n### Routes tables (chosen spelling)"
    )
    .unwrap();
    for case in cases() {
        writeln!(out,"\n{}:\n\n| Destination | Pattern | Typed parameters (`!` required) | Allowed placements | Contexts; default | Outlets | Parent | Presentation |\n| --- | --- | --- | --- | --- | --- | --- | --- |",case.name).unwrap();
        for row in case.table.rows() {
            let params = row
                .params
                .iter()
                .map(|p| {
                    format!(
                        "{}:{:?}{}",
                        p.name,
                        p.kind,
                        if p.required { "!" } else { "" }
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                out,
                "| {} | `{}` | {} | {:?} | {:?}; {:?} | {:?} | {:?} | {:?} |",
                row.name,
                row.pattern,
                params,
                row.places,
                row.contexts,
                row.default_context,
                row.outlets,
                row.parent,
                row.presentation
            )
            .unwrap();
        }
    }
    writeln!(out,"\n### Enumerated acceptance states\n\n| Case | State | Chosen canonical URL |\n| --- | --- | --- |").unwrap();
    for case in cases() {
        for (name, value) in &case.states {
            writeln!(
                out,
                "| {} | {} | `{}` |",
                case.name,
                name,
                Query.encode(&case.table, value).unwrap()
            )
            .unwrap();
        }
    }
    writeln!(out,"\n### Measurements\n\n| Candidate | Case | Open | Cold | Restore | Old owners refused (left / returned) | Rows/destination | Extra forms | Ordinary path matcher | Pure phone/columns/modal | Hardest bytes |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |").unwrap();
    for codec in candidates() {
        for case in cases() {
            for (_, v) in &case.states {
                round_trip(codec.as_ref(), &case.table, v);
                owners::measure(&case.table, v);
            }
            let hardest = case
                .states
                .iter()
                .max_by_key(|(_, v)| codec.encode(&case.table, v).unwrap().len())
                .unwrap()
                .1
                .clone();
            let owners = owners::measure(&case.table, &hardest);
            let url = codec.encode(&case.table, &hardest).unwrap();
            let path = url.split('?').next().unwrap();
            // Use the ordinary codec, with no special-path preprocessing, to identify the resource.
            let expected = crate::codec::encode_destination(&case.table, hardest.destination())
                .unwrap()
                .0;
            let plain_path = Query
                .parse(&case.table, path)
                .and_then(|v| {
                    crate::codec::encode_destination(&case.table, v.destination())
                        .map(|(p, _)| p == expected)
                })
                .unwrap_or(false);
            let n = case.states.len();
            writeln!(out,"| {} | {} | {n}/{n} | {n}/{n} | {n}/{n} | {owners}/{owners} / {owners}/{owners} | 1 | {} | {} | yes | {} |",codec.name(),case.name,codec.extra_forms(),if plain_path { "yes" } else { "needs codec" },url.len()).unwrap();
        }
    }
    writeln!(out,"\n### Hardest URLs\n\n| Candidate | Case | Bytes | Canonical URL |\n| --- | --- | --- | --- |").unwrap();
    for codec in candidates() {
        for case in cases() {
            let url = case
                .states
                .iter()
                .map(|(_, v)| codec.encode(&case.table, v).unwrap())
                .max_by_key(String::len)
                .unwrap();
            writeln!(
                out,
                "| {} | {} | {} | `{}` |",
                codec.name(),
                case.name,
                url.len(),
                url
            )
            .unwrap();
        }
    }
    tie::measurements(&mut out);
    writeln!(out, "\n<!-- location-trial:end -->").unwrap();
    out
}

#[test]
fn comparison() {
    let output = measurements();
    println!("{output}");
    let doc = include_str!("../../../llp/1177.006-the-location-value-trial.research.md");
    let start = doc
        .find("<!-- location-trial:begin -->")
        .expect("measurement start");
    let end = doc
        .find("<!-- location-trial:end -->")
        .expect("measurement end")
        + "<!-- location-trial:end -->".len();
    assert_eq!(
        doc[start..end].trim(),
        output.trim(),
        "rerun comparison and update the measured block"
    );
}

#[test]
fn contextual_back_and_three_column_projection() {
    let cases = cases();
    let product = &cases[1];
    let search = &product.states[1].1;
    let category = &product.states[2].1;
    assert_eq!(search.destination(), category.destination());
    assert_eq!(
        product
            .table
            .cold_back(search, Width::Phone)
            .unwrap()
            .active()
            .unwrap()
            .route(),
        "search"
    );
    assert_eq!(
        product
            .table
            .cold_back(category, Width::Phone)
            .unwrap()
            .active()
            .unwrap()
            .route(),
        "category"
    );
    assert_ne!(
        Query.encode(&product.table, search).unwrap(),
        Query.encode(&product.table, category).unwrap()
    );
    let split = &cases[2];
    let value = &split.states.last().unwrap().1;
    let phone = split.table.project(value, Width::Phone).unwrap();
    let wide = split.table.project(value, Width::Wide).unwrap();
    assert_eq!(phone.columns.len(), 1);
    assert_eq!(phone.columns[0].stack.len(), 3);
    assert_eq!(wide.columns.len(), 3);
    assert_eq!(
        phone.columns[0]
            .stack
            .iter()
            .map(Destination::route)
            .collect::<Vec<_>>(),
        vec!["list", "detail", "supplementary"]
    );
    let design = &cases[0];
    let value = &design.states.last().unwrap().1;
    assert_eq!(
        design
            .table
            .project(value, Width::Phone)
            .unwrap()
            .modals
            .len(),
        1
    );
    assert_eq!(
        design
            .table
            .project(value, Width::Wide)
            .unwrap()
            .columns
            .len(),
        3
    );
    // Visit Back may differ from the cold chain without changing the location.
    let visits = VisitHistory {
        visits: vec![product.states[0].1.clone(), search.clone()],
    };
    assert_eq!(visits.visits[visits.visits.len() - 2].context(), None);
    assert_eq!(
        product
            .table
            .cold_back(search, Width::Phone)
            .unwrap()
            .active()
            .unwrap()
            .route(),
        "search"
    );
}
