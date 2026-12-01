//! Owner-scoped map entries and unrelated wire-name collisions.
#[cfg(debug_assertions)]
use exact_game_core::data::{Field, Record, Shape};
use exact_game_wharf::{Args, WharfGame};
type Drift = WharfGame;
mod exact_game_drift {
    pub const SEED: u64 = 1;
}
#[allow(dead_code)]
mod body {
    use super::*;
    include!("../../../web/fixture/examples/schema/body.rs");
    pub fn names() -> Result<Names, String> {
        sidecar(
            &Drift::registration(),
            &[Args::shape(), InputEvent::shape()],
        )
    }
    pub fn add(names: &mut Names, shape: &Shape) -> Result<(), String> {
        walk(names, shape, "elsewhere", None)
    }
}

#[test]
fn the_shared_schema_walk_names_a_physics_game() {
    body::names().unwrap();
}

/// Each paged map's row is keyed by the resource that owns it: one map id under
/// several owners, each with its own row, and the bare id still named.
#[test]
fn each_paged_map_is_known_by_its_owner() {
    let names = body::names().unwrap();
    let maps: Vec<&String> = names
        .iter()
        .filter(|(key, (name, _))| *name == "PagedMap" && key.contains('/'))
        .map(|(key, _)| key)
        .collect();
    let id = maps[0].rsplit('/').next().unwrap();
    let owners = maps.iter().filter(|key| key.ends_with(id)).count();
    assert!(owners >= 2, "one map id under several owners: {maps:?}");
    assert_eq!(names.get(id).map(|(name, _)| *name), Some("PagedMap"));
}

/// Seed: a type named `Entry` outside any map, with the map entry's id, is refused
/// as any collision is.
#[test]
#[cfg(debug_assertions)]
fn seeded_unrelated_entry_under_the_maps_id_is_refused() {
    let mut names = body::names().unwrap();
    let (id, _) = names
        .iter()
        .find(|(key, (name, _))| *name == "Entry" && !key.contains('/'))
        .expect("the map's entry is named");
    let id = u64::from_str_radix(id.trim_start_matches("0x"), 16).unwrap();
    let field = Field {
        tag: 0,
        name: "unrelated",
        shape: Shape::U8,
        default: None,
    };
    let unrelated = Shape::Record(Record {
        id,
        name: "Entry",
        fields: vec![field],
    });
    let refused = body::add(&mut names, &unrelated).unwrap_err();
    assert!(
        refused.contains("two types named `Entry` have one id"),
        "{refused}"
    );
}
