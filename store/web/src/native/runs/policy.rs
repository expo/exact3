//! Format 1's rules over the list (LLP 1172.026.004 §5), read from the tables' sums: a
//! run's level from its weight, the flush's place, the join of three, the merge of a pair
//! that is due and the merge down that deletes owe. One job runs at a time here, so no
//! run is ever held by a job in flight.
use super::{Parts, Run};
use crate::maintenance::Job;
use crate::Options;

/// The runs of the newest level that one merge joins, once the leading runs are so many.
const JOIN: usize = 3;

impl Parts {
    pub(crate) fn level(run: &Run, options: &Options) -> u8 {
        let (weight, first) = (run.sums.bytes, options.level_bytes);
        let next = first.saturating_mul(options.level_ratio.get());
        u8::from(weight >= first) + u8::from(weight >= next)
    }

    /// The leading runs of the newest level.
    fn small(&self, options: &Options) -> usize {
        let small = |run: &&Run| Self::level(run, options) == 0;
        self.list.iter().take_while(small).count()
    }

    /// The job of the flush: a run of its own where the list has a place, and in a full
    /// list the leading runs of the newest level. Where there are none it waits for the
    /// merge that is due, and with none due it takes every run.
    pub(crate) fn flush_job(&self, options: &Options) -> Option<Job> {
        let runs = self.list.len();
        // A flush in progress goes on; beside a merge, only a run of its own.
        if let Some(job) = self.merging() {
            if job.frozen {
                return Some(job);
            }
            return (runs < options.list_runs).then_some(Job {
                frozen: true,
                from: 0,
                to: 0,
            });
        }
        let to = match (runs < options.list_runs, self.small(options)) {
            (true, _) => 0,
            (false, 0) if self.merge_job(options).is_some() => return None,
            (false, 0) => runs,
            (false, small) => small,
        };
        Some(Job {
            frozen: true,
            from: 0,
            to,
        })
    }

    /// The merge between levels that is owed, by format 1's rule: the oldest pair that is
    /// due, a run at the level of the run after it or owing for its deletes, and otherwise
    /// the join of the newest level's leading runs once they are three, or two where one
    /// of them owes.
    pub(crate) fn merge_job(&self, options: &Options) -> Option<Job> {
        if let Some(job) = self.merging() {
            return (!job.frozen).then_some(job);
        }
        let last = self.list.len().checked_sub(1)?;
        let deletes = options.level_deletes;
        let owes = |at: usize| {
            let (run, next) = (&self.list[at], &self.list[at + 1]);
            let count = deletes.max(next.sums.rows / options.level_deletes_share);
            run.adjacent.get() > deletes || run.sums.deletes > count
        };
        let small = self.small(options);
        let leads = |at: usize| at < small && small > 1;
        let due = |&at: &usize| {
            let level =
                Self::level(&self.list[at], options) >= Self::level(&self.list[at + 1], options);
            (level && at + 1 >= small) || (owes(at) && !leads(at))
        };
        let pair = (0..last).rev().find(due).map(|from| Job {
            frozen: false,
            from,
            to: from + 2,
        });
        let joins = small >= JOIN || (0..small.min(last)).any(|at| owes(at) && leads(at));
        pair.or(joins.then_some(Job {
            frozen: false,
            from: 0,
            to: small,
        }))
    }
}
