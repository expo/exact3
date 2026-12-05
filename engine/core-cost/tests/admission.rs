//! What the core admits of the measured plans: the E18 Rows plan, Hello and Notes whole,
//! the widened Rows fixture with its app call, and its keyed window.
//! The products' plans are the measured ones. When a key is admitted this fails.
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
    for (name, bytes) in [
        ("hello", hello_plan()),
        ("rows", exact_core_cost::harness::rows_plan()),
        (
            "rows in a scroll container",
            product::scroll::BYTES.to_vec(),
        ),
        ("notes", notes_plan()),
        ("the widened rows fixture", drive::rows_fixture()),
        ("the window exchange's virtualized list", window_plan()),
    ] {
        let missing = keys(&bytes);
        assert!(missing.is_empty(), "{name}: {missing:?}");
    }
}

/// The plans the products link are byte for byte the plans the readings compile.
#[test]
fn the_products_plans_are_the_measured_plans() {
    assert_eq!(product::rows::BYTES, exact_core_cost::harness::rows_plan());
    assert_eq!(product::notes::BYTES, notes_plan());
    let rows = include_str!("../../cost/src/rows.contract");
    let scroll = contract::compile(&scroll_source(rows)).unwrap().encode();
    assert_eq!(product::scroll::BYTES, scroll);
    assert!(product::rows::LINKS.theme.is_none(), "Rows has no theme");
    assert!(product::notes::LINKS.theme.is_some(), "Notes has its theme");
}
