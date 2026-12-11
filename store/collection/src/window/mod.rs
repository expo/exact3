//! Leased views over committed collection rows.

mod change;
pub(crate) mod origin;
mod read;
mod run;

use self::read::Reader;
pub use self::run::View;
use crate::{Engine, ViewObserver};
use exact_collection_api::ordered::Map;
use exact_collection_api::*;
use exact_store_api::Store;
use std::any::Any;

#[derive(Default)]
pub(super) struct Window {
    serial: u64,
    grant: u64,
    lease: Option<Box<dyn ViewObserver>>,
}

impl Window {
    fn active_mut(&mut self) -> &mut Lease {
        let lease = self
            .lease
            .as_deref_mut()
            .unwrap_or_else(|| crate::invariant("active lease"));
        (lease as &mut dyn Any)
            .downcast_mut()
            .unwrap_or_else(|| crate::invariant("window lease"))
    }
}

struct Lease {
    grant: u64,
    id: u64,
    demand: Demand,
    generation: u64,
    selection: (CollectionId, Vec<u8>),
    selection_prefix: Vec<Value>,
    view: View,
    presented: Option<(u64, View)>,
    flight: Option<(u64, u64, Option<u64>)>,
    revision: u64,
    head: Option<u64>,
    points: Map<Vec<u8>, change::Point>,
    point_bytes: usize,
    refresh: bool,
    coverage: bool,
}

impl<S: Store> Engine<'_, S> {
    /// Reads one settled window at a head already checked by the paged port.
    pub(crate) fn read_at_head(&self, demand: &Demand, head: u64) -> Result<View, Refusal> {
        let reader = Reader::new(self, demand)?;
        self.fence(run::read(&reader, demand, None, false, head))
    }

    /// Opens one lease under the native caller's default grant.
    pub fn open(&mut self, demand: Demand) -> Result<Receipt, Refusal> {
        self.open_for(0, demand)
    }

    pub fn open_for(&mut self, grant: u64, demand: Demand) -> Result<Receipt, Refusal> {
        if self.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        if self.window.lease.is_some() {
            return Err(Refusal::LeaseExists);
        }
        let id = self
            .window
            .serial
            .checked_add(1)
            .ok_or(Refusal::Exhausted)?;
        let (view, selection) = self.prepare_view(&demand, None, false, false)?;
        let selection_prefix = demand.prefix.clone();
        let mut lease = Lease {
            grant,
            id,
            demand,
            generation: 1,
            selection,
            selection_prefix,
            view,
            presented: None,
            flight: None,
            revision: 0,
            head: None,
            points: Map::new(),
            point_bytes: 0,
            refresh: false,
            coverage: false,
        };
        lease.remember();
        let receipt = lease.issue(None)?;
        self.window.serial = id;
        self.window.grant = grant;
        self.window.lease = Some(Box::new(lease));
        Ok(receipt)
    }

    pub fn move_to(&mut self, lease: u64, mut demand: Demand) -> Result<Option<Receipt>, Refusal> {
        let prior = self.lease(lease)?;
        let reader = Reader::new(self, &demand)?;
        let selection = (demand.collection, reader.keys.prefix.clone());
        let key = match &demand.anchor {
            Anchor::At(at) if prior.selection == selection => Some(crate::storage::primary_key(
                reader.collection,
                &at.identity.key,
            )?),
            _ => None,
        };
        if let (Anchor::At(new), Some(key)) = (&mut demand.anchor, key) {
            let position = prior
                .points
                .get(&key)
                .and_then(|point| point.position.as_ref())
                .or_else(|| match &prior.demand.anchor {
                    Anchor::At(old) if old.identity == new.identity => Some(&old.position),
                    _ => prior
                        .view
                        .keys
                        .get(&key)
                        .and_then(|pos| prior.view.rows.get(pos))
                        .map(|row| &row.value.at.position),
                });
            if let Some(position) = position {
                new.position.clone_from(position);
            }
        }
        if prior.demand == demand {
            return self.take_receipt(lease);
        }
        let generation = prior.generation.checked_add(1).ok_or(Refusal::Exhausted)?;
        if prior.flight.is_some() {
            let lease = self.window.active_mut();
            let filling = lease.selection == selection && lease.view.reuse(&demand).is_none();
            let forward = demand.velocity_rows_per_second >= 0.0;
            for (edge, direction) in [(&mut lease.view.low, false), (&mut lease.view.high, true)] {
                if matches!(edge.state, EdgeState::Filling | EdgeState::Loaded) {
                    edge.state = if filling && forward == direction {
                        EdgeState::Filling
                    } else {
                        EdgeState::Loaded
                    };
                }
            }
            lease.demand = demand;
            lease.generation = generation;
            return Ok(None);
        }
        let (view, selection) = self.prepare_view(&demand, Some(prior), !prior.refresh, false)?;
        let lease = self.window.active_mut();
        lease.demand = demand;
        lease.generation = generation;
        lease.settle(view, selection, true)?;
        lease.issue(None).map(Some)
    }

    /// Reads the accepted demand generation while frame credit is spent.
    pub fn demand_generation(&self, lease: u64) -> Result<u64, Refusal> {
        Ok(self.lease(lease)?.generation)
    }

    /// Reads the last accepted run without accessing the byte store.
    pub fn current(&self, lease: u64) -> Result<&View, Refusal> {
        Ok(&self.lease(lease)?.view)
    }

    pub fn close(&mut self, lease: u64) -> Result<(), Refusal> {
        self.lease(lease)?;
        self.window.lease = None;
        Ok(())
    }

    /// Delivers pending source changes if a frame credit is available.
    pub fn take_receipt(&mut self, lease: u64) -> Result<Option<Receipt>, Refusal> {
        let active = self.lease(lease)?;
        if active.flight.is_some() || !active.refresh {
            return Ok(None);
        }
        let (view, selection) = self.prepare_view(&active.demand, Some(active), false, true)?;
        let active = self.window.active_mut();
        let changed = active.settle(view, selection, false)?;
        changed.then(|| active.issue(None)).transpose()
    }

    /// Reopens the credit using the revision the frame actually presented.
    pub fn return_credit(&mut self, lease: u64, base: u64) -> Result<Option<Receipt>, Refusal> {
        let active = self.lease(lease)?;
        let Some((revision, generation, repaired)) = active.flight else {
            return Ok(None);
        };
        let superseded = generation != active.generation;
        let accepted = revision == base && !superseded;
        let prior_base = active.presented.as_ref().map_or(0, |(base, _)| *base);
        if !accepted && !superseded && (repaired.is_some() || base == prior_base) {
            return Ok(None);
        }
        let repair = !accepted && base != prior_base;
        let pending = (active.refresh || superseded || repair)
            .then(|| {
                self.prepare_view(
                    &active.demand,
                    Some(active),
                    superseded && !active.refresh,
                    !superseded,
                )
            })
            .transpose()?;
        let active = self.window.active_mut();
        active.flight = None;
        if accepted {
            active.presented = Some((base, active.view.clone()));
        } else if repair {
            active.presented = None;
        }
        if let Some((view, selection)) = pending {
            let changed = active.settle(view, selection, superseded)?;
            return (repair || changed)
                .then(|| active.issue(repair.then_some(base)))
                .transpose();
        }
        Ok(None)
    }

    fn prepare_view(
        &self,
        demand: &Demand,
        lease: Option<&Lease>,
        reuse: bool,
        stationary: bool,
    ) -> Result<(View, (CollectionId, Vec<u8>)), Refusal> {
        let reader = Reader::new(self, demand)?;
        let selection = (demand.collection, reader.keys.prefix.clone());
        let prior = lease.filter(|lease| lease.selection == selection);
        if let Some(prior) = prior.filter(|_| reuse) {
            if let Some(mut view) = prior.view.reuse(demand) {
                view.head = prior.head.unwrap_or(view.head);
                return Ok((view, selection));
            }
        }
        let head = prior
            .and_then(|lease| lease.head)
            .map_or_else(|| self.head(reader.source), Ok)?;
        let view = self.fence(run::read(&reader, demand, prior, stationary, head))?;
        Ok((view, selection))
    }

    fn lease(&self, id: u64) -> Result<&Lease, Refusal> {
        self.window
            .lease
            .as_deref()
            .and_then(|lease| (lease as &dyn Any).downcast_ref::<Lease>())
            .filter(|lease| lease.id == id && !self.uncertain.get())
            .ok_or(Refusal::LostAuthority)
    }
}

