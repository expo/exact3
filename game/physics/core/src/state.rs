//! Saved map roots and the events published at an accepted boundary.
use crate::math::{check_finite, norm_zero};
use crate::*;
use exact_game_core::{Data, PagedDifference, PagedMap, PagedResource};
use exact_game_data::{DecodeError, Reader, SavedField, Shape, Writer};

macro_rules! resource {
    ($name:ident, $wire:literal, $key:ty, $value:ty) => {
        #[derive(Clone, Default, PartialEq, Data)]
        #[data(name = $wire)]
        pub struct $name(pub PagedMap<$key, $value>);

        impl PagedResource for $name {
            fn paged_hash(&self, cached: bool) -> u64 {
                self.0.digest(cached)
            }
            fn paged_difference(&self, other: &Self) -> Option<PagedDifference> {
                self.0.first_difference(&other.0, vec![0])
            }
        }
    };
}
resource!(
    ManifoldMetas2D,
    "exact.physics.manifold_metas_2d",
    ManifoldKey,
    ManifoldMeta2D
);
resource!(
    ManifoldImpulses2D,
    "exact.physics.manifold_impulses_2d",
    ManifoldKey,
    ManifoldImpulse2D
);
resource!(
    ManifoldMetas3D,
    "exact.physics.manifold_metas_3d",
    ManifoldKey,
    ManifoldMeta3D
);
resource!(
    ManifoldImpulses3D,
    "exact.physics.manifold_impulses_3d",
    ManifoldKey,
    ManifoldImpulse3D
);
resource!(TouchingSet, "exact.physics.touching", Pair, ());
resource!(
    BaselineTouchingSet,
    "exact.physics.baseline_touching",
    Pair,
    ()
);

/// The contacts that began and ended at the last accepted tick, by collider
/// part (`low`, `high`, `phase`); `body_of` gives a part's root. A swept
/// bounce that begins and ends within one tick is in [`Impacts`] only.
#[derive(Clone, Debug, Default, PartialEq, Data)]
#[data(name = "exact.physics.contacts")]
pub struct PublishedContacts(pub Contacts);

/// Diff against the previous observation or a retained migration baseline.
pub fn contacts(before: &PagedMap<Pair, ()>, after: &PagedMap<Pair, ()>) -> Contacts {
    let mut events = Vec::new();
    after.changes(before, |pair| {
        let phase = if after.get(&pair).is_some() {
            Phase::Began
        } else {
            Phase::Ended
        };
        events.push(Contact::new(
            pair.low.to_entity(),
            pair.high.to_entity(),
            phase,
        ));
    });
    Contacts::new(events)
}

impl Impact {
    fn key(&self) -> (u32, u32, ManifoldKey) {
        (
            self.substep,
            self.toi_bits,
            ManifoldKey {
                low: self.low,
                high: self.high,
                low_subshape: self.low_subshape,
                high_subshape: self.high_subshape,
            },
        )
    }

    fn canonical(mut self) -> Result<Self, StepError> {
        let fraction = f32::from_bits(self.toi_bits);
        if !(0.0..=1.0).contains(&fraction)
            || self.low >= self.high
            || !self.impulse.is_finite()
            || self.impulse <= 0.0
        {
            return Err(StepError::Invalid("impact"));
        }
        self.toi_bits = norm_zero(fraction).to_bits();
        for x in &mut self.normal {
            *x = check_finite(*x)?;
        }
        Ok(self)
    }
}

/// The strikes of the last accepted step, in canonical order, at most
/// `Limits::max_impacts` of them (LLP 1188 D7). Each [`Impact`] names its
/// collider parts as keys: `body_of(w, i.low.to_entity())` gives a root.
#[derive(Clone, Default, Debug, PartialEq, Data)]
#[data(name = "exact.physics.impacts")]
pub struct Impacts(ImpactList);

impl Impacts {
    /// Equal time and manifold keys accumulate in solver delivery order.
    pub fn new(mut events: Vec<Impact>) -> Result<Self, StepError> {
        for e in &mut events {
            *e = e.canonical()?;
        }
        // A stable order: equal keys keep their solver delivery order, in
        // which their impulses are added.
        let mut keyed: Vec<_> = events
            .iter()
            .enumerate()
            .map(|(i, e)| (e.key(), i))
            .collect();
        crate::boundary::sort(&mut keyed);
        let mut events: Vec<Impact> = keyed.into_iter().map(|(_, i)| events[i]).collect();
        let mut len = 0;
        for i in 0..events.len() {
            let e = events[i];
            if len > 0 && events[len - 1].key() == e.key() {
                let previous = &mut events[len - 1];
                previous.impulse = norm_zero(check_finite(previous.impulse + e.impulse)?);
            } else {
                events[len] = e;
                len += 1;
            }
        }
        events.truncate(len);
        Ok(Self(ImpactList(events)))
    }

