use crate::source::{AppSources, CallTracker};
use exact_core_engine::Capability;
use exact_engine_api::{Call, Reply, Ticket, Verdict};

/// App sources with independently selected captured deadline and shown receivers.
#[derive(Default)]
pub struct CapturedAppSources<const CLOCK: bool, const SHOWN: bool>(AppSources);

impl<const CLOCK: bool, const SHOWN: bool> CapturedAppSources<CLOCK, SHOWN> {
    #[cfg(exact_app_calls)]
    pub fn take_ticket_visits(&self, seed: bool) -> usize {
        self.0.take_ticket_visits(seed)
    }

    /// Why the delivery to `ticket` was refused, when its answer did not fit its call.
    pub fn refusal(&self, ticket: Ticket) -> Option<&str> {
        self.0.refusal(ticket)
    }
}

impl<const CLOCK: bool, const SHOWN: bool> CallTracker for CapturedAppSources<CLOCK, SHOWN> {
    fn record_issued(&mut self, calls: &[Call<Capability>]) {
        self.0.record_issued(calls);
    }
    fn record_delivery(&mut self, ticket: Ticket, verdict: Verdict, reply: &Reply) {
        self.0.record_delivery(ticket, verdict, reply);
    }
}
