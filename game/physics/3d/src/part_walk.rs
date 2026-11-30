use super::*;

pub(crate) trait Walk {
    fn prepare(&mut self, w: &World, d: &Derived);
    fn active(
        &mut self,
        pair: Pair,
        a: &Proxy,
        b: &Proxy,
        slop: f32,
        active: bool,
    ) -> impl Iterator<Item = (usize, usize)>;
    fn cold(
        &mut self,
        d: &Derived,
        pair: Pair,
        at: (usize, usize),
        slop: f32,
    ) -> Option<(usize, usize)>;
    fn record(&mut self, paths: &[(u32, exact_game_spatial::Aabb)]);
    fn rediscovered(
        &mut self,
        pair: Pair,
        d: &Derived,
        slop: f32,
        sweeps: &[Sweep],
    ) -> Option<bool>;
}

impl Walk for () {
    fn prepare(&mut self, _: &World, _: &Derived) {}
    fn active(
        &mut self,
        _: Pair,
        a: &Proxy,
        b: &Proxy,
        _: f32,
        active: bool,
    ) -> impl Iterator<Item = (usize, usize)> {
        all_parts(a, b, active)
    }
    fn cold(&mut self, _: &Derived, _: Pair, at: (usize, usize), _: f32) -> Option<(usize, usize)> {
        Some(at)
    }
    fn record(&mut self, _: &[(u32, exact_game_spatial::Aabb)]) {}
    fn rediscovered(&mut self, _: Pair, _: &Derived, _: f32, _: &[Sweep]) -> Option<bool> {
        None
    }
}

pub(crate) fn all_parts(
    a: &Proxy,
    b: &Proxy,
    active: bool,
) -> impl Iterator<Item = (usize, usize)> {
    let cols = b.placed.len();
    (0..if active { a.placed.len() } else { 0 }).flat_map(move |i| (0..cols).map(move |j| (i, j)))
}
