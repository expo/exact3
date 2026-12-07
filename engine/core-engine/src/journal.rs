use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_plan::{SlotsId, Value};

pub(super) fn initial_writes<const DATA: bool, const SELECT: u32>(
    plan: &Plan,
    session: &Session<DATA, SELECT>,
) -> Vec<Write> {
    plan.slots
        .iter()
        .enumerate()
        .filter(|(_, s)| s.owner.is_none())
        .map(|(index, _)| {
            let slot = SlotsId(index as u32);
            write(plan, slot, session.slot(slot).expect("settled root slot"))
        })
        .collect()
}

pub(super) fn write(plan: &Plan, slot: SlotsId, value: &Value) -> Write {
    let mut text = String::new();
    exact_core_plan::untyped(value, &mut text);
    Write {
        slot: plan.str(plan.slot(slot).name).into(),
        value: text,
        source: None,
    }
}

/// Record a turn at `index`, which counts the turns a host has forgotten.
pub(super) fn record_with_arrival(
    turns: &mut Vec<Turn>,
    index: u64,
    url: &str,
    cause: Cause,
    verdict: Verdict,
    writes: Vec<Write>,
    effects: exact_core_plan::WorkEvents,
    arrival: Option<Arrival>,
) {
    turns.push(Turn {
        index,
        cause,
        reads: Vec::new(),
        writes,
        verdict,
        released: effects.released,
        cancelled: effects.cancelled,
        url: url.to_owned(),
        arrival,
    });
}
