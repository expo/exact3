use super::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Course {
    Solid,
    Platform,
    Mixed,
    Field,
    Fold,
    Wall,
    Ridge,
}
fn cross(course: Course, seed: usize, omit: bool) -> Result<(), String> {
    let field = matches!(course, Course::Field | Course::Fold | Course::Ridge);
    let impact = matches!(course, Course::Wall | Course::Ridge);
    let offset = -14 - (seed % 7) as i32;
    let mut d = draw(offset, 12, SOLID);
    if impact {
        d.tiles = vec![(4, SOLID)];
    }
    for (x, flags) in &mut d.tiles {
        if course == Course::Platform || course == Course::Mixed && *x % 2 == 0 {
            *flags = ONE_WAY;
        }
    }
    let mut s = sim();
    let owner = s.edit(|w| w.spawn(()));
    let mut f = Floor::new(&d, owner);
    let ridge = 2. + (seed % 3) as f32 * 0.25;
    f.heights =
        src::Heights::read(
            Vec3::ZERO,
            1.,
            [offset, -2],
            [offset + 12, 2],
            |[x, z]| match course {
                Course::Fold => -0.25 * z.abs() as f32,
                Course::Ridge if x == offset + 5 && z == 0 => ridge,
                _ => 0.,
            },
        );
    let positive = impact || seed % 2 == 1;
    let x = offset as f32
        + if impact {
            2.5
        } else if positive {
            1.5
        } else {
            10.5
        };
    let y = if impact {
        0.5
    } else if field {
        0.2
    } else {
        1.2
    };
    let vx = if impact {
        250.
    } else {
        (if positive { 1. } else { -1. }) * (5. + (seed % 4) as f32)
    };
    let a = s.edit(|w| {
        let a = body(w, x, y, 2, circle(0.2));
        velocity(w, a, vx, 0.);
        select_sweep(w, a, true);
        w.insert(
            a,
            Material {
                friction: 0.,
                restitution: 0.,
            },
        );
        a
    });
    let ticks = if impact {
        1
    } else {
        (8. * 60. / vx.abs()).ceil() as usize
    };
    for n in 1..=ticks {
        s.edit(|w| {
            if omit {
                step(w).map_err(src::Refusal::from)
            } else {
                f.step(w, field, src::SourceMotion::Fixed, &mut ample())
            }
        })
        .map_err(|e| format!("tick {n}: {e:?}"))?;
        let q = s.world().require::<Transform>(a).0.translation;
        let v = s.world().require::<Speed>(a).linear;
        let ok = match course {
            Course::Wall => q.x <= offset as f32 + 4. - 0.2 + DEPTH,
            Course::Ridge => {
                let t = (q.x - offset as f32 - 4.).clamp(0., 1.);
                // A body that has gone past the crest in one tick must have cleared it.
                q.y >= t * ridge + 0.2 - DEPTH || q.x < offset as f32 + 4.
            }
            _ => {
                (v[0] - vx).abs() <= 0.02
                    && v[1].abs() <= 0.02
                    && v.get(2).is_none_or(|z| z.abs() <= 0.02)
                    && (q.y - y).abs() <= DEPTH
                    && (q.x - x - vx * n as f32 / 60.).abs() <= 0.025
            }
        };
        if !ok {
            return Err(format!("tick {n} pose={q:?} speed={v:?}"));
        }
    }
    Ok(())
}
pub(super) fn successive_seams_and_lateral_hits(counts: &mut Counts) {
    for seed in [17, 103, 811, 212, 42] {
        for course in [
            Course::Solid,
            Course::Platform,
            Course::Mixed,
            Course::Field,
            Course::Fold,
            Course::Wall,
            Course::Ridge,
        ] {
            if !SPATIAL && matches!(course, Course::Field | Course::Fold | Course::Ridge) {
                continue;
            }
            counts.check(seed, &format!("{course:?}"), (), cross(course, seed, false));
            assert!(
                cross(course, seed, true).is_err(),
                "omitting {course:?} went undetected"
            );
        }
    }
}