impl Lease {
    fn remember(&mut self) {
        if let (Anchor::At(at), Some(anchor)) = (&mut self.demand.anchor, &self.view.anchor) {
            if anchor.identity == at.identity {
                at.position.clone_from(&anchor.position);
            }
        }
    }

    fn settle(
        &mut self,
        view: View,
        selection: (CollectionId, Vec<u8>),
        explicit: bool,
    ) -> Result<bool, Refusal> {
        self.revision.checked_add(1).ok_or(Refusal::Exhausted)?;
        let changed = explicit
            || self
                .presented
                .as_ref()
                .is_none_or(|(_, base)| !base.same(&view));
        self.view = view;
        if self.selection != selection {
            self.head = None;
        }
        self.selection = selection;
        self.selection_prefix.clone_from(&self.demand.prefix);
        self.points.clear();
        self.point_bytes = 0;
        self.refresh = false;
        self.coverage = false;
        self.remember();
        Ok(changed)
    }

    fn issue(&mut self, repaired: Option<u64>) -> Result<Receipt, Refusal> {
        let base = repaired
            .or_else(|| self.presented.as_ref().map(|(base, _)| *base))
            .unwrap_or(0);
        let next = self.revision.checked_add(1).ok_or(Refusal::Exhausted)?;
        let changes = match &self.presented {
            Some((_, prior)) => Changes::Edit(change::diff(prior, &self.view)),
            None => Changes::Reset(self.view.rows().cloned().collect()),
        };
        self.revision = next;
        self.flight = Some((next, self.generation, repaired));
        Ok(Receipt {
            grant: self.grant,
            lease: self.id,
            generation: self.generation,
            base,
            next,
            head: self.view.head,
            collection: self.demand.collection,
            prefix: self.demand.prefix.clone(),
            anchor: self.view.anchor.clone(),
            low: self.view.low.clone(),
            high: self.view.high.clone(),
            changes,
        })
    }
}
