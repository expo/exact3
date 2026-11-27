use super::*;

#[doc(hidden)]
pub trait TicketHistory {
    fn finished_ticket(&mut self, ticket: Ticket, verdict: Verdict);
    fn ticket_verdict(&self, ticket: Ticket) -> Option<Verdict>;
    #[cfg(exact_app_calls)]
    fn keep_finished_tickets(&self) -> bool;
    #[cfg(exact_app_calls)]
    fn visit_ticket(&self);
}

macro_rules! declared_history {
    ($($head:tt)*) => { $($head)* {
    fn finished_ticket(&mut self, _: Ticket, _: Verdict) {}
    fn ticket_verdict(&self, _: Ticket) -> Option<Verdict> {
        None
    }
    #[cfg(exact_app_calls)]
    fn keep_finished_tickets(&self) -> bool {
        false
    }
    #[cfg(exact_app_calls)]
    fn visit_ticket(&self) {}
    } };
}
declared_history!(impl TicketHistory for Declared);
declared_history!(impl<const CLOCK: bool, const SHOWN: bool> TicketHistory for CapturedInputs<CLOCK, SHOWN>);

impl<S: Answering> Interim<S> {
    #[inline(always)]
    pub(super) fn ticket_cancelled(runner: &Runner<S>, ticket: Ticket, status: Verdict) -> bool {
        #[cfg(exact_app_calls)]
        runner.data_ref().visit_ticket();
        status == Verdict::Queued && !runner.holds(ticket)
    }

    #[inline(always)]
    pub(super) fn keep_cancelled(
        at: &mut Ledger,
        replies: &mut Option<Box<ReplyBook<S::Clock>>>,
        runner: Option<&mut Runner<S>>,
        tickets: &[Ticket],
    ) {
        at.cancelled.extend(tickets);
        if S::CALLS {
            if let Some(runner) = runner {
                for &ticket in tickets {
                    Self::retire_ticket(at, replies, runner, ticket, Verdict::Cancelled);
                }
            }
        }
    }

    pub(super) fn retire_ticket(
        at: &mut Ledger,
        replies: &mut Option<Box<ReplyBook<S::Clock>>>,
        runner: &mut Runner<S>,
        ticket: Ticket,
        verdict: Verdict,
    ) {
        #[cfg(exact_app_calls)]
        if runner.data_ref().keep_finished_tickets() {
            return;
        }
        at.issued.remove(&ticket);
        if let Some(replies) = replies {
            replies.forget(ticket);
        }
        runner.data().finished_ticket(ticket, verdict);
    }

    pub(super) fn past_ticket(&self, ticket: Ticket) -> Verdict {
        if S::CALLS {
            if let Some(verdict) = self
                .runner
                .as_ref()
                .and_then(|r| r.data_ref().ticket_verdict(ticket))
            {
                return verdict;
            }
        }
        Verdict::UnknownCapability
    }
}
