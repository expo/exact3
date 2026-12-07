//! Runtime resource rows; the compiled plan contains declarations only.
use super::*;

#[derive(Clone, Default)]
pub(crate) struct ResourceRow {
    pub(super) state: Option<ResourceState>,
    pub(super) value: Option<crate::held::Held>,
    /// Failed arguments suppress another ask until they change or refresh.
    pub(super) failed_args: Option<Vec<Value>>,
    pub(super) failed_why: Option<crate::failure::Failure>,
    pub(super) pending: bool,
    pub(super) current: bool,
    pub(super) overlay: Option<writes::OverlayCache>,
    /// Store dependence determines what the bake may keep.
    pub(super) store_reader: bool,
    /// Once randomness was drawn, even by a refused call, bake cannot keep an answer.
    pub(super) entropy_reader: bool,
    /// Its own ask read what the store holds (a secret, a file, a
    /// database), not only randomness.
    pub(super) contents_reader: bool,
    /// `contents_reader` is known: it was asked in this run, or a reload
    /// carried, or a rendered page says, what its last ask read.
    pub(super) reads_known: bool,
    /// Topics watched by this answer; an announcement asks this row again.
    pub(super) watching: Vec<String>,
    /// A stand-in waiting for its source to become ready.
    pub(super) stale: bool,
    /// No answer yet because the source is not ready: the resource reads pending.
    pub(super) awaiting: bool,
    /// Its kept entry, waiting for its identifying arguments (LLP 1027.005 D3).
    pub(super) waiting: Option<super::kept_wait::Waiting>,
    /// Its kept seed was admitted this launch: departing its identity
    /// consumes it (LLP 1027.005 D3).
    pub(super) kept_admitted: bool,
    pub(super) member: Option<each::Member>,
    /// While a boot from a rendered page settles, a list's answers for the
    /// elements it makes (LLP 1048.000 D6). Boxed: every commit copies each
    /// row, and only a list's row during a boot holds them.
    pub(super) page_answers: Option<Box<each::PageAnswers>>,
    pub(super) inspection: crate::perf::ResourceWork,
}

impl<D: DataSource> Runner<D> {
    /// Whether resource `name` observed device state (secrets, filesystem,
    /// or SQLite). Bake marks its compiled value as a placeholder, refreshed
    /// when the data source becomes ready (LLP 1018 D4 / LLP 1027 D4).
    pub fn resource_reads_store(&self, name: &str) -> bool {
        self.resource_rows()
            .position(|r| self.plan.str(r.name) == name)
            .is_some_and(|i| self.resources[i].store_reader)
    }

    /// Whether resource `name` drew secure randomness (LLP 1069.005 D2):
    /// a device read whose value bake leaves out of the plan, so no random
    /// value is shared by every install; the device asks it.
    pub fn resource_draws_entropy(&self, name: &str) -> bool {
        self.resource_rows()
            .position(|r| self.plan.str(r.name) == name)
            .is_some_and(|i| self.resources[i].entropy_reader)
    }

    /// Runtime rows include list members; declaration walks use the plan.
    pub(super) fn resource_row(&self, i: usize) -> &exact_plan::ResourcesRow {
        if let Some(member) = &self.resources[i].member {
            &member.row
        } else {
            &self.plan.resources[i]
        }
    }

    pub(super) fn resource_rows(&self) -> impl Iterator<Item = &exact_plan::ResourcesRow> {
        (0..self.resources.len()).map(|i| self.resource_row(i))
    }

    /// Whether a change to the store asks resource `i` again: its own ask
    /// read what the store holds, not only randomness, since a draw asks
    /// nothing again (LLP 1069.005 D2). A reader the plan marked, whose reads
    /// are not yet known, counts as one that read. A resource whose
    /// arguments read such a reader is asked when they change, as any
    /// resource is: a store change gives it nothing new to read.
    pub(super) fn asks_on_store_change(&self, i: usize) -> bool {
        let row = &self.resources[i];
        row.store_reader && (row.contents_reader || !row.reads_known)
    }

    /// What an ask of resource `i` read, from the store's counts before it:
    /// any read makes it the device's, and one beyond its draws of
    /// randomness a reader of what the store holds. Returns whether this ask
    /// read what the store holds.
    pub(super) fn note_reads(
        &mut self,
        i: usize,
        reads_before: usize,
        draws_before: usize,
    ) -> bool {
        let reads = self.store.reads() - reads_before;
        let draws = self.store.entropy_draws() - draws_before;
        let row = &mut self.resources[i];
        row.store_reader |= reads > 0;
        row.entropy_reader |= draws > 0;
        row.contents_reader |= reads > draws;
        row.reads_known = true;
        reads > draws
    }

    /// What resource `i`'s answer from a rendered page read, which the render
    /// knew: what the store holds when the page lists it in `readers` (LLP
    /// 1048.000 D6), else nothing a store change asks it again for.
    pub(super) fn seed_reads(&mut self, i: usize, contents: bool) {
        let row = &mut self.resources[i];
        row.store_reader |= contents;
        row.contents_reader = contents;
        row.reads_known = true;
    }
}

/// Reuse follows the arguments currently asked, not an earlier cached answer.
pub fn same_resource_arguments(asked: &[Value], now: &[Value]) -> bool {
    asked == now
}
/// A closed resource gate clears the failure attached to its last ask.
pub fn clear_closed_failure<T>(failure: &mut Option<T>) {
    *failure = None;
}

impl ResourceState {
    pub(super) fn answered_args(&self) -> &[Value] {
        self.answered_for.as_deref().unwrap_or(&self.args)
    }
}

impl<D: DataSource> Runner<D> {
    /// Release each compiled resource value that nothing outside the
    /// runner holds any more (`crate::held`): a live answer replaced it on
    /// screen, or a source adopted it and answers its edits another way.
    /// The plan's bytes stay; a later read decodes them again. After an
    /// update, when what the tree shows is what it last saw.
    pub(super) fn release_compiled(&mut self) {
        for i in 0..self.resources.len() {
            let row = &mut self.resources[i];
            let (Some(state), Some(read)) = (row.state.as_mut(), row.value.as_mut()) else {
                continue;
            };
            let Some(released) = state.value.released() else {
                continue;
            };
            // Every copy must go, or the value stays: the settled state and
            // what expressions read share one cell (settle_pass).
            if !crate::held::Held::same(read, &state.value) {
                continue;
            }
            state.value = released.clone();
            *read = released.clone();
            if let Some(tree) = self.tree.as_mut() {
                tree.release_resource(i, &released);
            }
        }
    }
}
