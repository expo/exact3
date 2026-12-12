//! A row of the admission table with no unit is held by a product whose plan declares it,
//! and by no other.
use super::*;

/// Every such row's function, whichever row it is.
const ROWS: &[&str] = &["exact_core_plan", "support", "unread"];

/// The engine's Hello declares no row with no unit and holds no byte of one. The state
/// product with every such row selected, of which its plan declares none, is refused by
/// each row's name and by nothing else.
#[test]
#[ignore = "links release products and reads their maps"]
fn a_row_with_no_unit_is_held_only_where_it_is_selected() {
    let hello = product_in("exact-core-products", "adapter_hello", &[]);
    assert_eq!(
        hello.family(ROWS),
        0,
        "engine hello holds a row with no unit"
    );
    let seeded = product("seed_state_unread", &plan(PRODUCTS[0].contract).encode());
    println!(
        "seeded state: {} B of rows with no unit",
        seeded.family(ROWS)
    );
    let refused = refusals("state", &seeded);
    let rows = [
        "content_visibility",
        "contain_intrinsic_height",
        "user_select",
        "outline_style",
    ];
    for row in rows {
        let held = format!("state holds exact_core_plan::support::unread::{row} ");
        assert!(refused.iter().any(|r| r.starts_with(&held)), "{refused:#?}");
    }
    assert_eq!(refused.len(), rows.len(), "{refused:#?}");
}
