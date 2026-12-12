//! Event-to-channel feedback coverage map for agent polish verification (LLP 1183.015 A3).
//!
//! Tracks emitted gameplay events by tick alongside observed response channels
//! (`AudioCue`, `LookDelta`, `HudDelta`, `CameraDelta`), reporting any gameplay
//! event that went unanswered within a declared tick window.

use exact_game_core::Tick;
use std::collections::BTreeMap;

/// A perceptible response channel a gameplay event can trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FeedbackChannel {
    AudioCue,
    LookDelta,
    HudDelta,
    CameraDelta,
}

/// One recorded gameplay event occurrence and the channels that answered it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventCoverage<Cause = ()> {
    pub cause: Cause,
    pub event: String,
    pub tick: Tick,
    pub answered_by: Vec<FeedbackChannel>,
}

/// Missing feedback for a gameplay event under a required policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnansweredEvent<Cause = ()> {
    pub cause: Cause,
    pub event: String,
    pub tick: Tick,
    pub missing: Vec<FeedbackChannel>,
}

/// Use a distinct cause per occurrence, such as (emitter, tick, ordinal).
/// The unkeyed form checks only timing, for recordings without causal data.
#[derive(Clone, Debug)]
pub struct FeedbackCoverage<Cause = ()> {
    events: Vec<(Cause, Tick, String)>,
    responses: BTreeMap<Cause, Vec<(Tick, FeedbackChannel)>>,
}

impl<Cause> Default for FeedbackCoverage<Cause> {
    fn default() -> Self {
        Self {
            events: Vec::new(),
            responses: BTreeMap::new(),
        }
    }
}

impl FeedbackCoverage {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_event(&mut self, tick: Tick, event: impl Into<String>) {
        self.record_event_for((), tick, event);
    }

    pub fn record_response(&mut self, tick: Tick, channel: FeedbackChannel) {
        self.record_response_for((), tick, channel);
    }
}

impl<Cause: Ord + Clone> FeedbackCoverage<Cause> {
    pub fn record_event_for(&mut self, cause: Cause, tick: Tick, event: impl Into<String>) {
        self.events.push((cause, tick, event.into()));
    }

    pub fn record_response_for(&mut self, cause: Cause, tick: Tick, channel: FeedbackChannel) {
        self.responses
            .entry(cause)
            .or_default()
            .push((tick, channel));
    }

    /// Builds the event-by-channel coverage list using `window_ticks` lookahead.
    pub fn report(&self, window_ticks: u64) -> Vec<EventCoverage<Cause>> {
        let mut out = Vec::with_capacity(self.events.len());
        for (cause, tick, event) in &self.events {
            let end = Tick(tick.0.saturating_add(window_ticks));
            let mut answered = Vec::new();
            for (r_tick, ch) in self.responses.get(cause).into_iter().flatten() {
                if *r_tick >= *tick && *r_tick <= end && !answered.contains(ch) {
                    answered.push(*ch);
                }
            }
            answered.sort();
            out.push(EventCoverage {
                cause: cause.clone(),
                event: event.clone(),
                tick: *tick,
                answered_by: answered,
            });
        }
        out
    }

    /// Checks that every recorded event receives at least the channels required by
    /// `policy` (map of event name -> required channels; `"*"` acts as a fallback
    /// default requiring any listed channels for every unlisted event).
    pub fn check(
        &self,
        window_ticks: u64,
        policy: &BTreeMap<String, Vec<FeedbackChannel>>,
    ) -> Result<Vec<EventCoverage<Cause>>, Vec<UnansweredEvent<Cause>>> {
        let report = self.report(window_ticks);
        let default_req = policy.get("*");
        let mut gaps = Vec::new();
        for item in &report {
            let required = policy.get(&item.event).or(default_req);
            if let Some(req) = required {
                let missing: Vec<FeedbackChannel> = req
                    .iter()
                    .copied()
                    .filter(|ch| !item.answered_by.contains(ch))
                    .collect();
                if !missing.is_empty() {
                    gaps.push(UnansweredEvent {
                        cause: item.cause.clone(),
                        event: item.event.clone(),
                        tick: item.tick,
                        missing,
                    });
                }
            }
        }
        if gaps.is_empty() {
            Ok(report)
        } else {
            Err(gaps)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_other_source_cannot_answer_an_overlapping_event() {
        use FeedbackChannel::{AudioCue, LookDelta};
        let mut coverage = FeedbackCoverage::default();
        coverage.record_event_for(1, Tick(9), "step");
        coverage.record_event_for(2, Tick(10), "light");
        coverage.record_response_for(1, Tick(10), AudioCue);
        coverage.record_response_for(2, Tick(12), LookDelta);
        coverage.record_response_for(2, Tick(9), AudioCue);
        coverage.record_response_for(2, Tick(13), AudioCue);
        let report = coverage.report(2);
        assert_eq!(report[0].answered_by, [AudioCue]);
        assert_eq!(report[1].answered_by, [LookDelta]);
        let required = BTreeMap::from([("*".into(), vec![AudioCue])]);
        let missing = coverage.check(2, &required).unwrap_err();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].cause, 2);
        coverage.record_response_for(2, Tick(12), AudioCue);
        coverage.check(2, &required).unwrap();
    }

    #[test]
    fn catches_seeded_silent_gameplay_event() {
        let mut cov = FeedbackCoverage::new();
        cov.record_event(Tick(10), "water_plant");
        cov.record_response(Tick(10), FeedbackChannel::LookDelta);
        cov.record_response(Tick(11), FeedbackChannel::AudioCue);

        cov.record_event(Tick(30), "harvest");
        cov.record_response(Tick(31), FeedbackChannel::HudDelta);
        // Seeded gap: harvest emitted no AudioCue within 3 ticks.

        let mut policy = BTreeMap::new();
        policy.insert(
            "water_plant".into(),
            vec![FeedbackChannel::LookDelta, FeedbackChannel::AudioCue],
        );
        policy.insert(
            "harvest".into(),
            vec![FeedbackChannel::HudDelta, FeedbackChannel::AudioCue],
        );

        let gaps = cov.check(3, &policy).unwrap_err();
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0].event, "harvest");
        assert_eq!(gaps[0].tick, Tick(30));
        assert_eq!(gaps[0].missing, vec![FeedbackChannel::AudioCue]);
    }
}
