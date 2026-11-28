//! What the core admits of the measured plans: the E18 Rows plan and Hello whole, Notes
//! only with its unadmitted constructs cut out, and neither the widened Rows fixture nor
//! the window exchange's virtualized list yet. The products' plans are the measured ones.
//! When a key is admitted this fails, and the cut it names is retired.
use exact_core_cost::*;

fn keys(bytes: &[u8]) -> Vec<String> {
    missing(&decode(bytes))
        .into_iter()
        .map(|(k, _)| k)
        .collect()
}

/// `engine/cost`'s window exchange: its widened Rows fixture in a virtualized list, as
/// that crate's own source rewrite makes it, the row loop matched exactly once.
fn window_plan() -> Vec<u8> {
    let src = include_str!("../../cost/fixtures/rows.contract");
    let column = "      column\n        for";
    assert_eq!(src.matches(column).count(), 1);
    let list = "      list testId=\"window\" virtualized=true height=96 estimated-item-height=32 scrollTop=offset\n        for";
    contract::compile(&src.replace(column, list))
        .unwrap()
        .encode()
}

#[test]
fn the_measured_plans_are_admitted_as_the_readings_say() {
    let scroll = product::scroll::BYTES.to_vec();
    for (name, bytes, expected) in [
        ("hello", hello_plan(), vec![]),
        ("rows", exact_engine_cost::rows_plan(), vec![]),
        ("rows in a scroll container", scroll, vec![]),
        ("cut notes", notes_cut_plan(), vec![]),
        (
            "notes",
            notes_plan(),
            vec![
                "layout.button-table-item",
                "layout.flex-shrink",
                "value.style.position_type",
            ],
        ),
        (
            "the widened rows fixture",
            drive::rows_fixture(),
            vec!["send.sources"],
        ),
        (
            "the window exchange's virtualized list",
            window_plan(),
            vec![
                "node.List",
                "prop.estimatedItemHeight",
                "prop.listRows",
                "prop.scrollTop",
                "prop.virtualized",
                "regions.container",
                "send.sources",
            ],
        ),
    ] {
        assert_eq!(keys(&bytes), expected, "{name}");
    }
}

/// Each cut removes exactly the key it names: Notes with every other cut made and that one
/// left in is refused by that key alone, so two cuts cannot trade their labels.
#[test]
fn each_cut_removes_the_key_it_names() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path = root.join("apps/notes/app.contract");
    let notes = std::fs::read_to_string(&path).unwrap();
    for (kept, (from, _, key)) in NOTES_CUTS.iter().enumerate() {
        let mut source = notes.clone();
        for (i, (cut, to, _)) in NOTES_CUTS.iter().enumerate() {
            if i != kept {
                source = source.replace(cut, to);
            }
        }
        assert!(source.contains(from), "{from} is cut by another cut");
        let plan = contract::compile_path_source(&path, &source).unwrap();
        assert_eq!(keys(&plan.encode()), vec![key.to_string()], "{from}");
    }
    assert!(keys(&notes_cut_plan()).is_empty());
}

/// The plans the products link are byte for byte the plans the readings compile.
#[test]
fn the_products_plans_are_the_measured_plans() {
    assert_eq!(product::rows::BYTES, exact_engine_cost::rows_plan());
    assert_eq!(product::notes_cut::BYTES, notes_cut_plan());
    let rows = include_str!("../../cost/src/rows.contract");
    let scroll = contract::compile(&scroll_source(rows)).unwrap().encode();
    assert_eq!(product::scroll::BYTES, scroll);
    assert!(product::rows::LINKS.theme.is_none(), "Rows has no theme");
    assert!(
        product::notes_cut::LINKS.theme.is_some(),
        "Notes has its theme"
    );
}
