//! The admission table's `guards` block is held by a product whose plan has a guard that
//! calls, and by no other.
use super::*;

/// The function that knows the block's rows.
const BLOCK: &[&str] = &["exact_core_plan", "code", "guard_call"];

/// The engine's Hello has no guard and holds no byte of the block. The style product with
/// the block selected, whose plan has no guard that calls, is refused by the block's name.
#[test]
#[ignore = "links release products and reads their maps"]
fn the_guards_block_is_held_only_where_it_is_selected() {
    let hello = product_in("exact-core-products", "adapter_hello", &[]);
    assert_eq!(
        hello.family(BLOCK),
        0,
        "engine hello holds the guards block"
    );
    let style = PRODUCTS.iter().find(|p| p.name == "style").unwrap();
    let seeded = product("seed_style_guards", &plan(style.contract).encode());
    println!(
        "seeded style: {} B of the guards block",
        seeded.family(BLOCK)
    );
    let refused = refusals("style", &seeded);
    let held = "style holds exact_core_plan::code::guard_call ";
    assert!(refused.iter().any(|r| r.starts_with(held)), "{refused:#?}");
}
