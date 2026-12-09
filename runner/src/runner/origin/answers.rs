//! Runner answer-delivery bridge delegating to [`exact_origin_state::OriginState`].

use super::*;

impl<D: DataSource> Runner<D> {
    /// Apply a port answer (LLP 1172.026.006 §4–6): the port's facts at once, its
    /// projection in its own turn, owed until a turn that carries it stands.
    #[doc(hidden)]
    pub fn origin_answer(&mut self, answer: OriginAnswer) -> Result<CommitReceipt, RunnerError> {
        let refuse = |why: &str| RunnerError::Data {
            resource: "collection".into(),
            error: DataError::Unavailable(why.into()),
        };
        let Some(state) = self.origin() else {
            return Err(refuse("this runner has no collection"));
        };
        let current = state.declaration().current;
        let shown_current = matches!(self.slots[current.0 as usize], Value::Bool(true));
        let state = self.origin_mut().expect("present");
        let (should_publish, journal, what) = state.apply_answer_pure(answer, shown_current);
        if !should_publish {
            return Ok(CommitReceipt::default());
        }
        let result = self.publish_owed(what, journal, false);
        let stood = result
            .as_ref()
            .map_or_else(RunnerError::committed, |_| true);
        self.arm_next(stood);
        result
    }

    /// One turn that publishes everything owed; if it is refused, all of it stays owed.
    pub(super) fn publish_owed(
        &mut self,
        what: &str,
        journal: Option<String>,
        mark_refused: bool,
    ) -> Result<CommitReceipt, RunnerError> {
        let reads = self.begin_projection_reads();
        let state = self.origin_mut().expect("present");
        state.set_projection_reads(reads);
        let owed = state.begin_publish();
        let checkpoint = self.checkpoint();
        for (slot, value) in &owed {
            self.slots[slot.0 as usize] = value.clone();
        }
        if let Some(line) = journal {
            self.log(line);
        }
        let result = self
            .settle(false)
            .and_then(|_| self.gate_step())
            .and_then(|_| self.update());
        let stood = self.conclude(checkpoint, &result);
        self.log_outcome(what, &result);
        let reads = self
            .origin_mut()
            .expect("present")
            .take_projection_reads::<ProjectionReads>();
        let status = reads
            .filter(|_| !stood)
            .and_then(|reads| self.kept_reply_status(*reads))
            .map(Box::new);
        let state = self.origin_mut().expect("present");
        state.set_reply_status(status);
        let facts = state.conclude_publish(owed, stood, mark_refused);
        for (slot, value) in facts {
            self.slots[slot.0 as usize] = value;
        }
        result
    }
}

#[cfg(test)]
#[path = "answers_tests.rs"]
mod tests;
