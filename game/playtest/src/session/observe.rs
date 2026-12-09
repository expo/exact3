use super::PlaytestSession;
use crate::types::{
    Cmp, FactValue, FactsDelta, LookFilter, LookSnapshot, Observation, ObserveMask,
    PlaytestAdapter, PlaytestError, StopOn, StopReason,
};
use exact_game_core::{Game, InputKind, Tick, ViewId};
use exact_game_data::{shared_sort_by, OrderedMap};

impl<G: Game, A: PlaytestAdapter<G>> PlaytestSession<G, A> {
    pub(crate) fn snapshot_looks(&mut self, view: ViewId) -> Result<LookSnapshot, PlaytestError> {
        let Some(provider) = self.look_provider.as_mut() else {
            return Err(PlaytestError::NoLookProvider);
        };
        if self.looks_need_reset {
            provider.on_reset(&mut self.sim, &self.settings);
            self.looks_need_reset = false;
            self.looks_dirty = false;
        } else if self.looks_dirty {
            provider.on_sync(&mut self.sim, &self.settings);
            self.looks_dirty = false;
        }
        provider
            .snapshot(&self.sim, view)
            .ok_or_else(|| PlaytestError::OwnerNotVisible(format!("view {} unavailable", view.0)))
    }

    /// Materializes only the channels requested in `mask`.
    pub fn observe(&mut self, mask: ObserveMask, filter: &LookFilter, view: ViewId) -> Observation {
        let tick = self.sim.tick();
        let mut held_actions = Vec::new();
        for ev in self.sim.holding() {
            if let InputKind::Pressed(action) = ev.kind {
                let entry = (ev.player.0, action);
                if !held_actions.contains(&entry) {
                    held_actions.push(entry);
                }
            }
        }
        shared_sort_by(&mut held_actions, |a, b| a.cmp(b));
        let checkpoints: Vec<String> = self.checkpoints.iter().map(|(k, _)| k.clone()).collect();

        let need_facts =
            mask.contains(ObserveMask::FACTS) || mask.contains(ObserveMask::FACTS_DELTA);
        let mut facts_map = OrderedMap::new();
        if need_facts {
            self.adapter
                .observe_facts(&self.sim.world(), &mut facts_map);
        }
        let facts = if mask.contains(ObserveMask::FACTS) {
            Some(
                facts_map
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            )
        } else {
            None
        };
        let facts_delta = if mask.contains(ObserveMask::FACTS_DELTA) {
            let delta = compute_facts_delta(self.last_observed_facts.as_ref(), &facts_map);
            self.last_observed_facts = Some((tick, facts_map));
            Some(delta)
        } else {
            None
        };

        let (events, dropped_events) = if mask.contains(ObserveMask::EVENTS) {
            let evs = std::mem::take(&mut self.events_ring);
            let dropped = self.dropped_events;
            self.dropped_events = 0;
            (Some(evs), dropped)
        } else {
            (None, self.dropped_events)
        };

        let looks = if mask.contains(ObserveMask::LOOKS) {
            self.snapshot_looks(view).ok().map(|mut snap| {
                if let Some(ref want) = filter.owner {
                    snap.seen.retain(|s| &s.owner == want);
                }
                if filter.overlay_only {
                    snap.seen.retain(|s| s.overlay);
                }
                if let Some(max) = filter.max_entries {
                    snap.seen.truncate(max);
                }
                snap
            })
        } else {
            None
        };

        let audio = if mask.contains(ObserveMask::AUDIO) {
            self.audio_probe.as_mut().and_then(|p| p.drain_summary())
        } else {
            None
        };

        let screenshot_png = if mask.contains(ObserveMask::SCREENSHOT) {
            self.frame_capture
                .as_mut()
                .and_then(|c| c.capture_png(&self.sim, view).ok())
        } else {
            None
        };

        let active_gestures: Vec<(u8, String)> = self
            .active_gestures
            .iter()
            .map(|(p, g)| (*p, g.id.clone()))
            .collect();
        let active_pointers: Vec<(u8, u32)> = self.active_pointers.keys().copied().collect();
        Observation {
            tick,
            paused: self.sim.is_paused(),
            world_hash: self.sim.hash(),
            total_ticks_run: self.total_ticks_run,
            held_actions,
            active_gestures,
            active_pointers,
            checkpoints,
            facts,
            facts_delta,
            events,
            dropped_events,
            looks,
            audio,
            screenshot_png,
        }
    }
}

