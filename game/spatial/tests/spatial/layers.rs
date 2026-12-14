//! What each filter finds: `Filter::ALL` every entity, one on no layer
//! (`Layers(0)`) and one with no `Layers` (on every layer) among them; a filter
//! by mask, those that share a bit with it, so never one on no layer, and none
//! for a mask of zero. Asked of every kind of query.

use super::*;

pub struct Four;

impl Game for Four {
    type Args = ();
    fn registration() -> Registration {
        meter::register::<Two>(Registration::new())
    }
    /// On no layer, on the first, on the second, and with no `Layers`.
    fn setup(w: &mut World, _: &()) {
        for (i, layers) in [Some(0), Some(1), Some(2), None].into_iter().enumerate() {
            let pose = Pose {
                translation: Vec3::new(1.0 + i as f32, 0.5, 0.5),
                ..Pose::IDENTITY
            };
            let e = w.spawn((
                Transform(pose),
                Extent {
                    half: Vec3::splat(0.25),
                },
            ));
            if let Some(layers) = layers {
                w.insert(e, Layers(layers));
            }
        }
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
}

/// The places of the four found, by every kind of query, for each filter.
fn found(seeds: &[Seed]) -> Check {
    let mut sim = Sim::new::<Four>((), 1, Identity::default()).map_err(text)?;
    inject(&mut sim, seeds);
    sim.edit(|w| -> Check {
        let all: Vec<Entity> = w.query::<&Extent>().iter().map(|r| r.0).collect();
        let v = spatial::of(w);
        let cases: [(&str, Filter, &[usize]); 4] = [
            ("Filter::ALL", Filter::ALL, &[0, 1, 2, 3]),
            ("Filter::layers(1)", Filter::layers(1), &[1, 3]),
            (
                "Filter::layers(u32::MAX)",
                Filter::layers(u32::MAX),
                &[1, 2, 3],
            ),
            ("Filter::layers(0)", Filter::layers(0), &[]),
        ];
        for (name, f, expected) in cases {
            let expected: Vec<Entity> = expected.iter().map(|i| all[*i]).collect();
            let (o, x) = (Vec3::new(0.0, 0.5, 0.5), Vec3::X);
            let mut answers = vec![
                ("within", v.within(o, 10.0, f)),
                ("in_box", v.in_box(o, Vec3::splat(9.0), f)),
            ];
            let near = v.nearest(o, None, 10, f).iter().map(|n| n.entity).collect();
            let ray = v.ray(o, x, None, f).iter().map(|h| h.entity).collect();
            answers.extend([("nearest", near), ("ray", ray)]);
            let first = v.ray_first(o, x, None, f).map(|h| h.entity);
            ensure!(
                first == expected.first().copied(),
                "{name}: ray_first found {first:?}, not the first of {expected:?}"
            );
            for (what, got) in answers {
                ensure!(
                    got == expected,
                    "{name}: {what} found {got:?}, not {expected:?}"
                );
            }
        }
        Ok(())
    })
}

#[test]
fn each_filter_finds_what_its_constructor_says() {
    found(&[]).unwrap();
}

#[test]
fn a_refresh_between_queries_reads_each_marked_row_once() {
    let mut sim = Sim::new::<Four>((), 1, Identity::default()).unwrap();
    sim.edit(|w| {
        let all = spatial::of(w).within(Vec3::ZERO, 10.0, Filter::ALL);
        let [first, second, third, fourth] = all[..] else {
            panic!("expected four boxes");
        };

        w.require_mut::<Transform>(third).0.translation.x = 8.0;
        w.remove::<Extent>(first);
        w.insert(third, Layers(8));
        meter::reset_work(w);
        let view = spatial::of(w);
        assert_eq!(
            view.within(Vec3::ZERO, 10.0, Filter::layers(8)),
            [third, fourth]
        );
        assert_eq!(view.within(Vec3::ZERO, 5.0, Filter::ALL), [second, fourth]);
        #[cfg(debug_assertions)]
        assert_eq!(meter::work(w).rows, 2);
    });
}

#[cfg(debug_assertions)]
#[test]
fn seeded_every_entity_found_by_a_mask_is_refused() {
    refused(found(&[Seed::AllByMask]), "Filter::ALL");
}
