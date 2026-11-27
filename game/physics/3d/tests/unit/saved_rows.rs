//! Saved manifold rows are input: every value a save can hold in a field the step
//! reads leaves the step completing or refusing, never panicking, and a refusal
//! leaves the save as it was.
use crate::fallback_tests::common::*;

fn awake(w: &mut World) {
    w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
}

/// Two roots whose child boxes touch; with `reparent`, the second child is then moved
/// onto the first root where it stands. The step after the edit.
fn reparented(reparent: bool) -> Result<(), StepError> {
    let mut sim = scene();
    let (first, second) = sim.edit(|w| {
        awake(w);
        no_gravity(w);
        let roots = [0., 5.].map(|x| body(w, x, 0., 2, circle(0.1)));
        let children = [1., -3.01].map(|x| {
            w.spawn((
                Transform(Pose {
                    translation: Vec3::new(x, 0., 0.),
                    ..Pose::IDENTITY
                }),
                Collider::new(block(0.5, 0.5)),
            ))
        });
        for (child, root) in children.into_iter().zip(roots) {
            w.set_parent(child, Some(root)).unwrap();
        }
        (roots[0], children)
    });
    sim.step(1);
    let pair = Pair::new(
        EntityKey::from_entity(second[0]),
        EntityKey::from_entity(second[1]),
    )
    .unwrap();
    assert!(sim.world().resource::<TouchingSet>().0.get(&pair).is_some());
    if reparent {
        sim.edit(|w| w.set_parent_keep_world(second[1], Some(first)).unwrap());
    }
    let result = sim.edit(step);
    if result.is_ok() && reparent {
        let touching = sim.world().resource::<TouchingSet>().0.get(&pair).is_some();
        assert!(!touching, "a pair on one root is retired");
    }
    result.map(drop)
}
#[test]
fn a_saved_pair_whose_children_now_share_a_root_is_retired() {
    assert_eq!(reparented(false), Ok(()));
    assert_eq!(reparented(true), Ok(()));
}

