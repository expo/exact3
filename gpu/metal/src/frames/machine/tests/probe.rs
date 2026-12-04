//! What the glue's checks on a real display link read of the machine: the
//! machine's own text holds none of it.
use super::super::Machine;

impl Machine {
    pub(in crate::frames) fn paused(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.running.is_none())
    }
    pub(in crate::frames) fn pending(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.pending.is_some())
    }
    pub(in crate::frames) fn due(&self) -> Option<u64> {
        self.source.as_ref()?.pending.map(|update| update.due)
    }
    pub(in crate::frames) fn interval(&self) -> u64 {
        self.source.as_ref().map_or(0, |s| s.period)
    }
}
