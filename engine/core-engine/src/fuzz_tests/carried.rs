//! The carried columns against a seeded link (LLP 1190 C4): a session whose columns keep
//! their first value is refused by the state oracle, which compares each shown node's
//! columns with a fresh session's.
use super::*;
use exact_core::scene_delta::columns::{Set, Value};
use exact_core::CoreFault;
use std::rc::Rc;

/// A write that leaves a column it already holds as it was.
fn first_value_stays(
    current: &mut Option<Rc<dyn Set>>,
    column: u16,
    value: Option<&Value>,
) -> Result<(), CoreFault> {
    if current
        .as_ref()
        .is_some_and(|set| set.get(column).is_some())
    {
        return Ok(());
    }
    (exact_core_plan::COLUMNS.store.write)(current, column, value)
}

const STORE: exact_core::scene_delta::columns::Link = exact_core::scene_delta::columns::Link {
    write: first_value_stays,
    ..*exact_core_plan::COLUMNS.store
};

/// The seeded link: its store for a node of the plan's own, a repeated row and an arm.
static SEEDED: exact_core_plan::ColumnLink = exact_core_plan::ColumnLink {
    store: &STORE,
    repeated: |field, turn, node, value| {
        exact_core_plan::repeated_through(&SEEDED, field, turn, node, value)
    },
    ..exact_core_plan::COLUMNS
};

pub(super) fn seed(engine: &mut CoreEngine<'_>) {
    if let Some(session) = engine.session.as_mut() {
        session.relink_columns(SEEDED);
    }
}

#[test]
fn the_state_oracle_refuses_a_column_that_keeps_its_first_value() {
    let seeded = |defect| Config {
        oracles: ["state"].into_iter().collect(),
        defect,
    };
    let (kept, stats, _) = campaign(&[Variant::Carried], 3, 200, 7, &seeded(None), false);
    assert!(kept.is_empty(), "{kept:#?}");
    assert!(stats.states > 20, "{stats:?}");
    let (refused, ..) = campaign(
        &[Variant::Carried],
        3,
        200,
        7,
        &seeded(Some("column-first")),
        false,
    );
    assert!(
        refused.iter().any(|line| line.contains("carried")),
        "{refused:#?}"
    );
    // A plan that carries no column runs the seeded link nowhere.
    let (plain, ..) = campaign(
        &[Variant::Rows],
        2,
        100,
        7,
        &seeded(Some("column-first")),
        false,
    );
    assert!(plain.is_empty(), "{plain:#?}");
}