/// The values a saved float can hold that a step must survive.
const FLOATS: [f32; 10] = [
    f32::NAN,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::MAX,
    f32::MIN,
    1e-40,
    -1e-40,
    0.,
    -0.,
    2.,
];
/// One corruption of the saved rows: its name and the edit.
type Case = (String, Box<dyn Fn(&mut World)>);
/// A box resting awake on a floor beside a second, distant box, settled; its one
/// manifold's key.
fn resting() -> (Vec<u8>, ManifoldKey, Entity) {
    let mut sim = scene();
    let other = sim.edit(|w| {
        awake(w);
        floor(w);
        body(w, 0., 0.5, 2, block(0.5, 0.5));
        body(w, 10., 3., 2, block(0.5, 0.5))
    });
    sim.step(30);
    let metas = sim.world().resource::<ManifoldMetas3D>();
    let keys: Vec<_> = metas.0.iter().map(|(k, _)| *k).collect();
    let [key] = keys[..] else {
        panic!("{} manifolds", keys.len())
    };
    (sim.save(), key, other)
}
fn edit_meta(k: ManifoldKey, f: impl Fn(&mut ManifoldMeta3D) + 'static) -> Box<dyn Fn(&mut World)> {
    Box::new(move |w| {
        let mut metas = w.resource_mut::<ManifoldMetas3D>();
        let mut m = *metas.0.get(&k).unwrap();
        f(&mut m);
        metas.0.insert(k, m);
    })
}
fn edit_impulse(
    k: ManifoldKey,
    f: impl Fn(&mut ManifoldImpulse3D) + 'static,
) -> Box<dyn Fn(&mut World)> {
    Box::new(move |w| {
        let mut impulses = w.resource_mut::<ManifoldImpulses3D>();
        let mut m = *impulses.0.get(&k).unwrap();
        f(&mut m);
        impulses.0.insert(k, m);
    })
}
/// Moves both saved rows of `k` to the key `to` makes of it.
fn rekey(
    k: ManifoldKey,
    to: impl Fn(ManifoldKey) -> ManifoldKey + 'static,
) -> Box<dyn Fn(&mut World)> {
    Box::new(move |w| {
        let next = to(k);
        let mut metas = w.resource_mut::<ManifoldMetas3D>();
        let m = metas.0.remove(&k).unwrap();
        metas.0.insert(next, m);
        let mut impulses = w.resource_mut::<ManifoldImpulses3D>();
        let v = impulses.0.remove(&k).unwrap();
        impulses.0.insert(next, v);
    })
}
/// Every corruption of every field of the saved manifold rows, each field reached by
/// an exhaustive destructuring so a new field cannot go without cases.
fn cases(k: ManifoldKey, other: Entity) -> Vec<Case> {
    let ManifoldMeta3D {
        normal,
        count: _,
        reserved,
        features,
    } = ManifoldMeta3D::default();
    let ManifoldImpulse3D { jn, jt1, jt2 } = ManifoldImpulse3D::default();
    let ManifoldKey {
        low: _,
        high: _,
        low_subshape: _,
        high_subshape: _,
    } = k;
    let mut out: Vec<Case> = Vec::new();
    for (i, &x) in FLOATS.iter().enumerate() {
        for c in 0..normal.len() {
            out.push((
                format!("normal[{c}]={x}"),
                edit_meta(k, move |m| m.normal[c] = x),
            ));
        }
        let floats = [("jn", jn.len()), ("jt1", jt1.len()), ("jt2", jt2.len())];
        for (f, (name, n)) in floats.into_iter().enumerate() {
            for p in 0..n {
                let edit = move |m: &mut ManifoldImpulse3D| {
                    [&mut m.jn, &mut m.jt1, &mut m.jt2][f][p] = FLOATS[i]
                };
                out.push((format!("{name}[{p}]={x}"), edit_impulse(k, edit)));
            }
        }
    }
    for n in [0u8, 1, 4, 5, 255] {
        out.push((format!("count={n}"), edit_meta(k, move |m| m.count = n)));
    }
    for r in 0..reserved.len() {
        out.push((
            format!("reserved[{r}]"),
            edit_meta(k, move |m| m.reserved[r] = 0xff),
        ));
    }
    for p in 0..features.len() {
        for s in 0..2 {
            for v in [0, u32::MAX, 1 << 31] {
                let edit = move |m: &mut ManifoldMeta3D| m.features[p][s] = v;
                out.push((format!("features[{p}][{s}]={v}"), edit_meta(k, edit)));
            }
        }
        let dup = move |m: &mut ManifoldMeta3D| m.features[p] = m.features[(p + 1) % 4];
        out.push((format!("features[{p}] repeated"), edit_meta(k, dup)));
    }
    let gone = EntityKey {
        index: 999,
        generation: 0,
    };
    let other = EntityKey::from_entity(other);
    let stale = EntityKey {
        generation: other.generation + 1,
        ..other
    };
    let keyed: [(&str, fn(ManifoldKey, EntityKey) -> ManifoldKey, EntityKey); 6] = [
        ("high gone", |k, e| ManifoldKey { high: e, ..k }, gone),
        (
            "high another body",
            |k, e| ManifoldKey { high: e, ..k },
            other,
        ),
        (
            "high stale generation",
            |k, e| ManifoldKey { high: e, ..k },
            stale,
        ),
        (
            "high names low",
            |k, _| ManifoldKey { high: k.low, ..k },
            gone,
        ),
        (
            "low names high",
            |k, _| ManifoldKey { low: k.high, ..k },
            gone,
        ),
        (
            "subshape past range",
            |k, _| ManifoldKey {
                high_subshape: 7,
                low_subshape: u32::MAX - 2,
                ..k
            },
            gone,
        ),
    ];
    for (name, to, e) in keyed {
        out.push((format!("key {name}"), rekey(k, move |k| to(k, e))));
    }
    out
}
/// Runs each case through both paths: the edited world stepping, and its save
/// loaded and stepping. Returns every failure, and how many cases completed a step.
type Stepper = fn(&mut World) -> Result<StepReport, StepError>;
fn survive(filter: impl Fn(&str) -> bool, step: Stepper) -> (Vec<String>, usize, usize) {
    let (save, key, other) = resting();
    let mut failures = Vec::new();
    let (mut completed, mut total) = (0, 0);
    for (name, edit) in cases(key, other) {
        if !filter(&name) {
            continue;
        }
        total += 1;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut sim = Sim::load::<Scene>(&save).unwrap();
            sim.edit(|w| edit(w));
            let corrupt = sim.save();
            let mut legs = vec![sim];
            if let Ok(loaded) = Sim::load::<Scene>(&corrupt) {
                legs.push(loaded);
            }
            let mut done = 0;
            for mut sim in legs {
                let before = sim.save();
                match sim.edit(step) {
                    Ok(_) => {
                        sim.edit(step).map_err(|e| format!("second step {e:?}"))?;
                        done += 1;
                    }
                    Err(e) if sim.save() != before => {
                        return Err(format!("refusal {e:?} changed the save"))
                    }
                    Err(_) => {}
                }
            }
            Ok(done)
        }));
        match outcome {
            Ok(Ok(done)) => completed += usize::from(done > 0),
            Ok(Err(e)) => failures.push(format!("{name}: {e}")),
            Err(_) => failures.push(format!("{name}: panicked")),
        }
    }
    (failures, completed, total)
}
#[test]
fn a_corrupt_saved_manifold_row_never_panics_a_step() {
    let blocking = |n: &str| {
        [
            "normal[1]=NaN",
            "jn[0]=inf",
            "count=255",
            "features[0] repeated",
            "key high gone",
        ]
        .contains(&n)
    };
    let (failures, completed, total) = survive(blocking, step);
    assert_eq!(total, 5);
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(completed >= 3, "{completed} of {total} completed");
}
#[test]
#[ignore = "every field and value; runs hourly"]
fn every_corrupt_saved_manifold_value_leaves_the_step_whole() {
    let (failures, completed, total) = survive(|_| true, step);
    assert!(total >= 190, "{total} cases");
    println!("{completed} of {total} cases completed a step");
    assert!(
        failures.is_empty(),
        "{} failures: {failures:#?}",
        failures.len()
    );
    assert!(completed * 2 >= total, "{completed} of {total} completed");
}
/// Seed: a step that indexes the saved features by the saved count unchecked.
fn unchecked_count(w: &mut World) -> Result<StepReport, StepError> {
    let rows: Vec<ManifoldMeta3D> = w
        .resource::<ManifoldMetas3D>()
        .0
        .iter()
        .map(|(_, m)| *m)
        .collect();
    let last = rows
        .iter()
        .map(|m| m.features[usize::from(m.count) - 1])
        .last();
    std::hint::black_box(last);
    step(w)
}
#[test]
fn seeded_unchecked_saved_count_is_reported() {
    let (failures, _, total) = survive(|n| n.starts_with("count="), unchecked_count);
    assert_eq!(total, 5);
    assert_eq!(failures.len(), 3, "{failures:?}");
    assert!(
        failures.iter().all(|f| f.ends_with("panicked")),
        "{failures:?}"
    );
}
