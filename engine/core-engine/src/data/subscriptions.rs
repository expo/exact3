//! Ordered module samples use a live resource lease. A reply ends the lease.
use super::*;

impl<const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<true, EDITS, ROUTES, SELECT>
{
    /// The first sample is numbered 1. A rejected proposal consumes no sequence.
    /// A new resource generation gets a fresh ticket, even for an identical source.
    pub fn publish_module_value(
        &mut self,
        cap: &Capability,
        sequence: u64,
        value: exact_plan::Value,
    ) -> Verdict {
        if let Err(verdict) = self.check_reply_admitted_data(cap) {
            return verdict;
        }
        let Some(session) = self.session.as_mut() else {
            return Verdict::OwnerGone;
        };
        let Some(exact_core_plan::WorkTarget::Resource(index)) = session.work_target(cap.record)
        else {
            return Verdict::AppRefused;
        };
        let ticket = cap.record.ticket();
        let previous = self
            .module_samples
            .get(&index)
            .filter(|(t, _)| *t == ticket)
            .map_or(0, |(_, s)| *s);
        if previous.checked_add(1) != Some(sequence) {
            return Verdict::Dropped;
        }
        if session.publish_module_value(cap.record, value).is_err() {
            return Verdict::CommitRefused;
        }
        self.module_samples.insert(index, (ticket, sequence));
        self.view.status.changed(false);
        Verdict::Accepted
    }
}

impl<const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<false, EDITS, ROUTES, SELECT>
{
    pub fn publish_module_value(
        &mut self,
        _: &Capability,
        _: u64,
        _: exact_plan::Value,
    ) -> Verdict {
        Verdict::AppRefused
    }
}
