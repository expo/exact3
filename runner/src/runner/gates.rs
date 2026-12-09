//! Gated tasks (LLP 1092 D7–D10): a task declared `when cond [key=expr]`
//! has a timer only while its gate holds, as an `if` arm has its nodes;
//! a new key restarts it, as a new `for` key makes a new row. Nothing runs
//! when the gate changes: the change arms or drops a deadline.
//!
//! The step runs inside each commit, right after its settlement succeeds
//! and inside the rollback a settlement failure takes, so a refusal here
//! (a key that is no key, a trap) refuses the whole commit and the
//! checkpoint puts the timers back (D8).
//!
//! What a host's clock waits for lives here too: whether there are timers,
//! frame tasks, and the soonest deadline of any of them.

use super::*;

impl<D: DataSource> Runner<D> {
    /// A false gate drops its timer. A newly true gate or changed key arms from this commit's time.
    /// An unchanged gate and key preserve the arm (LLP 1092 D8).
    pub(super) fn gate_step(&mut self) -> Result<(), RunnerError> {
        // A sequence's gate, key and arguments (LLP 1125 D2).
        self.sequence_step()?;
        let mut seen = Vec::new();
        let (indexed, scanned) = if D::selects_timer_index() {
            (self.gated_timer_rows(), &[][..])
        } else {
            (&[][..], self.plan.timers.as_slice())
        };
        let indexed = indexed.iter().map(|&i| (i, &self.plan.timers[i]));
        let scanned = scanned
            .iter()
            .enumerate()
            .filter(|(_, row)| row.gated || row.keyed);
        for (i, row) in indexed.chain(scanned) {
            let on = self
                .eval(row.gate, &[], &[])
                .map_err(|e| e.evaluated(|| format!("task {:?} gate", self.plan.str(row.name))))?
                == Value::Bool(true);
            let key = if row.keyed && on {
                let value = self.eval(row.key, &[], &[]).map_err(|e| {
                    self.record_projection(row.gate, &self.env(&[], &[]));
                    e.evaluated(|| format!("task {:?} key", self.plan.str(row.name)))
                })?;
                match crate::instance::key_text(&value) {
                    Some(k) => Some(k),
                    None => {
                        let env = self.env(&[], &[]);
                        self.record_projection(row.gate, &env);
                        self.record_projection(row.key, &env);
                        return Err(RunnerError::TaskKey {
                            task: self.plan.str(row.name).to_string(),
                        });
                    }
                }
            } else {
                None
            };
            let timer = &self.timers[i];
            #[cfg(test)]
            {
                let gates = &self.clock.timer_visits.gates;
                gates.set(gates.get() + 1);
            }
            if timer.armed != on || timer.key != key {
                seen.push((i, on, key));
            }
        }
        let now = self.now_ms;
        for (i, on, key) in seen {
            self.save_timer(i);
            let t = &mut self.timers[i];
            if !on {
                t.armed = false;
                t.next_ms = f64::INFINITY;
                t.key = None;
            } else {
                t.armed = true;
                t.generation = t.generation.wrapping_add(1);
                t.key = key;
                let row = &self.plan.timers[i];
                if row.frame {
                    // While the agent or a test seeks, the task's next
                    // virtual frame; a presenting host fires it at its
                    // next frame (D10).
                    t.base = now;
                    t.k = 1;
                    t.next_ms = super::virtual_frame(now, 1);
                } else if D::selects_timer_index() && row.change && row.interval_ms == 0 {
                    t.next_ms = self.clock.change_key(now);
                } else {
                    t.next_ms = now + row.interval_ms as f64;
                }
            }
            self.rekey_timer(i);
        }
        Ok(())
    }

    /// Whether the plan has timers (a host then drives `advance`): a task, a
    /// `then`, or a queue's `next` (LLP 1092 D3).
    pub fn has_timers(&self) -> bool {
        !self.plan.timers.is_empty()
            || !self.plan.sequences.is_empty()
            || self.plan.mutations.iter().enumerate().any(|(i, m)| {
                m.then.is_some() || m.mode == MutationMode::Queue || self.is_slate_latest(i)
            })
    }

    pub(super) fn is_slate_latest(&self, m: usize) -> bool {
        self.plan
            .mutation_policy_for(0, exact_plan::MutationsId(m as u32))
            .is_some_and(|p| p.policy == exact_plan::slate_tables::POLICY_LATEST)
    }

    pub(super) fn keep_sleep_for(&self, r: usize) -> bool {
        self.plan
            .load_settlement_for(0, exact_plan::ResourcesId(r as u32))
            .map_or(true, |s| s.keep)
    }

