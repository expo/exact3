//! Exact at every finite input: distances that square past what an `f32` holds,
//! or below it, cells far smaller and far larger than one unit, ray directions of
//! any finite length, and hits farther than an `f32` holds; each answer compared
//! with exact integer arithmetic over the inputs' bits (`exact.rs`). And what is
//! not accepted is refused by name.

use super::exact::{near2, rounds, Big};
use super::*;
use exact_game_spatial::Within;
use std::marker::PhantomData;

pub struct Tiny;
impl Grid for Tiny {
    const CELL: f32 = 1e-30;
    const COARSE: u32 = 8;
}

pub struct Vast;
impl Grid for Vast {
    const CELL: f32 = 1e20;
    const COARSE: u32 = 8;
}

/// A world with nothing in it but what a check spawns.
pub struct Bare<G>(PhantomData<G>);

impl<G: Grid> Game for Bare<G> {
    type Args = ();
    fn registration() -> Registration {
        meter::register::<G>(Registration::new())
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
}

pub fn bare<G: Grid>(seeds: &[Seed]) -> Sim {
    let mut sim = Sim::new::<Bare<G>>((), 1, Identity::default()).expect("a bare world");
    inject(&mut sim, seeds);
    sim
}

/// Spawns a box of half extents `half` at `at`, and runs the pose step.
pub fn put(w: &mut World, at: Vec3, half: Vec3) -> Entity {
    let pose = Pose {
        translation: at,
        ..Pose::IDENTITY
    };
    let e = w.spawn((Transform(pose), Extent { half }));
    w.propagate();
    e
}

/// The entities whose boxes are within `r` of `c`, exactly.
fn exact_within(all: &[(Entity, Aabb, u32)], c: Vec3, r: f32) -> Vec<Entity> {
    let r2 = Big::of(r).square();
    all.iter()
        .filter(|x| near2(&x.1, c) <= r2)
        .map(|x| x.0)
        .collect()
}

/// The `k` nearest within `max`, by their exact distances and then by index.
fn exact_nearest(
    all: &[(Entity, Aabb, u32)],
    p: Vec3,
    max: Option<f32>,
    k: usize,
) -> Vec<(Entity, Big)> {
    let mut found: Vec<(Entity, Big)> = all.iter().map(|x| (x.0, near2(&x.1, p))).collect();
    if let Some(max) = max {
        found.retain(|x| x.1 <= Big::of(max).square());
    }
    found.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.index.cmp(&b.0.index)));
    found.truncate(k);
    found
}

/// Asks `within` and `nearest` of a world and compares them with a brute scan in
/// the test's own `f64` arithmetic, bit for bit, and with exact arithmetic: the
/// same entities within the radius, each distance within one step of an `f32`
/// of the exact one, and, where `order` says, the nearest in the exact order.
/// Distances that differ by less than `f64` rounding are ordered by index, so
/// the random sweeps leave the order to the `f64` scan.
fn agree(
    w: &mut World,
    c: Vec3,
    r: f32,
    max: Option<f32>,
    k: usize,
    order: bool,
    at: &str,
) -> Check {
    let all = boxes(w);
    let found = spatial::of(w).within(c, r, Filter::ALL);
    let (brute, exact) = (
        brute_within(&all, c, r, &Made::ALL),
        exact_within(&all, c, r),
    );
    ensure!(
        found == brute && found == exact,
        "within({c:?}, {r}) {at}: the index found {found:?}, a scan {brute:?}, exact arithmetic {exact:?}"
    );
    let found = spatial::of(w).nearest(c, max, k, Filter::ALL);
    let brute = brute_nearest(&all, c, max, k, &Made::ALL);
    ensure!(
        same_near(&found, &brute),
        "nearest({c:?}, {max:?}, {k}) {at}: the index found {found:?}, a scan {brute:?}"
    );
    let exact = exact_nearest(&all, c, max, usize::MAX);
    for n in &found {
        let square = exact.iter().find(|x| x.0 == n.entity).map(|x| x.1);
        ensure!(
            square.is_some_and(|s| rounds(n.distance, s)),
            "nearest({c:?}) {at}: {} is {} away, not within a step of the exact distance",
            n.entity,
            n.distance
        );
    }
    let (order_found, want): (Vec<Entity>, Vec<Entity>) = (
        found.iter().map(|n| n.entity).collect(),
        exact.iter().take(k).map(|n| n.0).collect(),
    );
    ensure!(
        !order || order_found == want,
        "nearest({c:?}, {max:?}, {k}) {at}: the index found {order_found:?}, exact arithmetic {want:?}"
    );
    Ok(())
}

