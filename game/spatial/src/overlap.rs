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