    pub fn as_slice(&self) -> &[Impact] {
        &self.0 .0
    }

    /// The strikes, in canonical order.
    pub fn iter(&self) -> core::slice::Iter<'_, Impact> {
        self.as_slice().iter()
    }

    /// How many strikes the step kept.
    pub fn len(&self) -> usize {
        self.as_slice().len()
    }

    /// Whether the step kept no strike.
    pub fn is_empty(&self) -> bool {
        self.as_slice().is_empty()
    }

    /// Keeps the first `limit` impacts in canonical order and returns how
    /// many it drops. An impact list is a report: a step past its capacity
    /// is still accepted whole (LLP 1188 D7).
    pub fn keep_first(&mut self, limit: u32) -> u64 {
        let events = &mut self.0 .0;
        let dropped = events.len().saturating_sub(limit as usize);
        events.truncate(events.len() - dropped);
        dropped as u64
    }

    /// Swaps two impacts in place for W1 publication-order fault seeding.
    #[doc(hidden)]
    pub fn swap_for_seed(&mut self, a: usize, b: usize) {
        self.0 .0.swap(a, b);
    }
}

impl<'a> IntoIterator for &'a Impacts {
    type Item = &'a Impact;
    type IntoIter = core::slice::Iter<'a, Impact>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[derive(Clone, Default, Debug, PartialEq)]
struct ImpactList(Vec<Impact>);

impl SavedField for ImpactList {
    const INLINE: bool = false;
}

impl Data for ImpactList {
    fn shape() -> Shape {
        Vec::<Impact>::shape()
    }

    fn encode(&self, w: &mut Writer) {
        self.0.encode(w);
    }

    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        let at = r.position();
        let events = Vec::<Impact>::decode(r)?;
        let mut last = None;
        for e in &events {
            if e.canonical().is_err()
                || e.toi_bits == (-0.0f32).to_bits()
                || e.normal.iter().any(|x| x.to_bits() == (-0.0f32).to_bits())
                || last.is_some_and(|key| key >= e.key())
            {
                return Err(DecodeError::Invalid {
                    at,
                    what: "expected canonical ordered impacts",
                });
            }
            last = Some(e.key());
        }
        Ok(Self(events))
    }
}

/// Preserve the last observation and start accumulating migrated overlaps from an empty set.
pub fn start_observation_rebuild(w: &mut exact_game_core::World, upper_key: EntityKey) {
    let baseline = w.resource::<TouchingSet>().0.clone();
    w.insert_resource(BaselineTouchingSet(baseline));
    w.insert_resource(TouchingSet::default());
    w.insert_resource(RebuildState {
        pending: 1,
        upper_key,
        ..Default::default()
    });
}

/// Finish an accepted observation, reconciling the baseline at the end of a cold rebuild.
pub fn finish_observation(
    w: &mut exact_game_core::World,
    changes: Vec<Contact>,
    next: Option<ManifoldKey>,
) -> Contacts {
    let state = *w.resource::<RebuildState>();
    if state.pending == 0 {
        return Contacts::new(changes);
    }
    if let Some(cursor) = next {
        w.insert_resource(RebuildState { cursor, ..state });
        return Contacts::default();
    }
    let events = contacts(
        &w.resource::<BaselineTouchingSet>().0,
        &w.resource::<TouchingSet>().0,
    );
    w.insert_resource(BaselineTouchingSet::default());
    w.insert_resource(RebuildState::default());
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_impact(low: u32, high: u32, impulse: f32) -> Impact {
        Impact {
            substep: 0,
            toi_bits: 0.5f32.to_bits(),
            low: EntityKey {
                index: low,
                generation: 0,
            },
            high: EntityKey {
                index: high,
                generation: 0,
            },
            low_subshape: 0,
            high_subshape: 0,
            normal: [0.0, 1.0, 0.0],
            impulse,
        }
    }

    #[test]
    fn impacts_iter_len_and_seeded_invalid() {
        let empty = Impacts::default();
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert_eq!(empty.iter().count(), 0);

        let impacts = Impacts::new(vec![sample_impact(1, 2, 1.5), sample_impact(2, 3, 2.0)])
            .expect("canonical impacts");
        assert!(!impacts.is_empty());
        assert_eq!(impacts.len(), 2);
        let from_iter: Vec<_> = impacts.iter().copied().collect();
        let from_into: Vec<_> = (&impacts).into_iter().copied().collect();
        assert_eq!(from_iter, impacts.as_slice());
        assert_eq!(from_into, impacts.as_slice());

        // Seeded defect: non-positive impulse must be refused.
        assert!(Impacts::new(vec![sample_impact(1, 2, 0.0)]).is_err());
    }
}
