//! The ordinary rigid step specializes these calls to the empty implementation.
use super::*;

pub(crate) trait Ground: source_geometry::Narrow {
    fn wake(
        &mut self,
        _w: &World,
        _d: &mut Derived,
        _frontier: &mut Vec<u32>,
    ) -> Result<(), StepError> {
        Ok(())
    }
    fn reopened(&self, _frontier: &[u32], _before: usize, _required: &mut Vec<u32>) {}
    #[allow(dead_code)]
    fn pending(&self) -> bool {
        false
    }
    /// The logical key stays on the manifold and the sweep. Only geometry
    /// indexing uses the returned local subshape numbers.
    fn shapes<'a>(&'a self, d: &'a Derived, k: ManifoldKey) -> ([&'a Proxy; 2], ManifoldKey) {
        let ends = [k.low, k.high].map(|id| self.base(d, id).unwrap());
        self.resolve(ends, k)
    }
    fn resolve<'a>(
        &'a self,
        ends: [&'a Proxy; 2],
        k: ManifoldKey,
    ) -> ([&'a Proxy; 2], ManifoldKey) {
        (ends, k)
    }
    fn reserve_roots(&self, _slots: &mut Vec<usize>, _required: &[u32]) {}
    fn base<'a>(&'a self, d: &'a Derived, k: EntityKey) -> Option<&'a Proxy> {
        d.body(k)
    }
    fn root(&self, _id: u32) -> Option<&Proxy> {
        None
    }
    fn select(&self, _p: Pair) -> Option<&[(usize, usize)]> {
        None
    }
    fn parts<'a, I: Iterator<Item = (usize, usize)> + 'a>(
        &'a self,
        _selected: Option<&'a [(usize, usize)]>,
        ordinary: I,
    ) -> impl Iterator<Item = (usize, usize)> + 'a {
        ordinary
    }
    fn discover(
        &mut self,
        _w: &World,
        _d: &Derived,
        _active: &dyn Fn(u32) -> bool,
        _required: &mut Vec<u32>,
        _tested: &mut Vec<Pair>,
    ) -> Result<(), StepError> {
        Ok(())
    }
    fn map_rows(
        &mut self,
        _w: &World,
        _removed: &[ManifoldKey],
        _maps: &[MapRow],
        manifolds: u64,
    ) -> Result<u64, StepError> {
        Ok(manifolds)
    }
    fn scratch(&self) -> u64 {
        0
    }
    fn swept(&self) -> bool {
        false
    }
    fn paths(&mut self, _d: &Derived, _paths: &[(u32, exact_game_spatial::Aabb)]) {}
    fn retry(&mut self) -> bool {
        false
    }
    fn logical(&self, k: ManifoldKey) -> ManifoldKey {
        k
    }
    fn merge(&self, _d: &Derived, _k: ManifoldKey, _last: V, _shift: V, _p: &mut Patch) -> bool {
        true
    }
    fn name(&self, _k: ManifoldKey, _patch: &mut Patch) {}
    fn depth(&self, _k: ManifoldKey, depth: f32) -> f32 {
        depth
    }
    fn persistent(&self, _k: ManifoldKey) -> bool {
        true
    }
    fn surface_end(&self, _k: ManifoldKey) -> Option<usize> {
        None
    }
    fn discontinuous(&self, _p: Pair) -> bool {
        false
    }
    fn retire(&self, _d: &Derived, _previous: &mut Vec<ManifoldKey>) {}
    fn invalid(&self, _k: ManifoldKey) -> bool {
        false
    }
}
impl Ground for () {}
