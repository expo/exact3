use super::*;
use exact_scene::{Observed, Phase, Target};
#[cfg(exact_native)]
use input_slots::{field_completion, FieldObservation};

#[cfg(exact_native)]
pub(super) trait FieldProgress<S: Answering> {
    fn contains(&self, node: u32, generation: u32) -> bool;
    fn applied(&mut self, node: u32, generation: u32);
    fn published(&mut self);
    fn refused(&mut self, revision: u64);
    fn was_refused(&self, revision: u64) -> bool;
    fn completion_generation(&self, session: u64) -> Result<Option<u32>, String>;
    fn observation(&self) -> Option<FieldObservation<S>>;
    fn admit_shown(&self, record: Observation, revision: u64, generation: u32) -> Verdict;
    fn drops_superseded(&self, engine: &Interim<S>, event: &Event) -> bool;
}

#[cfg(exact_native)]
pub(super) struct BoundFields {
    edits: Vec<u64>,
    refused: Vec<u64>,
    completes: bool,
}

#[cfg(exact_native)]
impl BoundFields {
    pub(super) fn new(completes: bool) -> Self {
        Self {
            edits: Vec::new(),
            refused: Vec::new(),
            completes,
        }
    }
}

#[cfg(exact_native)]
impl<S: Answering> FieldProgress<S> for BoundFields {
    fn completion_generation(&self, session: u64) -> Result<Option<u32>, String> {
        self.completes
            .then(|| dialog_presentation::publication_generation(session))
            .transpose()
    }

    fn contains(&self, node: u32, generation: u32) -> bool {
        contains_edit(self.edits.iter(), mount(node, generation))
    }

    fn applied(&mut self, node: u32, generation: u32) {
        let key = mount(node, generation);
        if self.edits.last() != Some(&key) {
            self.edits.push(key);
        }
    }

    fn published(&mut self) {
        self.edits.clear();
    }

    fn refused(&mut self, revision: u64) {
        // A refusal consumes the current flight, so these revisions strictly increase.
        self.refused.push(revision);
    }

    fn was_refused(&self, revision: u64) -> bool {
        self.refused.binary_search(&revision).is_ok()
    }

    fn observation(&self) -> Option<FieldObservation<S>> {
        self.completes
            .then_some(Interim::dispatch_completed_observation)
    }

    fn admit_shown(&self, record: Observation, revision: u64, generation: u32) -> Verdict {
        field_completion::admit_shown_field_observation(record, revision, generation)
    }

    fn drops_superseded(&self, engine: &Interim<S>, event: &Event) -> bool {
        let Event::Observed { record, .. } = event else {
            return false;
        };
        self.completes
            && field_completion::completed_value(record)
            && engine.raw_field_generation(record.node) == Some(record.node_generation)
            && engine.runner.as_ref().is_some_and(|runner| {
                runner
                    .handlers_of(record.node)
                    .contains(&exact_plan::EventKind::Change)
            })
    }
}

#[cfg(exact_native)]
fn mount(node: u32, generation: u32) -> u64 {
    (u64::from(node) << 32) | u64::from(generation)
}

#[cfg(exact_native)]
fn contains_edit<'a>(mut edits: impl Iterator<Item = &'a u64>, key: u64) -> bool {
    edits.any(|&edit| edit == key)
}

impl<S: Answering> Interim<S> {
    /// Ask in the call that takes a revision, using the displayed field target.
    /// Keep the live text while an edit waits in the queue or for its result to be taken.
    /// Ask again after every run for a deferred field. A refusal or drop may publish nothing.
    /// Trusted raw text addresses the live generation of its wire node when dispatched.
    /// A carrier that holds posted input outside the engine queue answers for its own list.
    pub fn field_edit_queued(&self, target: Target) -> bool {
        #[cfg(exact_native)]
        if self
            .input_slots
            .fields
            .as_ref()
            .is_some_and(|fields| fields.contains(target.node, target.generation))
        {
            return true;
        }
        self.posted_field_edit(target)
    }

    /// Whether an edit for this field is in the posted FIFO.
    pub fn posted_field_edit(&self, target: Target) -> bool {
        let session = self.scene.session();
        matches_edit(self.at.queue.iter(), session, target, || {
            self.raw_field_generation(target.node)
                .is_none_or(|generation| generation == target.generation)
        })
    }

