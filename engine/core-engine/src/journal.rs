use super::*;
use exact_plan::{SlotsId, Value};

pub(super) fn initial_writes<const DATA: bool>(
    plan: &Plan,
    session: &Session<'_, DATA>,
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

pub(super) fn record(
    turns: &mut Vec<Turn>,
    url: &str,
    cause: Cause,
    verdict: Verdict,
    writes: Vec<Write>,
    effects: exact_core_plan::WorkEvents,
) {
    turns.push(Turn {
        index: turns.len() as u64,
        cause,
        reads: Vec::new(),
        writes,
        verdict,
        released: effects.released,
        cancelled: effects.cancelled,
        url: url.to_owned(),
        arrival: None,
    });
}
