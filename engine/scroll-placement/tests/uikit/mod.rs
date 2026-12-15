//! The UIKit consumer of placement rows, the reference each host's trace
//! replay answers to (LLP 1172.002.001 D2, D3). Offsets follow
//! `UIScrollView`: `y` is `contentOffset.y`, and the range runs from the
//! negative adjusted top inset to the end the RFC names.
use exact_scroll_placement::{Ack, Origin, Payload, Report, Request};

/// A list as the scene names it: its node and that node's generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub node: u32,
    pub generation: u32,
}

/// A seeded consumer defect the traces must refuse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mutant {
    None,
    /// Moves by a run's whole total instead of its remainder.
    AppliesTotal,
    /// Writes while a gesture or its deceleration moves the viewport.
    WritesWhileLive,
    /// Applies an `End` from an earlier input epoch.
    IgnoresEpoch,
    /// Applies a sequence again on another layout pass.
    ReappliesSequence,
    /// Keys what it applied by node alone, across node generations.
    ForgetsIncarnation,
}

#[derive(Clone, Copy)]
struct Applied {
    list: Identity,
    sequence: u32,
    run: u32,
    total: f64,
}

pub struct Uikit {
    /// `contentOffset.y`.
    pub y: f64,
    /// `contentSize.height`.
    pub content: f64,
    /// `bounds.height`.
    pub bounds: f64,
    /// `adjustedContentInset.top` and `.bottom`.
    pub inset: [f64; 2],
    pub epoch: u32,
    pub live: bool,
    /// Whether a deferred anchor still belongs to the window at rest.
    pub anchor_mounted: bool,
    /// `contentOffset` writes that moved the viewport.
    pub writes: u32,
    mutant: Mutant,
    applied: Option<Applied>,
}

impl Uikit {
    pub fn new(bounds: f64, inset: [f64; 2], mutant: Mutant) -> Self {
        Self {
            y: -inset[0],
            content: 0.,
            bounds,
            inset,
            epoch: 0,
            live: false,
            anchor_mounted: true,
            writes: 0,
            mutant,
            applied: None,
        }
    }

    pub fn start(&self) -> f64 {
        -self.inset[0]
    }

    /// The greater of the negative adjusted top inset and the content height
    /// less the bounds height plus the adjusted bottom inset.
    pub fn end(&self) -> f64 {
        self.start().max(self.content - self.bounds + self.inset[1])
    }

    pub fn report(&self, origin: Origin) -> Report {
        Report {
            epoch: self.epoch,
            offset: self.y - self.start(),
            maximum: self.end() - self.start(),
            live: self.live,
            origin,
        }
    }

    pub fn begin_drag(&mut self) {
        self.epoch += 1;
        self.live = true;
    }

    /// Move the viewport under a live gesture or its deceleration.
    pub fn drag(&mut self, by: f64) -> Report {
        assert!(self.live, "a drag moves only under a live gesture");
        self.y = (self.y + by).clamp(self.start(), self.end());
        self.report(Origin::User)
    }

    pub fn rest(&mut self) -> Report {
        self.live = false;
        self.report(Origin::User)
    }

    /// Apply the row a laid-out snapshot carries. Returns the answer for core.
    pub fn layout(&mut self, list: Identity, row: Option<Request>) -> Option<Ack> {
        let row = row?;
        let same = |a: &Applied| match self.mutant {
            Mutant::ForgetsIncarnation => a.list.node == list.node,
            _ => a.list == list,
        };
        let mut state = match self.applied {
            Some(a) if same(&a) => a,
            _ => Applied {
                list,
                sequence: 0,
                run: 0,
                total: 0.,
            },
        };
        if row.sequence <= state.sequence && self.mutant != Mutant::ReappliesSequence {
            return None;
        }
        let live = self.live && self.mutant != Mutant::WritesWhileLive;
        let cancelled = match row.payload {
            Payload::End if row.input_epoch < self.epoch && self.mutant != Mutant::IgnoresEpoch => {
                true
            }
            _ if live => return None,
            Payload::End => {
                self.write(self.end());
                false
            }
            Payload::Delta { .. } if !self.anchor_mounted => true,
            Payload::Delta { run, total } => {
                // ScrollPlacement carries the total as f32. UIKit widens it for the answer.
                let total = f64::from(total as f32);
                let applied = if state.run == run && self.mutant != Mutant::AppliesTotal {
                    state.total
                } else {
                    0.
                };
                self.write(self.y + total - applied);
                state.run = run;
                state.total = total;
                false
            }
        };
        state.sequence = row.sequence;
        self.applied = Some(state);
        Some(Ack {
            sequence: row.sequence,
            epoch: self.epoch,
            run: state.run,
            applied: state.total,
            offset: self.y - self.start(),
            cancelled,
        })
    }

    fn write(&mut self, y: f64) {
        let y = y.clamp(self.start(), self.end());
        if y != self.y {
            self.y = y;
            self.writes += 1;
        }
    }
}