    pub(super) fn raw_field_generation(&self, node: Node) -> Option<u32> {
        // Removed wire nodes can still have an edit awaiting dispatch.
        self.runner
            .as_ref()?
            .kernel()
            .arena()
            .key_of(node)
            .map(|key| key.generation)
    }

    /// The companion publisher made its current scene available, or found no change.
    #[cfg(exact_native)]
    #[doc(hidden)]
    pub fn field_publication_taken(&mut self) {
        if let Some(fields) = &mut self.input_slots.fields {
            fields.published();
        }
    }
}

#[inline(always)]
pub(super) fn matches_edit<'a>(
    events: impl Iterator<Item = &'a Event>,
    session: u64,
    target: Target,
    raw_generation: impl Fn() -> bool,
) -> bool {
    let mut raw_matches = None;
    for event in events {
        let matches = match event {
            Event::Text { node, .. } => {
                *node == target.node && *raw_matches.get_or_insert_with(&raw_generation)
            }
            Event::Shown {
                generation, input, ..
            } => {
                *generation == target.generation
                    && matches!(input.as_ref(), Event::Text { node, .. } if *node == target.node)
            }
            Event::Observed { record, .. } => {
                record.session == session
                    && record.node == target.node
                    && record.node_generation == target.generation
                    && matches!(
                        (Observed::of(record.kind), Phase::of(record.phase)),
                        (
                            Some(Observed::Value),
                            Some(Phase::Began | Phase::Changed | Phase::Completed)
                        ) | (Some(Observed::Composition), Some(Phase::Completed))
                    )
            }
            Event::Press { .. } | Event::Back | Event::Scroll { .. } | Event::Clock { .. } => false,
            #[cfg(exact_native)]
            Event::Native { .. } => false,
            #[cfg(exact_native)]
            Event::Submit { .. } => false,
        };
        if matches {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, time::Instant};

    fn count<const RESCAN: bool>() {
        for queued in [2, QUEUE_BOUND] {
            let queue = VecDeque::from(vec![Event::Back; queued]);
            let reads = Cell::new(0);
            let events = queue
                .iter()
                .chain(queue.iter().take(usize::from(RESCAN) * queued));
            let start = Instant::now();
            assert!(!matches_edit(
                events.inspect(|_| reads.set(reads.get() + 1)),
                1,
                Target::new(1, 1, 1),
                || unreachable!("there is no raw text"),
            ));
            let elapsed = start.elapsed();
            eprintln!("queued={queued} visits={} {elapsed:?}", reads.get());
            assert_eq!(reads.get(), queued, "one visit per queued event");
        }
    }

    #[test]
    fn queued_edit_scan_visits_each_event_at_most_once() {
        count::<false>();
    }

    #[test]
    #[should_panic(expected = "one visit per queued event")]
    fn seeded_second_scan_exceeds_the_queue_work_bound() {
        count::<true>();
    }
    #[cfg(exact_native)]
    fn count_applied<const RESCAN: bool>() {
        fn progress(fields: &mut BoundFields) -> &mut dyn FieldProgress<Declared> {
            fields
        }
        for edited in [8, 64] {
            let mut fields = BoundFields::new(false);
            for node in 1..=edited {
                progress(&mut fields).applied(node, 2);
                progress(&mut fields).applied(node, 2);
            }
            assert_eq!(fields.edits.len(), edited as usize);
            let reads = Cell::new(0);
            let edits = fields.edits.iter().chain(
                fields
                    .edits
                    .iter()
                    .take(usize::from(RESCAN) * edited as usize),
            );
            let start = Instant::now();
            assert!(!contains_edit(
                edits.inspect(|_| reads.set(reads.get() + 1)),
                mount(0, 2)
            ));
            eprintln!(
                "edited={edited} visits={} {:?}",
                reads.get(),
                start.elapsed()
            );
            assert_eq!(reads.get(), edited, "one lookup visit per stored edit");
            assert!(progress(&mut fields).contains(edited, 2));
            assert!(!progress(&mut fields).contains(edited, 1));
            progress(&mut fields).published();
            assert!(!progress(&mut fields).contains(edited, 2));
        }
    }

    #[cfg(exact_native)]
    #[test]
    fn progress_visits_only_edits_since_the_last_take() {
        count_applied::<false>();
    }

    #[cfg(exact_native)]
    #[test]
    #[should_panic(expected = "one lookup visit per stored edit")]
    fn seeded_second_progress_scan_exceeds_the_edit_lookup_bound() {
        count_applied::<true>();
    }
}
