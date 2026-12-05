//! Gated, keyed, one-shot and repeating timers for `exact-core-plan` (LLP 1092).
use super::*;
use exact_plan::{ActionsId, Plan, Value};

pub(super) struct TimerEntry {
    pub(super) gate: Option<Vec<Step>>,
    pub(super) key_body: Option<Vec<Step>>,
    pub(super) armed: bool,
    pub(super) key: Option<String>,
    pub(super) next_ms: f64,
    pub(super) fired_once: bool,
}

#[derive(Default)]
pub(super) struct Timers {
    entries: Vec<TimerEntry>,
}

fn key_text(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.to_owned());
    }
    match v {
        Value::Number(n) if n.is_finite() => Some(format!("{n}")),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_owned()),
        _ => None,
    }
}

impl Timers {
    pub(super) fn new(p: &Plan, lower: crate::BodyLink) -> Result<Self, String> {
        let mut entries = Vec::with_capacity(p.timers.len());
        for row in &p.timers {
            let gate = row.gated.then(|| lower(p.code(row.gate))).transpose()?;
            let key_body = row.keyed.then(|| lower(p.code(row.key))).transpose()?;
            entries.push(TimerEntry {
                gate,
                key_body,
                armed: false,
                key: None,
                next_ms: f64::INFINITY,
                fired_once: false,
            });
        }
        Ok(Self { entries })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Resolve the lexical context for a timer whose action writes an arm-owned slot.
    /// Returns `None` if the timer belongs to an unmounted arm (so it stays disarmed).
    fn timer_context(p: &Plan, state: &State, action: ActionsId) -> Option<Context<Value>> {
        let owned = p
            .action(action)
            .writes
            .iter()
            .map(|w| p.write(w).slot)
            .find(|&slot| p.slot(slot).owner.is_some());
        match owned {
            Some(slot) => state
                .region
                .as_ref()
                .and_then(|r| r.live.context_for_slot(slot.0)),
            None => Some(Context::default()),
        }
    }

    /// Re-evaluate every timer's gate and key against the committed state snapshot.
    pub(super) fn sync<const DATA: bool>(p: &Plan, state: &mut State) -> Result<(), Trap> {
        if state.timers.is_empty() {
            return Ok(());
        }
        let changes = BTreeMap::new();
        let now = state.now_ms;
        let run = state.run;
        let mut updates = Vec::new();
        for (i, row) in p.timers.iter().enumerate() {
            let entry = &state.timers.entries[i];
            let Some(context) = Self::timer_context(p, state, row.action) else {
                if entry.armed || entry.key.is_some() {
                    updates.push((i, false, None, row.interval_ms));
                }
                continue;
            };
            let on = if let Some(gate) = &entry.gate {
                let mut scope = Image::<DATA>::new(state, &changes);
                scope.context = context.clone();
                eval(run, gate, p, &mut scope)? == Value::Bool(true)
            } else {
                !entry.fired_once
            };
            let key = if on {
                if let Some(kb) = &entry.key_body {
                    let mut scope = Image::<DATA>::new(state, &changes);
                    scope.context = context;
                    let val = eval(run, kb, p, &mut scope)?;
                    key_text(&val)
                } else {
                    None
                }
            } else {
                None
            };
            if entry.armed != on || entry.key != key {
                updates.push((i, on, key, row.interval_ms));
            }
        }
        for (i, on, key, interval_ms) in updates {
            let entry = &mut state.timers.entries[i];
            if !on {
                entry.armed = false;
                entry.key = None;
                entry.next_ms = f64::INFINITY;
            } else {
                entry.armed = true;
                entry.key = key;
                entry.fired_once = false;
                entry.next_ms = now + f64::from(interval_ms);
            }
        }
        Ok(())
    }

    /// Soonest armed deadline in milliseconds, if any.
    pub(super) fn next_deadline(&self) -> Option<f64> {
        self.entries
            .iter()
            .filter(|e| e.armed && e.next_ms.is_finite())
            .map(|e| e.next_ms)
            .reduce(f64::min)
    }

    /// Pop the next armed timer whose deadline is at or before `now_ms`.
    pub(super) fn pop_due(&mut self, p: &Plan, now_ms: f64) -> Option<ActionsId> {
        let mut best: Option<(usize, f64)> = None;
        for (i, entry) in self.entries.iter().enumerate() {
            if entry.armed && entry.next_ms <= now_ms {
                if best.is_none_or(|(_, t)| entry.next_ms < t) {
                    best = Some((i, entry.next_ms));
                }
            }
        }
        let (idx, _) = best?;
        let row = &p.timers[idx];
        let entry = &mut self.entries[idx];
        if row.once {
            entry.armed = false;
            entry.fired_once = true;
            entry.next_ms = f64::INFINITY;
        } else {
            let step = f64::from(row.interval_ms.max(1));
            entry.next_ms += step;
        }
        Some(row.action)
    }
}

impl<const DATA: bool, const SELECT: u16> Session<DATA, SELECT> {
    /// Soonest armed timer deadline in milliseconds, if any.
    pub fn next_timer_ms(&self) -> Option<f64> {
        self.state.as_ref()?.timers.next_deadline()
    }

    /// Fire all armed timers whose deadline is at or before `self.now_ms`.
    pub fn fire_due_timers(&mut self) -> Result<Vec<SlotsId>, ActionError> {
        let mut written = Vec::new();
        for _ in 0..1024 {
            let due = {
                let Some(state) = self.state.as_mut() else {
                    break;
                };
                state
                    .timers
                    .pop_due(&self.plan, state.now_ms)
                    .and_then(|action| {
                        Timers::timer_context(&self.plan, state, action).map(|ctx| (action, ctx))
                    })
            };
            let Some((action, context)) = due else {
                break;
            };
            let changed = self.invoke(action, &[], context, |_, _| Ok(()))?;
            written.extend(changed);
        }
        Ok(written)
    }
}