/// The reviews' cases, then random worlds whose coordinates, extents, radii and
/// cells span from 1e-30 to 1e30.
fn exact_at_extremes(seeds: &[Seed]) -> Check {
    // A point that moves 1e-25 from the origin, in cells of 1e-30: its distance
    // squares to below what an f32 holds.
    let mut sim = bare::<Tiny>(seeds);
    sim.edit(|w| -> Check {
        let e = put(w, Vec3::ZERO, Vec3::ZERO);
        agree(w, Vec3::ZERO, 0.0, None, 1, true, "at the origin")?;
        w.require_mut::<Transform>(e).0.translation = Vec3::new(1e-25, 0.0, 0.0);
        w.propagate();
        agree(w, Vec3::ZERO, 0.0, Some(0.0), 1, true, "moved 1e-25")?;
        agree(w, Vec3::ZERO, 1e-25, Some(1e-25), 1, true, "moved 1e-25")?;
        agree(w, Vec3::ZERO, 9e-26, None, 1, true, "moved 1e-25")
    })?;
    // A point at 1e30, on the coarse list, and radii of 1e20 and 1e30: their
    // squares are past what an f32 holds.
    let mut sim = bare::<Two>(seeds);
    sim.edit(|w| -> Check {
        put(w, Vec3::new(1e30, 0.0, 0.0), Vec3::ZERO);
        put(w, Vec3::new(3.0, 0.0, 0.0), Vec3::ZERO);
        agree(
            w,
            Vec3::ZERO,
            1e20,
            Some(1e20),
            2,
            true,
            "with a point at 1e30",
        )?;
        agree(w, Vec3::ZERO, 1e30, None, 2, true, "with a point at 1e30")
    })?;
    // Cells of 1e20 and a search out to 1e30, whose rings square past an f32.
    let mut sim = bare::<Vast>(seeds);
    sim.edit(|w| -> Check {
        put(w, Vec3::new(5e20, 0.0, 0.0), Vec3::ZERO);
        put(w, Vec3::new(-9e21, 1e21, 0.0), Vec3::splat(1e20));
        agree(w, Vec3::ZERO, 1e30, Some(1e30), 1, true, "in cells of 1e20")?;
        agree(
            w,
            Vec3::new(0.0, 0.0, 1e22),
            2e22,
            Some(1e30),
            2,
            true,
            "in cells of 1e20",
        )
    })?;
    sweep::<Tiny>(seeds, 1)?;
    sweep::<Two>(seeds, 2)?;
    sweep::<Vast>(seeds, 3)
}

/// A number of either sign whose magnitude is anywhere from 1e-30 to 1e30, or
/// zero, or of the scale of the grid.
fn extreme(rng: &mut Rng, scale: f32) -> f32 {
    let sign = if rng.chance(50) { 1.0 } else { -1.0 };
    match rng.below(8) {
        0 => 0.0,
        1..=2 => sign * scale * rng.range(0.0, 40.0),
        _ => {
            let e = rng.below(61) as i32 - 30;
            let ten = (0..e.abs()).fold(1.0f64, |x, _| x * 10.0);
            let p = if e < 0 { 1.0 / ten } else { ten };
            sign * (rng.range(1.0, 10.0) as f64 * p) as f32
        }
    }
}

