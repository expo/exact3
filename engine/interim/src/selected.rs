//! Entries for an engine built over the interim in its own crate, such as the origin
//! collection's (`engine/interim/origin`). Each is generic, so a host that names no such
//! engine compiles none of them.
use super::*;

impl<S: Answering> Interim<S> {
    /// The runner, once the app is open, for the selected engine's own state.
    #[doc(hidden)]
    pub fn selected_runner(&mut self) -> Option<&mut Runner<S>> {
        self.runner.as_mut()
    }

    /// The runner, once the app is open, for a check of the selected engine.
    #[doc(hidden)]
    pub fn selected_runner_ref(&self) -> Option<&Runner<S>> {
        self.runner.as_ref()
    }

    /// Whether the latest recorded turn wrote a slot, for the selected engine's retry rule.
    #[doc(hidden)]
    pub fn selected_wrote(&self) -> bool {
        self.last_record()
            .is_some_and(|turn| !turn.writes.is_empty())
    }

    /// Run `act` as one recorded turn caused by delivering `ticket`, after the selected
    /// door admitted it. A refused commit is recorded with its cause.
    #[doc(hidden)]
    pub fn selected_delivery<F>(&mut self, ticket: Ticket, act: F) -> Verdict
    where
        F: FnOnce(&mut Runner<S>) -> Result<exact_kernel::CommitReceipt, RunnerError>,
    {
        self.turn(Cause::Deliver(ticket), |me| {
            let Some(runner) = me.runner.as_mut() else {
                return Verdict::Ended;
            };
            match act(runner) {
                Ok(_) => Verdict::Accepted,
                Err(error) => {
                    me.at.refusal = Some(format!("{error:?}"));
                    Verdict::CommitRefused
                }
            }
        })
    }
}
