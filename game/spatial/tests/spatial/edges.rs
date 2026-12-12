use super::extremes::{bare, put, Tiny};
use super::*;
use spatial::Nearest;
struct One;
impl Grid for One {
    const CELL: f32 = 1.0;
    const COARSE: u32 = 8;
}
fn edges<G: Grid>(seeds: &[Seed], zero_k: bool) -> Check {
    let mut sim = bare::<G>(seeds);
    sim.edit(|w| {
        for full in [false, true] {
            if full {
                put(w, Vec3::splat(G::CELL * 0.5), Vec3::splat(G::CELL * 0.25));
            }
            let all = boxes(w);
            for p in [Vec3::splat(G::CELL * 0.5), Vec3::splat(G::CELL * 0.75)] {
                let q = Nearest {
                    point: p,
                    max: Some(0.0),
                    k: if zero_k { 0 } else { 1 },
                    filter: Filter::ALL,
                };
                let expected = brute_nearest(&all, p, q.max, q.k, &Made::ALL);
                let candidates = brute_nearest_candidates(&all, p, q.max, q.k, &Made::ALL);
                let v = spatial::of(w);
                ensure!(
                    v.nearest(p, q.max, q.k, q.filter) == expected,
                    "nearest edge differs from scan"
                );
                ensure!(
                    v.candidates(&q) == candidates,
                    "candidate edge differs from scan"
                );
                let mut out = [Vec::new(), Vec::new()];
                v.nearest_each(&[q, q], &mut out);
                ensure!(
                    out == [expected.clone(), expected],
                    "batch edge differs from scan"
                );
                let mut out = [Vec::new(), Vec::new()];
                v.candidates_each(&[q, q], &mut out);
                ensure!(
                    out == [candidates.clone(), candidates],
                    "candidate batch edge differs from scan"
                );
            }
        }
        Ok(())
    })
}
#[test]
fn nearest_zero_maximum_includes_surface_and_interior() {
    edges::<One>(&[], false).unwrap();
    edges::<Tiny>(&[], false).unwrap();
}
#[test]
fn nearest_zero_k_in_empty_and_full_worlds() {
    edges::<One>(&[], true).unwrap();
    edges::<Tiny>(&[], true).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_closed_bound_is_refused() {
    refused(edges::<One>(&[Seed::ClosedBound], false), "nearest edge");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_empty_bound_is_refused() {
    assert!(panics(|| {
        let _ = edges::<One>(&[Seed::EmptyBound], true);
    })
    .unwrap()
    .contains("k of them"));
}

/// Both cells holding the box are in the first ring outside the home cell.
/// A distant point makes that ring cost more keys than the grid holds, so
/// the fallback encounters the box in both cells. The left point has the
/// lower index of two tied points but the search starts on the right.
fn replacements(sparse: bool, seeds: &[Seed]) -> Check {
    let mut sim = bare::<One>(seeds);
    sim.edit(|w| {
        for x in [-0.5, 0.875, 0.75, 0.5, 0.25] {
            put(w, Vec3::new(x, 0.75, 0.5), Vec3::ZERO);
        }
        let point = Vec3::new(0.0, 0.75, 0.5);
        put(w, Vec3::new(0.0, 1.125, 0.5), Vec3::splat(0.125));
        if sparse {
            put(w, Vec3::splat(4.0), Vec3::ZERO);
        }
        let all = boxes(w);
        let queries = [1, 3, 4, 8].map(|k| Nearest {
            point,
            k,
            max: None,
            filter: Filter::ALL,
        });
        let mut out = queries.map(|_| Vec::new());
        spatial::of(w).nearest_each(&queries, &mut out);
        #[cfg(debug_assertions)]
        assert_eq!(meter::work(w).fallback_cells > 0, sparse);
        for (q, found) in queries.iter().zip(out) {
            let expected = brute_nearest(&all, point, None, q.k, &Made::ALL);
            ensure!(
                same_near(&found, &expected),
                "nearest replacement differs at k={}",
                q.k
            );
        }
        Ok(())
    })
}

#[test]
fn nearest_replacements_preserve_ties_and_unique_boxes() {
    replacements(false, &[]).unwrap();
    replacements(true, &[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_nearest_replacement_by_arrival_is_refused() {
    refused(
        replacements(false, &[Seed::TiesByArrival]),
        "nearest replacement",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_duplicate_in_the_fallback_is_refused() {
    refused(
        replacements(true, &[Seed::SpreadCleared]),
        "nearest replacement",
    );
}
