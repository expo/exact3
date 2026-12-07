//! A shader's selection determines its text (LLP 1187 D3), held by generation: each
//! producer is driven through a generated family of its public options and of the
//! development seeds that reach its `register` (every value of each axis around
//! random points of the product), the registrations are grouped by the selection
//! they record, and a group that holds two texts fails, naming both cases.
#[path = "selections/drive.rs"]
mod drive;
#[path = "selections/others.rs"]
mod others;
#[path = "selections/solids.rs"]
mod solids;
#[path = "selections/sprites.rs"]
mod sprites;

/// The registrations the family must have the engine accept, a floor under what it
/// accepted when this check was written: a generator whose cases the engine refuses
/// compares nothing.
const ACCEPTED: usize = 4_000;

#[test]
#[ignore = "registers every producer through a generated family of options and seeds"]
fn game_shader_selections_determine_text() {
    let mut groups = drive::Groups::default();
    sprites::family(&mut groups);
    solids::family(&mut groups);
    others::family(&mut groups);
    let failures = groups.failures();
    println!(
        "{} registrations accepted, {} refused, {} selections, {} texts",
        groups.accepted,
        groups.refused,
        groups.by.len(),
        groups.texts()
    );
    for (family, (accepted, refused, first)) in &groups.families {
        println!("{family}: {accepted} accepted, {refused} refused (the first: {first})");
    }
    for failure in &failures {
        println!("{failure}");
    }
    assert!(
        groups.accepted >= ACCEPTED,
        "{} registrations accepted, under the floor of {ACCEPTED}",
        groups.accepted
    );
    assert!(
        failures.is_empty(),
        "{} groups hold two texts or none",
        failures.len()
    );
}

/// The seed: a producer whose selection omits an option that changes its text is
/// refused by the same grouping.
#[test]
fn seeded_an_option_left_out_of_a_selection_is_refused() {
    let mut groups = drive::Groups::default();
    for text in ["a", "b"] {
        groups.register(&format!("own-{text}"), |r| {
            r.add(others::Own::new("own", text, Some(&[1])));
        });
    }
    let failures = groups.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].contains("own-a") && failures[0].contains("own-b"));
}