fn sweep<G: Grid>(seeds: &[Seed], seed: u64) -> Check {
    let mut rng = Rng(seed * 31 + 7);
    let point = |rng: &mut Rng| {
        let mut x = || extreme(rng, G::CELL);
        Vec3::new(x(), x(), x())
    };
    for world in 0..4 {
        let mut sim = bare::<G>(seeds);
        sim.edit(|w| -> Check {
            for _ in 0..40 {
                let at = point(&mut rng);
                let (x, y) = (extreme(&mut rng, G::CELL), extreme(&mut rng, G::CELL));
                let half = Vec3::new(x.abs(), y.abs(), 0.0);
                let half = if rng.chance(30) { Vec3::ZERO } else { half };
                put(w, at, half);
            }
            let all = boxes(w);
            for q in 0..60 {
                let at = format!("in sweep {seed}, world {world}, request {q}");
                let c = point(&mut rng);
                let r = extreme(&mut rng, G::CELL).abs();
                let max = rng.chance(50).then(|| extreme(&mut rng, G::CELL).abs());
                let k = 1 + rng.below(6) as usize;
                agree(w, c, r, max, k, false, &at)?;
                let (a, b) = (point(&mut rng), point(&mut rng));
                let q_box = Aabb {
                    min: Vec3::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)),
                    max: Vec3::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)),
                };
                let found = spatial::of(w).in_box(q_box.min, q_box.max, Filter::ALL);
                let brute = brute_in_box(&all, q_box, &Made::ALL);
                ensure!(
                    found == brute,
                    "in_box({q_box:?}) {at}: the index found {found:?}, a scan {brute:?}"
                );
                let d = point(&mut rng);
                let d = if d == Vec3::ZERO { Vec3::Z } else { d };
                let found = spatial::of(w).ray(c, d, max, Filter::ALL);
                let brute = brute_ray(&all, c, d, max, &Made::ALL);
                ensure!(
                    same_hits(&found, &brute),
                    "ray({c:?}, {d:?}, {max:?}) {at}: the index found {found:?}, a scan {brute:?}"
                );
                let first = spatial::of(w).ray_first(c, d, max, Filter::ALL);
                ensure!(
                    same_hits(first.as_slice(), &brute[..brute.len().min(1)]),
                    "ray_first({c:?}, {d:?}, {max:?}) {at}: the index found {first:?}, a scan {:?}",
                    brute.first()
                );
            }
            proven(w, "in the sweep")
        })?;
    }
    Ok(())
}

