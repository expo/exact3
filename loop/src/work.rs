//! Development counters belong to one gate invocation; release builds omit them.
use serde::{Deserialize, Serialize};
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counts {
    pub file_content_reads: u64,
    pub bytes_hashed: u64,
    pub object_id_lookups: u64,
    pub git_subprocesses: u64,
    pub revision_check_file_visits: u64,
    pub main_history_calls: u64,
    pub changed_input_projections: u64,
    pub replay_admission_visits: u64,
    pub replay_timing_lines: u64,
    pub apple_trace_files: u64,
    pub apple_trace_rows: u64,
    pub apple_trace_rename_visits: u64,
}

#[cfg(test)]
#[path = "work/selection_tests.rs"]
mod selection;
#[cfg(test)]
pub(crate) use selection::{SelectionCounts, SelectionWork};

macro_rules! count_selection {
    ($counter:expr) => {
        #[cfg(test)]
        {
            $counter;
        }
    };
}
pub(crate) use count_selection;

#[derive(Default)]
pub(crate) struct Work {
    #[cfg(test)]
    pub(crate) discovery_elapsed: std::time::Duration,
    #[cfg(test)]
    pub(crate) seed_exhaustive_reads: bool,
    #[cfg(test)]
    pub(crate) fixture_processor_bounds: bool,
    #[cfg(test)]
    pub(crate) fixture_unit_commands: bool,
    #[cfg(test)]
    pub(crate) seed_extra_confirmations: bool,
    #[cfg(test)]
    pub(crate) replay_workers: Option<usize>,
    #[cfg(test)]
    pub(crate) seed_replay_scans: bool,
    #[cfg(test)]
    pub(crate) seed_apple_trace_scans: bool,
    listings: std::cell::RefCell<std::collections::BTreeMap<String, String>>,
    #[cfg(debug_assertions)]
    counts: std::cell::RefCell<Counts>,
}
impl Work {
    pub(crate) fn add(&self, update: impl FnOnce(&mut Counts)) {
        #[cfg(debug_assertions)]
        update(&mut self.counts.borrow_mut());
        #[cfg(not(debug_assertions))]
        let _ = update;
    }
    pub(crate) fn listing(
        &self,
        root: &std::path::Path,
        tree: &str,
        deadline: Option<std::time::Instant>,
    ) -> Result<String, String> {
        if let Some(listing) = self.listings.borrow().get(tree) {
            return Ok(listing.clone());
        }
        self.add(|c| c.object_id_lookups += 1);
        let listing = self.capture(root, &["git", "ls-tree", "-r", "-z", tree], &[], deadline)?;
        self.listings.borrow_mut().insert(tree.into(), listing.clone());
        Ok(listing)
    }
    pub(crate) fn capture(
        &self,
        root: &std::path::Path,
        args: &[&str],
        env: &[(&str, &std::path::Path)],
        deadline: Option<std::time::Instant>,
    ) -> Result<String, String> {
        if args.first() == Some(&"git") {
            self.add(|c| c.git_subprocesses += 1);
        }
        crate::process::capture(root, args, env, deadline)
    }
    pub(crate) fn capture_lossy(
        &self,
        root: &std::path::Path,
        args: &[&str],
        env: &[(&str, &std::path::Path)],
        deadline: Option<std::time::Instant>,
    ) -> Result<String, String> {
        if args.first() == Some(&"git") {
            self.add(|c| c.git_subprocesses += 1);
        }
        crate::process::capture_lossy(root, args, env, deadline)
    }
    #[cfg(debug_assertions)]
    pub(crate) fn counts(&self) -> Counts {
        self.counts.borrow().clone()
    }
}
