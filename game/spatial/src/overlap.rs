//! An incremental overlap graph for bounds supplied directly by a caller.
use crate::{index::Index, Aabb, Filter, Grid, InBox, View};
use exact_game_core::{math::Vec3, Entity, World};
use std::marker::PhantomData;

/// The spatial grid for predicted bounds, including neighbors of each retained envelope.
#[derive(Clone)]
pub struct OverlapGrid<G> {
    index: Index,
    neighbors: Vec<Vec<u32>>,
    grid: PhantomData<G>,
}

impl<G: Grid> Default for OverlapGrid<G> {
    fn default() -> Self {
        crate::validate_grid::<G>();
        Self {
            index: Index::new(G::CELL, G::COARSE.into(), false),
            neighbors: Vec::new(),
            grid: PhantomData,
        }
    }
}

impl<G: Grid> OverlapGrid<G> {
    /// Current envelope neighbors. Order is unspecified.
    pub fn neighbors(&self, i: u32) -> &[u32] {
        self.neighbors.get(i as usize).map_or(&[], Vec::as_slice)
    }

    /// Visit the envelopes intersecting a finite ordered box, in entity order.
    pub fn query(&self, w: &World, b: Aabb, mut visit: impl FnMut(Entity)) {
        let req = InBox {
            min: b.min,
            max: b.max,
            filter: Filter::ALL,
        };
        View::new(w, &self.index).found(&[req], |_, e| visit(e));
    }

    /// Counted query traversal work (`cells`, `probes`, `entries`, and related
    /// counters) recorded by [`OverlapGrid::query`] in development builds.
    #[cfg(debug_assertions)]
    pub fn work(&self) -> crate::Work {
        self.index.work.get()
    }

    /// Inject a traversal failure seed into this overlap grid in development builds.
    #[cfg(debug_assertions)]
    pub fn inject(&mut self, seed: crate::Seed) {
        self.index.seeds |= 1 << seed as u64;
    }

    /// Forget a leaf and its edges.
    pub fn remove(&mut self, id: u32) {
        if self.index.entry(id).is_some() {
            self.index.set(id, None);
            while let Some(j) = self.neighbors[id as usize].pop() {
                self.neighbors[j as usize].retain(|&other| other != id);
            }
        }
    }

    /// Retain the old envelope while it contains the new tight box. Otherwise refit
    /// the leaf with the given nonnegative margin and update both ends of its edges.
    pub fn update(&mut self, w: &World, e: Entity, b: Aabb, margin: Vec3) {
        assert!(
            b.intersects(&b) && margin.x >= 0. && margin.y >= 0. && margin.z >= 0.,
            "invalid spatial envelope"
        );
        let id = e.index;
        if self
            .index
            .entry(id)
            .is_some_and(|old| old.entity == e && old.aabb.contains(&b))
        {
            return;
        }
        let b = Aabb {
            min: b.min - margin,
            max: b.max + margin,
        };
        assert!(b.finite(), "nonfinite spatial envelope");
        self.remove(id);
        let i = id as usize;
        if i >= self.neighbors.len() {
            self.neighbors.resize_with(i + 1, Vec::new);
        }
        let mut edges = std::mem::take(&mut self.neighbors[i]);
        self.query(w, b, |other| edges.push(other.index));
        for &j in &edges {
            self.neighbors[j as usize].push(id);
        }
        self.neighbors[i] = edges;
        self.index
            .set(id, Some(self.index.box_entry(e, b, u32::MAX)));
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;
    use crate::{Aabb, Grid, Seed};
    use exact_game_core::{math::Vec3, Game, Identity, Input, Registration, Sim, World};

    struct Two;
    impl Grid for Two {
        const CELL: f32 = 2.0;
        const COARSE: u32 = 64;
    }

    struct Empty;
    impl Game for Empty {
        type Args = ();
        fn registration() -> Registration {
            Registration::new()
        }
        fn setup(_: &mut World, _: &()) {}
        fn tick(_: &mut World, _: &Input, _: &()) {}
    }

    #[test]
    fn overlap_grid_query_reports_cells_and_entries_and_seed_refusal() {
        let mut sim = Sim::new::<Empty>((), 1, Identity::default()).unwrap();
        sim.edit(|world| {
            let mut grid = OverlapGrid::<Two>::default();
            for i in 0..32 {
                let e = world.spawn(());
                let x = i as f32 * 4.0;
                let b = Aabb {
                    min: Vec3::new(x - 0.5, -0.5, 0.0),
                    max: Vec3::new(x + 0.5, 0.5, 0.0),
                };
                grid.update(world, e, b, Vec3::ZERO);
            }
            let target = Aabb {
                min: Vec3::new(7.75, -0.25, 0.0),
                max: Vec3::new(8.25, 0.25, 0.0),
            };
            let before = grid.work();
            let mut found = Vec::new();
            grid.query(world, target, |e| found.push(e.index));
            let after = grid.work();
            let cells = after.cells - before.cells;
            let probes = after.probes - before.probes;
            let entries = after.entries - before.entries;
            assert_eq!(found, vec![2]);
            assert!(
                cells > 0 && cells <= 4 && probes == cells,
                "cells={cells}, probes={probes}"
            );
            assert!(entries > 0 && entries <= 4, "entries={entries}");

            grid.inject(Seed::QueryScansAll);
            let before_seed = grid.work();
            let mut seeded_found = Vec::new();
            grid.query(world, target, |e| seeded_found.push(e.index));
            let after_seed = grid.work();
            assert_eq!(seeded_found, found);
            assert!(
                after_seed.cells - before_seed.cells >= 32
                    && after_seed.entries - before_seed.entries >= 32,
                "QueryScansAll must scan every occupied cell and entry"
            );
        });
    }
}
