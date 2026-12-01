#[derive(Clone, Copy, PartialEq, Debug)]
enum Change {
    Jump,
    Neighbor,
    Shared,
    Adjacency,
    Sample,
    Friction,
    Restitution,
    On,
    Touches,
}
fn draw(offset: i32, len: i32, flags: u8) -> Draw {
    let mut d = Draw::new(Law::Seam, || 1);
    d.offset = offset;
    d.tiles = (0..len).map(|x| (x, flags)).collect();
    d.levels = vec![0.; len as usize + 1];
    d
}
fn flat_field(d: &Draw) -> src::Heights {
    src::Heights::read(
        Vec3::ZERO,
        1.,
        [d.offset, -1],
        [d.offset + d.levels.len() as i32 - 1, 1],
        |_| 0.,
    )
}
fn rest(
    mut s: Sim,
    seed: usize,
    field: bool,
    flags: u8,
    count: usize,
    change: Change,
    absent: bool,
) -> Result<(), String> {
    let natural = seed == 811;
    let offset = if natural { 0 } else { -(seed as i32 % 17) - 4 };
    let d = draw(offset, 5, flags);
    let at = Pose::IDENTITY;
    let jumping = change == Change::Jump;
    let mut motion = if jumping {
        src::SourceMotion::Advance {
            previous: at,
            current: at,
        }
    } else {
        src::SourceMotion::Fixed
    };
    let owner = s.edit(|w| {
        let e = body(w, 0., 0., u8::from(jumping), circle(0.1));
        w.remove::<Collider>(e);
        e
    });
    let mut f = Floor::new(&d, owner);
    f.heights = flat_field(&d);
    let base = if field { 0. } else { 1. };
    let x = offset as f32
        + if change == Change::Shared && count > 1 {
            2.15
        } else if change == Change::Shared {
            2.
        } else {
            1.5
        };
    let half = if count == 1 && change == Change::Shared && seed == 17 {
        0.5
    } else {
        0.2
    };
    let shape = if count == 1 {
        circle(half)
    } else {
        block(0.2, 0.2)
    };
    let bodies: Vec<_> = s.edit(|w| {
        (0..count)
            .map(|i| body(w, x, base + half + i as f32 * 0.4, 2, shape))
            .collect()
    });
    let mut binding = src::Binding {
        collider: owner,
        root: jumping.then_some(owner),
        on: 1,
        touches: !0,
        friction: 0.5,
        restitution: 0.,
    };
    let tick = |s: &mut Sim, f: &mut Floor, b, m| {
        s.edit(|w| f.bound_step(w, field, b, m, &mut ample()))
            .map_err(|e| format!("{e:?}"))
    };
    for _ in 0..if natural { 160 } else { 2 } {
        tick(&mut s, &mut f, binding, motion)?;
    }
    let supported = |s: &Sim| {
        s.world()
            .resource::<Metas>()
            .0
            .iter()
            .any(|(k, _)| k.low.to_entity() == owner && k.high.to_entity() == bodies[0])
    };
    if !supported(&s) {
        return Err("no initial manifold".into());
    }
    let slop = s.world().resource::<PhysicsConfig>().slop;
    let depth = slop * [0., 0.4, 0.8, 1.][seed % 4];
    // Choose the closest representable pose on the supported side of the band.
    let y = (base + half - depth).next_up();
    let lift = if jumping && seed == 212 {
        slop * 0.25
    } else {
        0.
    };
    let positions: Vec<_> = s.edit(|w| {
        bodies
            .iter()
            .enumerate()
            .map(|(i, &e)| {
                if natural {
                    return w.require::<Transform>(e).0.translation.y;
                }
                let mut p = at;
                p.translation = Vec3::new(x, y + i as f32 * 0.4, 0.);
                w.insert(e, Transform(p));
                velocity(w, e, 0., 0.);
                p.translation.y
            })
            .collect()
    });
    match change {
        Change::Jump => {
            let to = Pose {
                translation: Vec3::new(0.05, lift, 0.),
                ..at
            };
            s.edit(|w| w.insert(owner, Transform(to)));
            motion = src::SourceMotion::Jump {
                previous: Some(at),
                current: to,
            };
        }
        Change::Neighbor | Change::Shared | Change::Adjacency => {
            let cell = match change {
                Change::Shared => [offset + 1, 0],
                Change::Neighbor => [offset + 1, -1],
                _ => [offset + 2, 0],
            };
            let next = if f.layer.get(cell) == Cell::EMPTY {
                Cell {
                    tile: 1,
                    flags: SOLID,
                }
            } else {
                Cell::EMPTY
            };
            f.layer.set(cell, next);
            f.watch.observe(owner, &f.layer, &mut f.edits).unwrap();
            if change == Change::Adjacency && flags == ONE_WAY {
                use src::rigid::{Moved, RigidSource, RigidTiles};
                let saved = s.world().resource::<SavedGround>();
                let mut receipt = Some(tile_receipt(&saved, owner).clone());
                let source = RigidTiles {
                    binding,
                    motion,
                    layer: &f.layer,
                    edits: &f.edits,
                    watch: &f.watch,
                };
                let mut under = None;
                source
                    .revise(&mut receipt, &mut ample(), &mut |c| {
                        if c.part.as_cell() == [offset + 1, 0] {
                            under = Some(c.moved());
                        }
                    })
                    .unwrap();
                assert_eq!(under, Some(Moved::Adjacency));
            }
        }
        Change::Sample => {
            assert!(f.heights.set([offset + 3, 0], -0.5));
        }
        Change::Friction => binding.friction = 0.4,
        Change::Restitution => binding.restitution = 0.05,
        Change::On => binding.on |= 2,
        Change::Touches => binding.touches &= !2,
    }
    let mut missed = Vec::new();
    for n in 1..=60 {
        if n == 2 && natural {
            s.edit(|w| velocity(w, bodies[0], 0., 0.));
        }
        if absent {
            s.edit(|w| sources::step(w, &mut [], &mut ample()))
                .map_err(|e| format!("{e:?}"))?;
        } else {
            tick(&mut s, &mut f, binding, motion)?;
        }
        if let src::SourceMotion::Jump { current, .. } = motion {
            motion = src::SourceMotion::Advance {
                previous: current,
                current,
            };
        }
        if n == 1 || n == 60 {
            for (&e, &before) in bodies.iter().zip(&positions) {
                let height = s.world().require::<Transform>(e).0.translation.y;
                let before = before + lift;
                if !supported(&s) || (height - before).abs() > 0.025 {
                    missed.push(format!(
                        "tick {n} y={height} expected {before} fell={} manifold={}",
                        height < before,
                        supported(&s)
                    ));
                }
            }
        }
    }
    if missed.is_empty() {
        Ok(())
    } else {
        Err(missed.join(", "))
    }
}

