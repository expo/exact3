//! The look report's records and ordered walk.
use crate::poses::{mix, Scope};
use crate::records::{Record, Store};
use exact_game_core::{math::Pose, Owner};

/// One of a producer's records, with its pose at the frame's phase.
pub struct Posed<'a> {
    pub owner: &'a Owner,
    pub record: Record,
    /// The payload record it names; empty when it names none.
    pub payload: &'a [u8],
    /// Its owner's pose.
    pub pose: Pose,
    pub(crate) pair: &'a dyn Fn(u32) -> (Pose, Pose),
    pub(crate) phase: f32,
}

impl Posed<'_> {
    /// Its owner's pose at the two ticks the frame lies between.
    pub fn pair(&self) -> (Pose, Pose) {
        (self.pair)(self.record.pose)
    }

    /// Slot `at` of the run of poses the record is drawn with, at the frame's
    /// phase.
    ///
    /// # Panics
    /// When the record has no run, or `at` is past it.
    pub fn bone(&self, at: u32) -> Pose {
        let Some(range) = self.record.poses.filter(|range| at < range.len) else {
            crate::refusal::bone_missing();
        };
        let (before, now) = (self.pair)(range.first + at);
        mix(before, now, self.phase)
    }
}

/// Where a record lands on a view. It is made by [`Placed::new`] and its methods.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Placed {
    /// Its rectangle in pixels from the view's top left: left, top, right, bottom.
    pub rect: [f32; 4],
    /// Its depth, 1 nearest and 0 farthest.
    pub depth: f32,
    pub layer: i32,
    pub tint: [u8; 4],
}

impl Placed {
    /// A record that covers `rect` at `depth`, on layer zero, white.
    pub fn new(rect: [f32; 4], depth: f32) -> Placed {
        Placed {
            rect,
            depth,
            layer: 0,
            tint: [255; 4],
        }
    }

    pub fn layer(mut self, layer: i32) -> Placed {
        self.layer = layer;
        self
    }

    pub fn tint(mut self, tint: [u8; 4]) -> Placed {
        self.tint = tint;
        self
    }
}

/// One record a view draws, in a look report.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Seen {
    /// The entity or the instance it is drawn for.
    pub owner: Owner,
    /// The name its producer registered.
    pub producer: &'static str,
    /// Whether it is of the view's overlay, and so in no other view.
    pub overlay: bool,
    /// The record itself: its pose slot, its payload, its words.
    pub record: Record,
    pub placed: Placed,
}

/// An owner omitted before a draw record could be allocated, and the fix it needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Rejected {
    pub owner: Owner,
    pub producer: &'static str,
    pub overlay: bool,
    pub reason: &'static str,
}

/// Where a producer reports its records.
///
/// It yields the producer's own records and their poses, and takes back where each
/// lands; it reaches no other producer's records and no world.
pub struct Reported<'a> {
    pub(crate) store: &'a Store,
    pub(crate) scope: Scope,
    pub(crate) pair: &'a dyn Fn(u32) -> (Pose, Pose),
    pub(crate) phase: f32,
    pub(crate) tick: exact_game_core::Tick,
    pub(crate) producer: &'static str,
    pub(crate) seen: &'a mut Vec<Seen>,
    pub(crate) rejected: &'a mut Vec<Rejected>,
    pub(crate) effects: &'a mut Vec<crate::EffectReport>,
}

impl Reported<'_> {
    /// The overlay being reported, or the world presentation.
    pub fn view(&self) -> Option<exact_game_core::ViewId> {
        self.scope
    }
    /// Names an omitted owner without creating a drawn record.
    pub fn reject(&mut self, owner: &Owner, reason: &'static str) {
        self.rejected.push(Rejected {
            owner: owner.clone(),
            producer: self.producer,
            overlay: self.scope.is_some(),
            reason,
        });
    }

    /// The displayed whole tick, before the presented one, at this report's phase.
    pub fn tick(&self) -> exact_game_core::Tick {
        self.tick
    }
    /// The fraction between the displayed tick and the presented one.
    pub fn phase(&self) -> f32 {
        self.phase
    }

    /// Reports every effect record in draw order.
    pub fn each_effect(
        &mut self,
        mut effect: impl FnMut(&Record, &[u8], f32) -> crate::EffectReport,
    ) {
        for (_, record) in self.store.drawn(self.scope) {
            let payload = record
                .payload
                .map(|payload| self.store.payloads.mirror.get(payload.index))
                .unwrap_or(&[]);
            self.effects.push(effect(record, payload, self.phase));
        }
    }

    /// Calls `place` with each record in draw order, and reports it where `place`
    /// says it lands. `None` reports nothing: the view does not show the record.
    pub fn each(&mut self, mut place: impl FnMut(&Posed<'_>) -> Option<Placed>) {
        for (owner, record) in self.store.drawn(self.scope) {
            let (before, now) = (self.pair)(record.pose);
            let payload = record
                .payload
                .map(|payload| self.store.payloads.mirror.get(payload.index));
            let posed = Posed {
                owner,
                record: *record,
                payload: payload.unwrap_or(&[]),
                pose: mix(before, now, self.phase),
                pair: self.pair,
                phase: self.phase,
            };
            if let Some(placed) = place(&posed) {
                self.seen.push(Seen {
                    owner: owner.clone(),
                    producer: self.producer,
                    overlay: self.scope.is_some(),
                    record: *record,
                    placed,
                });
            }
        }
    }
}
