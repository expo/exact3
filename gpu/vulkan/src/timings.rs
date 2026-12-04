//! Bounded per-chain tracking of queued presents awaiting `VK_GOOGLE_display_timing`
//! results (LLP 1187.001 B5).
use exact_gpu_device::{Presentation, SubmissionId};
use std::collections::VecDeque;

/// Maximum unanswered presents tracked per swapchain (`MAX_TIMING_INFOS = 10` in Android).
pub(crate) const MAX_AWAITING: usize = 10;

/// Two-second fallback timeout matching `FrameExecutor::expires`.
pub(crate) const TIMING_TIMEOUT_NS: u64 = 2_000_000_000;

/// One completed presentation timing reported by `vkGetPastPresentationTimingGOOGLE` or a double.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PastTiming {
    pub present_id: u32,
    pub actual_present_time: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Awaiting {
    present_id: u32,
    submission: SubmissionId,
    expires: u64,
}

/// FIFO queue of at most [`MAX_AWAITING`] presents on one chain awaiting a shown time.
#[derive(Default)]
pub(crate) struct TimingQueue {
    entries: VecDeque<Awaiting>,
}

impl TimingQueue {
    pub fn next_present_id(counter: &mut u32) -> u32 {
        *counter = counter.wrapping_add(1).max(1);
        *counter
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Records a queued picture. If at capacity ([`MAX_AWAITING`]), retires the oldest entry
    /// so it may be answered [`Presentation::NotReported`] and returns its submission id.
    pub fn push(
        &mut self,
        present_id: u32,
        submission: SubmissionId,
        now: u64,
    ) -> Option<SubmissionId> {
        let evicted = (self.entries.len() >= MAX_AWAITING)
            .then(|| self.entries.pop_front().map(|e| e.submission))
            .flatten();
        self.entries.push_back(Awaiting {
            present_id,
            submission,
            expires: now.saturating_add(TIMING_TIMEOUT_NS),
        });
        evicted
    }

    /// Matches reported past timings (including out-of-order arrivals), removing each
    /// matched submission so it is answered at most once.
    pub fn apply(&mut self, past: &[PastTiming]) -> Vec<(SubmissionId, Presentation)> {
        let mut out = Vec::new();
        for item in past {
            if let Some(pos) = self
                .entries
                .iter()
                .position(|entry| entry.present_id == item.present_id)
                && let Some(entry) = self.entries.remove(pos)
            {
                let outcome = if item.actual_present_time == 0 {
                    Presentation::NotReported
                } else {
                    Presentation::Presented {
                        at: item.actual_present_time,
                    }
                };
                out.push((entry.submission, outcome));
            }
        }
        out
    }

    /// Retires every entry whose timeout has reached `now`, preserving order.
    pub fn expire(&mut self, now: u64) -> Vec<SubmissionId> {
        let mut expired = Vec::new();
        let mut idx = 0;
        while idx < self.entries.len() {
            if self.entries[idx].expires <= now {
                if let Some(entry) = self.entries.remove(idx) {
                    expired.push(entry.submission);
                }
            } else {
                idx += 1;
            }
        }
        expired
    }

    /// Retires all remaining entries on chain replacement, detach, or device loss.
    pub fn retire_all(&mut self) -> Vec<SubmissionId> {
        self.entries.drain(..).map(|e| e.submission).collect()
    }

    /// Expiry deadline for `submission` if it is still awaiting a timing result.
    pub fn expiry(&self, submission: SubmissionId) -> Option<u64> {
        self.entries
            .iter()
            .find(|e| e.submission == submission)
            .map(|e| e.expires)
    }
}

#[cfg(test)]
mod tests {
    use super::TimingQueue;
    use exact_gpu_device::SubmissionId;

    #[test]
    fn empty_and_len_match_pushed_count() {
        let mut q = TimingQueue::default();
        assert_eq!(q.len(), 0);
        q.push(1, SubmissionId(1), 10);
        assert_eq!(q.len(), 1);
    }
}