fn eval_threshold(
    facts: Option<&OrderedMap<String, FactValue>>,
    key: &str,
    cmp: Cmp,
    target: &FactValue,
) -> Option<StopReason> {
    let actual = facts?.get(&key.to_string())?;
    let matched = match (actual, target) {
        (FactValue::Int(a), FactValue::Int(b)) => cmp.matches(*a, *b),
        (FactValue::Milli(a), FactValue::Milli(b)) => cmp.matches(*a, *b),
        _ => false,
    };
    matched.then(|| StopReason::FactThreshold {
        key: key.to_string(),
        value: actual.clone(),
    })
}

pub(super) fn eval_level_stop(
    stop: &StopOn,
    paused: bool,
    facts: Option<&OrderedMap<String, FactValue>>,
) -> Option<StopReason> {
    match stop {
        StopOn::PausedIs(want) if paused == *want => Some(StopReason::PausedBecame(*want)),
        StopOn::FactThreshold { key, cmp, value } => eval_threshold(facts, key, *cmp, value),
        StopOn::Any(list) => list.iter().find_map(|s| eval_level_stop(s, paused, facts)),
        _ => None,
    }
}

pub(super) fn eval_post_tick_stop(
    stop: &StopOn,
    stepped: u64,
    tick: Tick,
    paused: bool,
    tick_events: &[String],
    baseline: Option<&OrderedMap<String, FactValue>>,
    facts_now: Option<&OrderedMap<String, FactValue>>,
) -> Option<StopReason> {
    match stop {
        StopOn::Ticks(n) if stepped >= *n => Some(StopReason::CompletedSteps),
        StopOn::Event(want) if tick_events.iter().any(|e| e == want) => Some(StopReason::Event {
            name: want.clone(),
            tick,
        }),
        StopOn::PausedIs(want) if paused == *want => Some(StopReason::PausedBecame(*want)),
        StopOn::FactChanged(key) => {
            let k = key.to_string();
            let before = baseline.and_then(|m| m.get(&k)).cloned();
            let after = facts_now.and_then(|m| m.get(&k)).cloned();
            (before != after).then_some(StopReason::FactChanged {
                key: k,
                before,
                after,
            })
        }
        StopOn::FactThreshold { key, cmp, value } => eval_threshold(facts_now, key, *cmp, value),
        StopOn::Any(list) => list.iter().find_map(|s| {
            eval_post_tick_stop(s, stepped, tick, paused, tick_events, baseline, facts_now)
        }),
        _ => None,
    }
}

fn compute_facts_delta(
    prev: Option<&(Tick, OrderedMap<String, FactValue>)>,
    now: &OrderedMap<String, FactValue>,
) -> FactsDelta {
    let mut added = Vec::new();
    let mut changed = Vec::new();
    let mut removed = Vec::new();
    let since_tick = prev.map(|(t, _)| *t);
    match prev {
        None => {
            for (k, v) in now.iter() {
                added.push((k.clone(), v.clone()));
            }
        }
        Some((_, old)) => {
            for (k, v) in now.iter() {
                match old.get(k) {
                    None => added.push((k.clone(), v.clone())),
                    Some(ov) if ov != v => changed.push((k.clone(), ov.clone(), v.clone())),
                    _ => {}
                }
            }
            for (k, _) in old.iter() {
                if now.get(k).is_none() {
                    removed.push(k.clone());
                }
            }
        }
    }
    FactsDelta {
        since_tick,
        added,
        changed,
        removed,
    }
}
