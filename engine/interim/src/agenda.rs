use super::*;

impl<S: Answering> Interim<S> {
    #[inline(never)]
    pub(super) fn with_due_work(
        &mut self,
        dispatch: impl FnOnce(&mut Self, Option<f64>) -> Verdict,
    ) -> Verdict {
        let mut observation = None;
        match self.settle_before_posted(&mut observation) {
            Ok(()) => dispatch(self, observation),
            Err(Verdict::CommitRefused) => {
                let from = self.next_turn_index();
                dispatch(self, observation);
                let reason = format!(
                    "{:?}",
                    RunnerError::TimerFireLimit {
                        limit: exact_runner::TIMER_FIRE_LIMIT,
                    }
                );
                if let Some(runner) = &mut self.runner {
                    runner.log(&reason);
                }
                self.note_turn_refusal(from, reason);
                Verdict::CommitRefused
            }
            Err(verdict) => verdict,
        }
    }

    fn settle_before_posted(&mut self, observation: &mut Option<f64>) -> Result<(), Verdict> {
        if !self.has_live_clock()
            || self
                .at
                .queue
                .front()
                .is_none_or(|event| matches!(event, Event::Clock { .. }))
        {
            return Ok(());
        }
        self.sync_posted_stamps();
        let head = self
            .replies
            .as_ref()
            .and_then(|book| book.posted_stamps.entries.front())
            .expect("the posted input has an ingress stamp");
        let arrival = match head.order.into() {
            posted::PostedOrder::Arrival => Stamp::<S>::export(head.arrival.record())
                .expect("the live input has an arrival")
                .ms(),
            posted::PostedOrder::Worker(at) => at,
            posted::PostedOrder::Untimed => return Ok(()),
        };
        let Some((arm, cutoff)) = self.capture_due_arm(arrival, observation) else {
            return Ok(());
        };
        match self.drive_deadline(arm, cutoff, None) {
            Verdict::Accepted => Ok(()),
            verdict => Err(verdict),
        }
    }

    /// Settle every timer due by `cutoff_ms` on a live clock independently of its current
    /// reading, continuing past a refused timer so later due timers run before an arrival at
    /// `cutoff_ms` while preserving the first refusal.
    #[inline(never)]
    pub fn clock_to(&mut self, cutoff_ms: f64) -> Verdict {
        let Some(_) = self.runner else {
            return Verdict::Ended;
        };
        if !cutoff_ms.is_finite() || cutoff_ms < 0. || cutoff_ms > exact_runner::MAX_CLOCK_MS {
            return self.turn(
                Cause::Event(Event::Clock {
                    by_ms: Some(cutoff_ms),
                }),
                |_| Verdict::AppRefused,
            );
        }
        let mut refused = None;
        let outcome = self.clock_steps(cutoff_ms, true, false, |me, next, step| {
            let verdict = me.clock_step(
                Cause::Event(Event::Clock {
                    by_ms: Some(step.by_ms),
                }),
                next,
            );
            if verdict != Verdict::Accepted {
                refused.get_or_insert(verdict);
            }
            verdict
        });
        refused.unwrap_or(outcome)
    }
}
