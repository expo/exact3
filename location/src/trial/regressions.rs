use super::*;
use alloc::collections::BTreeMap;
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

fn pane(address: &[&str], stack: Vec<Destination>) -> Pane {
    Pane {
        address: address.iter().map(|s| (*s).into()).collect(),
        stack,
    }
}
fn back_sequence(
    table: &Routes,
    value: &Location,
    width: Width,
    expected: Projection,
    order: Vec<Destination>,
) {
    super::seeded_tests::back_sequence(
        table.project(value, width).unwrap(),
        expected,
        table.cold_back(value, width).unwrap(),
        order,
    );
}

#[test]
fn complete_cold_projections_and_back_to_empty() {
    let table = design();
    let document = dest(&table, "document", &[("document", text("a"))]);
    let inspector = dest(&table, "inspector", &[("document", text("a"))]);
    let cold = table.open("/documents/a/inspect").unwrap();
    back_sequence(
        &table,
        &cold,
        Width::Phone,
        Projection {
            columns: vec![pane(&[], vec![document.clone()])],
            modals: vec![pane(&[], vec![inspector.clone()])],
        },
        vec![inspector.clone(), document.clone()],
    );
    back_sequence(
        &table,
        &cold,
        Width::Wide,
        Projection {
            columns: vec![
                pane(&[], vec![document.clone()]),
                pane(&[], vec![inspector.clone()]),
            ],
            modals: vec![],
        },
        vec![inspector, document],
    );
    let cases = cases();
    let pair = &cases[0].states[2].1;
    let first = pair.destination().clone();
    let second = pair.outlets()["secondary"].destination().clone();
    for width in [Width::Phone, Width::Wide] {
        let columns = if width == Width::Phone {
            vec![pane(&[], vec![first.clone(), second.clone()])]
        } else {
            vec![
                pane(&[], vec![first.clone()]),
                pane(&["secondary"], vec![second.clone()]),
            ]
        };
        let cold = table.open(&table.url(pair).unwrap()).unwrap();
        back_sequence(
            &table,
            &cold,
            width,
            Projection {
                columns,
                modals: vec![],
            },
            vec![second.clone(), first.clone()],
        );
    }
    // The inspector's declared parent sits below its modal even when it is an outlet.
    let value = &cases[0].states[4].1;
    let inspect = value.outlets()["inspector"].destination().clone();
    let parent = dest(
        &table,
        "document",
        &[
            ("document", text("checkout")),
            ("selection", Parameter::Uint(19)),
        ],
    );
    back_sequence(
        &table,
        value,
        Width::Phone,
        Projection {
            columns: vec![pane(
                &[],
                vec![first.clone(), parent.clone(), second.clone()],
            )],
            modals: vec![pane(&["inspector"], vec![inspect.clone()])],
        },
        vec![
            inspect.clone(),
            second.clone(),
            parent.clone(),
            first.clone(),
        ],
    );
    back_sequence(
        &table,
        value,
        Width::Wide,
        Projection {
            columns: vec![
                pane(&[], vec![first.clone()]),
                pane(&["inspector"], vec![parent.clone(), inspect.clone()]),
                pane(&["secondary"], vec![second.clone()]),
            ],
            modals: vec![],
        },
        vec![second, inspect, parent, first],
    );
}

#[test]
fn inherited_path_constraints_and_root_placement_are_checked_on_acceptance() {
    static PARAMS: &[Param] = &[Param {
        name: "id",
        kind: Kind::Text,
        required: true,
    }];
    let mut parent = design().rows()[0].clone();
    parent.name = "parent";
    parent.pattern = "/parents/:id";
    parent.params = PARAMS;
    let mut child = parent.clone();
    child.name = "child";
    child.pattern = "/child";
    child.parent = Some("parent");
    let table = Routes::new(Box::leak(vec![parent, child].into_boxed_slice())).unwrap();
    for id in ["a%2Fb", "a%5Cb", ".", "..", ""] {
        assert_eq!(
            table.open(&format!("/child?id={id}")).unwrap_err().reason,
            Reason::Type
        );
        let d = table
            .destination(
                "child",
                BTreeMap::from([("id".into(), text(&crate::codec::unescape(id).unwrap()))]),
            )
            .unwrap();
        assert_eq!(
            table
                .location(d.clone(), None, BTreeMap::new())
                .unwrap_err()
                .reason,
            Reason::Type
        );
        // The independent restore reader must reject the same invalid parent argument.
        let v = Location {
            destination: d,
            context: None,
            outlets: BTreeMap::new(),
            fragment: None,
        };
        let mut rows = table.rows().to_vec();
        rows[1].parent = None;
        let storage_table = Routes::new(Box::leak(rows.into_boxed_slice())).unwrap();
        assert_eq!(
            table
                .restore(&v.serialize(&storage_table).unwrap())
                .unwrap_err()
                .reason,
            Reason::Type
        );
    }
    for id in ["a", "a%3Fb", "%C3%A9"] {
        let v = table.open(&format!("/child?id={id}")).unwrap();
        for width in [Width::Phone, Width::Wide] {
            table.project(&v, width).unwrap();
        }
    }
    let mut only = design().rows()[0].clone();
    only.places = &[Place::Context];
    let table = Routes::new(Box::leak(vec![only].into_boxed_slice())).unwrap();
    let d = table.destination("workbench", BTreeMap::new()).unwrap();
    assert_eq!(
        table.location(d, None, BTreeMap::new()).unwrap_err().reason,
        Reason::Placement
    );
}

#[test]
fn modal_ancestors_split_chains_at_each_presentation_boundary() {
    let mut rows = design().rows().to_vec();
    rows[1].parent = Some("workbench");
    rows[1].presentation = Presentation::Modal;
    let table = Routes::new(Box::leak(rows.into_boxed_slice())).unwrap();
    let value = table.open("/documents/a/inspect").unwrap();
    let workbench = dest(&table, "workbench", &[]);
    let document = dest(&table, "document", &[("document", text("a"))]);
    let inspector = value.destination().clone();
    for width in [Width::Phone, Width::Wide] {
        let modals = if width == Width::Phone {
            vec![
                pane(&[], vec![document.clone()]),
                pane(&[], vec![inspector.clone()]),
            ]
        } else {
            vec![pane(&[], vec![document.clone(), inspector.clone()])]
        };
        back_sequence(
            &table,
            &value,
            width,
            Projection {
                columns: vec![pane(&[], vec![workbench.clone()])],
                modals,
            },
            vec![inspector.clone(), document.clone(), workbench.clone()],
        );
    }
}
#[test]
fn accepted_queries_satisfy_all_inherited_path_constraints() {
    let mut rows = split().rows().to_vec();
    rows[2].pattern = "/child";
    let table = Routes::new(Box::leak(rows.into_boxed_slice())).unwrap();
    let mut seed = 0x8a17_9c42_1b37_ee91_u64;
    let atoms = ["a", "/", "\\", ".", "..", "", "é", "?", "🧭"];
    for _ in 0..1024 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let id = atoms[seed as usize % atoms.len()];
        let url = format!("/child?list={}&item={seed}", crate::codec::escape(id));
        if let Ok(value) = table.open(&url) {
            round_trip(&Query, &table, &value);
        } else {
            assert_eq!(table.open(&url).unwrap_err().reason, Reason::Type);
        }
    }
}
