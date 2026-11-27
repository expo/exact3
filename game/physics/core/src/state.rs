//! Saved map roots and the events published at an accepted boundary.
use crate::math::{check_finite, norm_zero};
use crate::*;
use exact_game_core::{Data, PagedDifference, PagedMap, PagedResource};
use exact_game_data::{shared_sort_by, DecodeError, Reader, SavedField, Shape, Writer};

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

/// The shared contact batch at the last accepted tick.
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

#[derive(Clone, Default, Debug, PartialEq, Data)]
#[data(name = "exact.physics.impacts")]
pub struct Impacts(ImpactList);

impl Impacts {
    /// Equal time and manifold keys accumulate in solver delivery order.
    pub fn new(mut events: Vec<Impact>) -> Result<Self, StepError> {
        for e in &mut events {
            *e = e.canonical()?;
        }
        shared_sort_by(&mut events, |a, b| a.key().cmp(&b.key()));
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