fn trip(
    mut s: Sim,
    d: &Draw,
    field: bool,
    limits: Limits,
    at: Pose,
    vx: f32,
    ticks: usize,
) -> Result<(Pose, u64, usize, usize), String> {
    let (owner, mover) = s.edit(|w| {
        w.insert_resource(limits);
        let owner = w.spawn(());
        let mover = body(w, at.translation.x, at.translation.y, 2, block(0.2, 0.2));
        w.insert(mover, Transform(at));
        velocity(w, mover, vx, 0.);
        w.insert(
            mover,
            Material {
                friction: 0.,
                restitution: 0.,
            },
        );
        (owner, mover)
    });
    let mut f = Floor::new(d, owner);
    f.heights = flat_field(d);
    for n in 0..ticks {
        s.edit(|w| f.step(w, field, src::SourceMotion::Fixed, &mut ample()))
            .map_err(|e| format!("tick {n}: {e:?}"))?;
    }
    let pose = s.world().require::<Transform>(mover).0;
    let q = pose.translation;
    if (q.x - at.translation.x - vx * ticks as f32 / 60.).abs() > 0.12
        || (q.y - if field { 0.2 } else { 1.2 }).abs() > DEPTH
    {
        return Err(format!(
            "trip ended at {q:?}, velocity {:?}",
            s.world().require::<Speed>(mover).linear
        ));
    }
    let obstacles = s.world().resource::<SavedGround>();
    let slots = &obstacles.iter().next().unwrap().slots;
    Ok((
        pose,
        slots.rows(),
        exact_game_data::encode(slots).len(),
        s.save().len(),
    ))
}
fn travel(make: fn() -> Sim, field: bool, variant: usize) -> Result<(), String> {
    let parts = [10, 100, 147, 200][variant];
    let limits = Limits::sized(4, [6, 8, 10, 12][variant], 4);
    let offset = match variant {
        1 => 0,
        2 => -8192 - parts - 3,
        _ => -parts - 3,
    };
    let d = draw(offset, parts + 4, SOLID);
    let start = offset as f32 + 0.5;
    let speed = if variant == 1 && !field { 4. } else { 30. };
    let ticks = (parts as f32 * 60. / speed) as usize;
    let initial = Pose {
        translation: Vec3::new(start, if field { 0.2 } else { 1.2 }, 0.),
        ..Pose::IDENTITY
    };
    trip(make(), &d, field, limits, initial, speed, 1)?;
    let (end, rows, index_bytes, bytes) = trip(make(), &d, field, limits, initial, speed, ticks)?;
    let (_, fresh_rows, fresh_index, fresh_bytes) = trip(make(), &d, field, limits, end, 0., 1)?;
    eprintln!("trip field={field} parts={parts} rows={rows}/{fresh_rows} index={index_bytes}/{fresh_index} save={bytes}/{fresh_bytes}");
    if rows == 0 || rows != fresh_rows || index_bytes != fresh_index || bytes > fresh_bytes {
        Err(format!(
            "rows {rows}/{fresh_rows}, save {bytes}/{fresh_bytes}"
        ))
    } else {
        Ok(())
    }
}