    /// Whether the plan has a frame task (LLP 1073 D4): a host keeps its
    /// frame source running and calls [`Runner::frame`] each frame.
    pub fn wants_frames(&self) -> bool {
        // An idle gated frame task keeps no frame source running (LLP 1092 D10).
        self.plan
           .timers
           .iter()
           .zip(&self.timers)
           .any(|(t, s)| t.frame && s.armed)
            // A font axis moving (LLP 1019 §13 D10).
            || self.text_axes.running()
    }

    /// Soonest timer deadline in this runner's clock domain; no host polling.
    /// A frame task's next virtual frame counts only while the host doesn't
    /// present frames: then its frame source wakes it (LLP 1073 D4).
    /// @ref LLP 1043.000 §3 D8 — hosts wake near the authored timer's due time.
    pub fn timer_due_ms(&self) -> Option<f64> {
        (!self.wake_stops_timers())
            .then(|| self.due_timer(f64::INFINITY, true, !self.clock.presenting))
            .flatten()
            .map(|(_, at)| at)
            .into_iter()
            .chain(self.other_timer_due_ms())
            .reduce(f64::min)
    }

    /// Wake tolerance bounded by every armed timer and other known deadline.
    /// It changes host wakes only; advances retain their nominal due times.
    pub fn timer_tolerance_ms(&self) -> f64 {
        if !self.clock_live() || !self.has_timer_tolerance() {
            return 0.0;
        }
        let Some(due) = self.timer_due_ms() else {
            return 0.0;
        };
        let latest = self
            .timers
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                #[cfg(test)]
                {
                    let visits = &self.clock.timer_visits.tolerance;
                    visits.set(visits.get() + 1);
                }
                !(self.plan.timers[*i].frame && self.clock.presenting) && !self.wake_stops_timers()
            })
            .map(|(i, _)| self.timer_execution(i) + self.plan.timers[i].tolerance_ms as f64)
            .chain(self.other_timer_due_ms())
            .filter(|at| at.is_finite())
            .reduce(f64::min)
            .unwrap_or(due);
        (latest - due).max(0.0)
    }

    /// A coalesced wake on hosts without a tolerance parameter.
    pub fn timer_wake_ms(&self) -> Option<f64> {
        self.timer_due_ms()
            .map(|due| due + self.timer_tolerance_ms())
    }

    fn other_timer_due_ms(&self) -> Option<f64> {
        self.wake_due()
            .into_iter()
            // An input held behind a change action's receipt (`inputs.rs`).
            .chain(self.held_input_due())
            .chain(self.call_due())
            .chain(self.presence_due_ms())
            // A resource a turn over its budget refused, asked again (`overrun.rs`).
            .chain(self.reask_due_ms())
            // An answer waiting on its own timer (`data_timers.rs`).
            .chain(
                self.data_timer_due_ms()
                    .filter(|_| !self.wake_stops_timers()),
            )
            .chain(self.then_due.iter().copied())
            // A drop's hold waits a second for its move (LLP 1094 D8).
            .chain(self.reorder_deadline())
            // A module send the substitute answers after its span.
            .chain(self.span_due())
            .chain(self.live_times.due())
            .chain(
                (self.text_axes.running() && !self.clock.presenting)
                    .then(|| super::virtual_frame(self.now_ms, 1)),
            )
            .chain(self.queues.next_due.iter().copied())
            // A polled module source on the live clock (LLP 1133.009 D10
            // item 7); under the agent a poll never stops a jump.
            .chain(
                self.clock
                    .sample
                    .is_some()
                    .then(|| self.poll_due_ms())
                    .flatten(),
            )
            // The host's process work on the agent's clock (LLP 1133.007 §7),
            // and what it owes, due now so a jump waits for it to land.
            .chain(self.work_due())
            .chain(self.work_owed().then_some(self.now_ms))
            // A sequence's fill, count-in's end, end and answer (LLP 1125 D3).
            .chain([
                self.transport.wake_due(),
                self.transport.ended_due(),
                self.transport.answer_due,
                self.midi.answer_due,
            ])
            .filter(|ms| ms.is_finite())
            .reduce(f64::min)
    }

    /// Each task's next due time, or `None` while it is idle or spent (the
    /// agent's `state.tasks`, D10).
    pub fn tasks(&self) -> Vec<(String, Option<f64>)> {
        self.plan
            .timers
            .iter()
            .zip(&self.timers)
            .map(|(row, t)| {
                let name = self.plan.str(row.name).to_string();
                (name, Some(t.next_ms).filter(|ms| ms.is_finite()))
            })
            .collect()
    }
}
