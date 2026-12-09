//! The defects seeded inside this crate's revision builder, and how a campaign seeds each.
use super::{calls, carried};
use crate::{CoreEngine, Seed};

/// The defects seeded inside this crate's revision builder, by name.
pub(crate) const DEFECTS: [&str; 15] = [
    calls::IMPURE,
    "unshifted",
    "rebuild-siblings",
    "unordered",
    "full-projection",
    "drop-row",
    "refusal-drops-projection",
    "stale-index",
    "refusal-forgets-root",
    "spent-drops-projection",
    "one-splice",
    "misnumbered",
    "drop-fresh-side",
    "blocked-walk",
    "stale-route",
];

pub(super) fn seed(engine: &mut CoreEngine, defect: &str) {
    match defect {
        calls::IMPURE => {}
        "unshifted" => engine.view.sites.defects.unshifted = true,
        "stale-index" => engine.view.sites.defects.stale_index = true,
        "one-splice" => engine.view.sites.defects.one_splice = true,
        "misnumbered" => engine.view.sites.defects.misnumbered = true,
        "drop-fresh-side" => engine.view.sites.defects.drop_fresh_side = true,
        "refusal-forgets-root" => engine.tests.seed = Seed::RefusalForgetsRoot,
        "spent-drops-projection" => engine.tests.seed = Seed::SpentDropsProjection,
        "blocked-walk" => engine.tests.seed = Seed::BlockedWalk,
        "rebuild-siblings" => engine.view.sites.rebuild_siblings = true,
        "unordered" => engine.tests.seed = Seed::Unordered,
        "full-projection" => engine.tests.seed = Seed::FullProjection,
        "drop-row" => engine.tests.seed = Seed::DropRow,
        "refusal-drops-projection" => engine.tests.seed = Seed::RefusalDropsProjection,
        "stale-route" => engine.tests.seed = Seed::StaleRoute,
        "inert-back" => engine.tests.seed = Seed::InertBack,
        "column-first" => carried::seed(engine),
        _ => unreachable!("{defect}"),
    }
}
