//! Select sealed mesh clusters by the grid cells a mover's bounds cover.
//! A changed sweep path can add a cluster on each retry. Its saved ordinal
//! stays the same whichever window discovered it.
use super::*;
use exact_game_spatial::Aabb;

use exact_game_core::{data, Capability, Cost};
use std::any::Any;

/// An index derived solely from a sealed mesh. A local XZ window must yield
/// every cluster with a triangle projecting into it, including its boundary.
pub trait Index: Default + 'static {
    fn read(mesh: &TriMesh3D) -> Option<Self>;
    fn clusters(&self, xz: [[f64; 2]; 2], visit: impl FnMut(usize));
}

/// Register the derived terrain index used by this module's step.
pub fn register<I: Index>(reg: Registration) -> Registration {
    register_index::<I, false>(reg)
}

/// Include the rolling resistance column in a terrain world.
pub fn register_rolling<I: Index>(reg: Registration) -> Registration {
    register_index::<I, true>(rolling_list(reg))
}

fn register_index<I: Index, const ROLLING: bool>(reg: Registration) -> Registration {
    registered(reg, |key| {
        let mut tier = Physics3D::new(key, ROLLING);
        tier.kernel = step::<I>;
        Box::new(tier)
    })
    .capability(None, |_| Box::<Fields<I>>::default())
}

/// The spatial step enters here only through this registration.
fn step<I: Index>(w: &mut World) -> Result<StepReport, StepError> {
    let mut fields = std::mem::take(w.capability_mut::<Fields<I>>());
    fields.extra.clear();
    let result = super::step::with_walk(w, &mut fields);
    *w.capability_mut::<Fields<I>>() = fields;
    result
}

#[derive(Default)]
struct Fields<I> {
    digest: Option<u64>,
    grids: Vec<Option<I>>,
    indexed: bool,
    paths: Vec<(u32, Aabb)>,
    cold_pair: Option<Pair>,
    cold_parts: Vec<(usize, usize)>,
    extra: Vec<ManifoldKey>,
    selected: Vec<(usize, usize)>,
}

// All tables are derived from the sealed geometry and each path belongs to
// one attempt. The capability contributes no bytes to a save or checkpoint.
impl<I: Index> Capability for Fields<I> {
    fn name(&self) -> &'static str {
        "physics-mesh-windows"
    }
    fn checkpoint_cost(&self) -> Cost {
        Cost::Bytes(0)
    }
    fn checkpoint(&self) -> Box<dyn Any> {
        Box::new(())
    }
    fn restore(&mut self, _: &dyn Any) {}
    fn save(&self, _: &mut data::Writer) {}
    fn load(&mut self, _: &mut data::Reader) -> Result<(), data::DecodeError> {
        Ok(())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

fn grid<'a, I>(tables: &'a [Option<I>], p: &Proxy) -> Option<&'a I> {
    let r = p.inputs.shape?;
    (r.table_kind == 2).then(|| tables.get(r.ordinal as usize)?.as_ref())?
}

/// A field has a single convex partner. Two meshes are both static and
/// produce no contacts. Non-grid meshes keep the ordinary cluster walk.
fn selection<'a, I>(
    tables: &'a [Option<I>],
    a: &'a Proxy,
    b: &'a Proxy,
) -> Option<(&'a I, &'a Proxy, &'a Proxy, bool)> {
    if let Some(g) = grid(tables, a) {
        Some((g, a, b, true))
    } else {
        Some((grid(tables, b)?, b, a, false))
    }
}

impl<I: Index> step::Walk for Fields<I> {
    fn prepare(&mut self, w: &World, d: &Derived) {
        if self.digest != Some(d.shape_digest) {
            self.grids = w.resource::<Shapes3D>().indices();
            self.indexed = self.grids.iter().any(Option::is_some);
            self.digest = Some(d.shape_digest);
        }
        self.paths.clear();
        self.cold_pair = None;
    }

    fn active(
        &mut self,
        p: Pair,
        a: &Proxy,
        b: &Proxy,
        slop: f32,
        active: bool,
    ) -> impl Iterator<Item = (usize, usize)> {
        self.selected.clear();
        let indexed = active && self.select(p, a, b, slop);
        super::step::all_parts(a, b, active && !indexed).chain(self.selected.iter().copied())
    }

    fn cold(
        &mut self,
        d: &Derived,
        pair: Pair,
        at: (usize, usize),
        slop: f32,
    ) -> Option<(usize, usize)> {
        if self.cold_pair != Some(pair) {
            let a = d.body(pair.low)?;
            let b = d.body(pair.high)?;
            let Some((g, field, other, low)) = selection(&self.grids, a, b) else {
                return Some(at);
            };
            self.cold_parts.clear();
            if other.placed.len() == 1 && !other.placed.part(0).is_mesh() {
                parts(g, &field.placed, d.cold_bound(other), slop, |id| {
                    self.cold_parts.push(if low { (id, 0) } else { (0, id) });
                });
            }
            sort_unique(&mut self.cold_parts);
            self.cold_pair = Some(pair);
        }
        let i = self.cold_parts.partition_point(|&part| part < at);
        self.cold_parts.get(i).copied()
    }
    fn record(&mut self, paths: &[(u32, Aabb)]) {
        if !self.indexed || paths.is_empty() {
            return;
        }
        self.paths.extend_from_slice(paths);
        sort_by_key(&mut self.paths, |p| p.0);
        self.paths.dedup_by(|later, first| {
            if first.0 != later.0 {
                return false;
            }
            first.1 = tree::union(first.1, later.1);
            true
        });
    }

    fn rediscovered(
        &mut self,
        pair: Pair,
        d: &Derived,
        slop: f32,
        sweeps: &[Sweep],
    ) -> Option<bool> {
        let (g, field, other, low) = selection(&self.grids, d.body(pair.low)?, d.body(pair.high)?)?;
        let mut grew = false;
        if let Ok(at) = self.paths.binary_search_by_key(&other.id.index, |p| p.0) {
            let bound = self.paths[at].1;
            parts(g, &field.placed, bound, slop, |id| {
                let id = id as u32;
                let k = if low {
                    boundary::key(pair, id, 0)
                } else {
                    boundary::key(pair, 0, id)
                };
                if sweeps.binary_search_by_key(&k, |s| s.0).is_err() {
                    if let Err(at) = self.extra.binary_search(&k) {
                        self.extra.insert(at, k);
                        grew = true;
                    }
                }
            });
        }
        Some(grew)
    }
}

impl<I: Index> Fields<I> {
    fn select(&mut self, p: Pair, a: &Proxy, b: &Proxy, slop: f32) -> bool {
        let Some((g, field, other, low)) = selection(&self.grids, a, b) else {
            return false;
        };
        if other.placed.len() == 1 && !other.placed.part(0).is_mesh() {
            parts(g, &field.placed, other.bound, slop, |i| {
                self.selected.push(if low { (i, 0) } else { (0, i) })
            });
        }
        let start = self.extra.partition_point(|&k| boundary::pair(k) < p);
        self.selected.extend(
            self.extra[start..]
                .iter()
                .take_while(|&&k| boundary::pair(k) == p)
                .map(|k| (k.low_subshape as usize, k.high_subshape as usize)),
        );
        sort_unique(&mut self.selected);
        true
    }
}

fn parts<I: Index>(
    index: &I,
    placed: &Geometry,
    bound: Aabb,
    slop: f32,
    mut visit: impl FnMut(usize),
) {
    index.clusters(placed.local_xz(bound, slop), |id| {
        if id < placed.len() && placed.cluster_intersects(id, bound, slop) {
            visit(id);
        }
    });
}
