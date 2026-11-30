use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

use exact_sync_api::Edit;

use crate::store::Fate;
use crate::wire::{Response, Rows};

use super::{apply_edits, keeps, rows_after};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Watermark {
    pub last: u64,
    pub frontier: u64,
    pub position: u64,
}

/// The image given by the app calls and decoded replies at one cut point.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Summary {
    pub last: u64,
    pub kept: BTreeMap<u64, u8>,
    pub dismissed: BTreeSet<u64>,
    pub altered: bool,
    pub(crate) frontier: u64,
    pub(crate) position: u64,
    pub(crate) device_only: Rows,
    pub(crate) confirmed: Rows,
    pub(crate) acknowledged: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Effect {
    Certify,
    Act,
    ImportPending,
    Dismiss(u64),
    Edit,
    Install { reply: Response, altered: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AppliedBatch {
    effect: Effect,
    edits: Vec<Edit>,
    fate: Fate,
}

impl AppliedBatch {
    pub(crate) fn new(effect: Effect, edits: &[Edit], fate: Fate) -> Self {
        Self {
            effect,
            edits: edits.to_vec(),
            fate,
        }
    }

    pub(crate) fn apply(&self, summary: &mut Summary) -> bool {
        let strict = match &self.effect {
            Effect::Certify | Effect::Edit => true,
            Effect::Act | Effect::ImportPending => {
                summary.last += 1;
                true
            }
            Effect::Dismiss(number) => {
                summary.kept.remove(number);
                summary.dismissed.insert(*number);
                true
            }
            Effect::Install { reply, altered } => {
                let kept = keeps(reply, summary.frontier);
                let strict = !kept.is_empty();
                summary.kept.extend(kept);
                summary.frontier = reply.frontier;
                summary.position = reply.position;
                summary.confirmed = rows_after(&summary.confirmed, reply);
                summary.altered |= altered;
                strict
            }
        };
        if !self.edits.is_empty() {
            summary.device_only = apply_edits(&summary.device_only, &self.edits);
        }
        if strict {
            summary.acknowledged = summary.frontier;
        }
        strict
    }
}

#[derive(Clone, Debug)]
struct CutPoint {
    _batch: Option<AppliedBatch>,
    summary: Summary,
}

// Intern the cut images. Two replies can give the same image at a cut point
// even when their bases or the delivery fates differ.
impl PartialEq for CutPoint {
    fn eq(&self, other: &Self) -> bool {
        self.summary == other.summary
    }
}

impl Eq for CutPoint {}

impl Hash for CutPoint {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.summary.hash(state);
    }
}

/// The durable prefix folds to one image. Every tentative batch has its own cut
/// point. A flush moves the durable image without changing the strict floor.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Ledger {
    base: Summary,
    tail: Vec<CutPoint>,
    floor: Watermark,
}

impl Ledger {
    pub(crate) fn current(&self) -> &Summary {
        self.tail.last().map_or(&self.base, |point| &point.summary)
    }

    pub(crate) fn cut_points(&self) -> usize {
        self.tail.len() + 1
    }

    pub(crate) fn floor(&self) -> Watermark {
        self.floor
    }

    pub(crate) fn import(summary: Summary) -> Self {
        Self {
            tail: vec![CutPoint {
                _batch: None,
                summary,
            }],
            ..Self::default()
        }
    }

    pub(crate) fn cut(&mut self, keep: usize) {
        self.tail.truncate(keep);
    }

    pub(crate) fn flush(&mut self) {
        self.base = self
            .tail
            .pop()
            .expect("flush has a tentative batch")
            .summary;
        self.tail.clear();
    }

    pub(crate) fn applied(&mut self, batch: AppliedBatch) {
        let mut summary = self.current().clone();
        let strict = batch.apply(&mut summary);
        if strict && batch.fate == Fate::Returned {
            self.floor = Watermark {
                last: summary.last,
                frontier: summary.frontier,
                position: summary.position,
            };
            self.base = summary;
            self.tail.clear();
        } else {
            self.tail.push(CutPoint {
                _batch: Some(batch),
                summary,
            });
        }
    }
}