#[test]
fn every_answer_is_exact_at_extremes() {
    exact_at_extremes(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_distances_squared_in_f32_are_refused() {
    refused(exact_at_extremes(&[Seed::Narrow32]), "moved 1e-25");
}

fn nearest_overflow(seeds: &[Seed]) -> Check {
    let mut sim = bare::<Two>(seeds);
    sim.edit(|w| {
        let far = put(w, Vec3::new(3e38, 0.0, 0.0), Vec3::ZERO);
        let from = Vec3::new(-3e38, 0.0, 0.0);
        let refusal = panics(|| drop(spatial::of(w).nearest(from, None, 1, Filter::ALL)));
        let distance = 2.0 * f64::from(3e38_f32);
        ensure!(
            refusal.as_ref().is_some_and(|r| {
                r.contains(&format!("{far} is {distance} from the point {from:?}"))
                    && r.contains("ask from a nearer point")
            }),
            "a nearest result 6e38 away is not refused by name: {refusal:?}"
        );
        Ok(())
    })
}

#[test]
fn a_nearest_distance_past_an_f32_names_the_entity_distance_and_point() {
    nearest_overflow(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_nearest_distance_past_an_f32_that_is_returned_is_refused() {
    refused(nearest_overflow(&[Seed::Unchecked]), "is not refused");
}

/// A hit, and the distance and point it should have, compared exactly: the
/// distance and each coordinate within a step of an `f32` of the exact ones.
fn hit_at(hit: Option<Hit>, e: Entity, t: Big, point: Vec3, normal: Vec3, what: &str) -> Check {
    let Some(hit) = hit else {
        return Err(format!("{what} hits nothing"));
    };
    let near = |a: f32, b: f32| a == b || a.next_up() == b || a.next_down() == b;
    ensure!(
        hit.entity == e
            && rounds(hit.distance, t.square())
            && near(hit.point.x, point.x)
            && near(hit.point.y, point.y)
            && near(hit.point.z, point.z)
            && hit.normal == normal,
        "{what} hits {hit:?}, not {e} at {point:?} through {normal:?}"
    );
    Ok(())
}

/// Directions far longer and far shorter than one, along an axis and a
/// diagonal; a hit 3e38 along a ray, and one 6e38 along it, past what an `f32`
/// holds, which is refused by name with no greatest distance and is out of
/// reach with the greatest an `f32` holds.
fn rays_at_extremes(seeds: &[Seed]) -> Check {
    let mut sim = bare::<Two>(seeds);
    sim.edit(|w| -> Check {
        let a = put(w, Vec3::new(5.0, 0.0, 0.0), Vec3::splat(0.5));
        let b = put(w, Vec3::new(5.0, 5.0, 0.0), Vec3::splat(0.5));
        for d in [Vec3::X, Vec3::new(1e20, 0.0, 0.0), Vec3::new(1e-30, 0.0, 0.0)] {
            let what = format!("a ray along {d:?}");
            let hit = panics(|| { let _ = spatial::of(w).ray_first(Vec3::ZERO, d, None, Filter::ALL); });
            ensure!(hit.is_none(), "{what} is refused: {hit:?}");
            let first = spatial::of(w).ray_first(Vec3::ZERO, d, None, Filter::ALL);
            hit_at(first, a, Big::of(4.5), Vec3::new(4.5, 0.0, 0.0), -Vec3::X, &what)?;
        }
        let mut diagonal = |d: Vec3| -> Result<Vec<Hit>, String> {
            let mut out = Vec::new();
            match panics(|| out = spatial::of(w).ray(Vec3::ZERO, d, Some(20.0), Filter::ALL)) {
                Some(why) => Err(format!("a ray along {d:?} is refused: {why}")),
                None => Ok(out),
            }
        };
        let one = diagonal(Vec3::new(1.0, 1.0, 0.0))?;
        let long = diagonal(Vec3::new(1e20, 1e20, 0.0))?;
        let short = diagonal(Vec3::new(1e-30, 1e-30, 0.0))?;
        ensure!(
            one.len() == 1 && one[0].entity == b && same_hits(&one, &long) && same_hits(&one, &short),
            "a diagonal ray of length 1 hits {one:?}, of length 1e20 {long:?}, and of 1e-30 {short:?}"
        );
        Ok(())
    })?;
    let mut sim = bare::<Two>(seeds);
    sim.edit(|w| -> Check {
        let far = put(w, Vec3::new(3e38, 0.0, 0.0), Vec3::ZERO);
        let from = Vec3::new(-3e38, 0.0, 0.0);
        let first = spatial::of(w).ray_first(Vec3::ZERO, Vec3::X, None, Filter::ALL);
        hit_at(
            first,
            far,
            Big::of(3e38),
            Vec3::new(3e38, 0.0, 0.0),
            -Vec3::X,
            "a ray to 3e38",
        )?;
        let refusal = panics(|| drop(spatial::of(w).ray(from, Vec3::X, None, Filter::ALL)));
        ensure!(
            refusal.as_ref().is_some_and(
                |r| r.contains("farther than an f32 holds") && r.contains("nearer origin")
            ),
            "a hit 6e38 along a ray is not refused by name: {refusal:?}"
        );
        let refusal = panics(|| {
            let _ = spatial::of(w).ray_first(from, Vec3::X, None, Filter::ALL);
        });
        ensure!(
            refusal.is_some(),
            "a first hit 6e38 along a ray is not refused"
        );
        let short = spatial::of(w).ray(from, Vec3::X, Some(f32::MAX), Filter::ALL);
        ensure!(
            short.is_empty(),
            "a ray whose greatest distance is less than 6e38 hits {short:?}"
        );
        Ok(())
    })?;
    // A ray from 1e30 into cells of 1e-30: its walk would take more stretches
    // than a count holds.
    let mut sim = bare::<Tiny>(seeds);
    sim.edit(|w| -> Check {
        let at = put(w, Vec3::ZERO, Vec3::ZERO);
        let from = Vec3::new(1e30, 0.0, 0.0);
        let what = "a ray from 1e30 in cells of 1e-30";
        let first = panics(|| {
            let _ = spatial::of(w).ray_first(from, -Vec3::X, None, Filter::ALL);
        });
        ensure!(first.is_none(), "{what} is refused: {first:?}");
        let first = spatial::of(w).ray_first(from, -Vec3::X, None, Filter::ALL);
        hit_at(first, at, Big::of(1e30), Vec3::ZERO, Vec3::X, what)?;
        let all = spatial::of(w).ray(from, -Vec3::X, None, Filter::ALL);
        ensure!(all.len() == 1, "{what} hits {all:?}");
        Ok(())
    })
}

#[test]
fn rays_of_any_finite_direction_hit_exactly_or_are_refused() {
    rays_at_extremes(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_direction_set_to_length_one_in_f32_is_refused() {
    refused(rays_at_extremes(&[Seed::Unit32]), "is refused");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_hit_past_an_f32_that_is_returned_is_refused() {
    refused(rays_at_extremes(&[Seed::Unchecked]), "is not refused");
}

/// What a request is refused for, and the words that name it.
fn refusals(seeds: &[Seed]) -> Check {
    let (inf, nan) = (f32::INFINITY, f32::NAN);
    type Ask = Box<dyn Fn(&spatial::View)>;
    let cases: Vec<(&str, &str, Ask)> = vec![
        (
            "a centre at infinity",
            "every coordinate finite",
            Box::new(move |v| drop(v.within(Vec3::new(inf, 0.0, 0.0), 1.0, Filter::ALL))),
        ),
        (
            "an infinite radius",
            "finite distance",
            Box::new(move |v| drop(v.within(Vec3::ZERO, inf, Filter::ALL))),
        ),
        (
            "a radius that is not a number",
            "finite distance",
            Box::new(move |v| drop(v.within(Vec3::ZERO, nan, Filter::ALL))),
        ),
        (
            "a negative radius",
            "at least zero",
            Box::new(|v| drop(v.within(Vec3::ZERO, -1.0, Filter::ALL))),
        ),
        (
            "a box corner at infinity",
            "every coordinate finite",
            Box::new(move |v| drop(v.in_box(Vec3::splat(-inf), Vec3::ZERO, Filter::ALL))),
        ),
        (
            "a box inside out",
            "past its max",
            Box::new(|v| drop(v.in_box(Vec3::ONE, Vec3::ZERO, Filter::ALL))),
        ),
        (
            "an infinite greatest distance",
            "or `None` for none",
            Box::new(move |v| drop(v.nearest(Vec3::ZERO, Some(inf), 1, Filter::ALL))),
        ),
        (
            "a greatest distance that is not a number",
            "or `None` for none",
            Box::new(move |v| drop(v.nearest(Vec3::ZERO, Some(nan), 1, Filter::ALL))),
        ),
        (
            "a negative greatest distance",
            "or `None` for none",
            Box::new(|v| drop(v.ray(Vec3::ZERO, Vec3::X, Some(-1.0), Filter::ALL))),
        ),
        (
            "an origin that is not a number",
            "every coordinate finite",
            Box::new(move |v| drop(v.ray(Vec3::new(nan, 0.0, 0.0), Vec3::X, None, Filter::ALL))),
        ),
        (
            "an infinite direction",
            "every coordinate finite",
            Box::new(move |v| {
                let _ = v.ray_first(Vec3::ZERO, Vec3::new(inf, 0.0, 0.0), None, Filter::ALL);
            }),
        ),
        (
            "a zero direction",
            "direction is zero",
            Box::new(|v| drop(v.ray(Vec3::ZERO, Vec3::ZERO, None, Filter::ALL))),
        ),
        (
            "a candidate centre at infinity",
            "every coordinate finite",
            Box::new(move |v| {
                drop(v.candidates(&Within {
                    center: Vec3::splat(inf),
                    radius: 1.0,
                    filter: Filter::ALL,
                }))
            }),
        ),
    ];
    for (what, words, ask) in cases {
        let mut sim = bare::<Two>(seeds);
        let said = sim.edit(|w| {
            put(w, Vec3::ZERO, Vec3::ONE);
            panics(|| ask(&spatial::of(w)))
        });
        ensure!(
            said.as_ref().is_some_and(|s| s.contains(words)),
            "{what} is not refused by name: {said:?}"
        );
    }
    let entities: [(&str, Vec3, Vec3, &str); 4] = [
        (
            "an infinite extent",
            Vec3::ZERO,
            Vec3::new(inf, 1.0, 1.0),
            "the extent of entity",
        ),
        (
            "an extent that is not a number",
            Vec3::ZERO,
            Vec3::new(nan, 1.0, 1.0),
            "the extent of entity",
        ),
        (
            "a pose at infinity",
            Vec3::new(0.0, -inf, 0.0),
            Vec3::ONE,
            "the box of entity",
        ),
        (
            "a box past an f32",
            Vec3::new(3e38, 0.0, 0.0),
            Vec3::splat(2e38),
            "the box of entity",
        ),
    ];
    for (what, at, half, words) in entities {
        let mut sim = bare::<Two>(seeds);
        let said = sim.edit(|w| {
            let e = put(w, at, half);
            panics(|| {
                spatial::of(w);
            })
            .map(|s| (s, e))
        });
        ensure!(
            said.as_ref()
                .is_some_and(|(s, e)| s.contains(words) && s.contains(&e.to_string())),
            "an entity with {what} is not refused by name: {said:?}"
        );
    }
    Ok(())
}

#[test]
fn what_is_not_accepted_is_refused_by_name() {
    refusals(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_requests_and_entities_left_unchecked_are_refused() {
    refused(refusals(&[Seed::Unchecked]), "is not refused by name");
}
