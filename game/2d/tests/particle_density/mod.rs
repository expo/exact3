//! Full producer state, exposed by the same readback vertex entry.
use super::*;
use exact_gpu_device::{ByteRange, Handle, PresentTarget};

#[derive(Clone, Copy, Data)]
struct Amount {
    density: f32,
    extent: f32,
}
components! { saved: [Amount], }
struct Stream;
impl Game for Stream {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list()).list(exact_game_fx::list())
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn((
            Amount {
                density: 1.0,
                extent: 1.0,
            },
            Transform(Pose::IDENTITY),
        ));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Amount>(w, |_, a, out| {
            out.look(
                Emit::stream(Id(0))
                    .seed(9871)
                    .density(a.density)
                    .extent(a.extent),
            );
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}
type Case = (Frame, Frame, Vec<[u32; 12]>, f32);

pub(super) fn frames(seed: u8) -> Vec<Case> {
    [false, true]
        .into_iter()
        .flat_map(|abrupt| sequence(seed, abrupt))
        .collect()
}

fn sequence(seed: u8, abrupt: bool) -> Vec<Case> {
    let rows = [Named::new(
        "stream",
        Effect::rate(60.0)
            .life(12)
            .sphere(1.0)
            .speed(0.5, 2.0)
            .size(0.5, 0.25)
            .definition(),
    )];
    let table = Table::build(&rows, 60, 1).unwrap();
    let e = table.effect(Id(0)).unwrap();
    let mut ring = table.ring(Id(0)).unwrap();
    let mut r = new_renderer(Sprites::without_atlas().particles(&rows), 1);
    let mut s = Sim::new::<Stream>((), 1, Identity::default()).unwrap();
    s.hold_confirmation();
    let mut v = view(WIDTH, e.slots, 1.0);
    let owner = Owner::Entity(s.world().query::<&Amount>().iter().next().unwrap().0);
    let mut cases = Vec::new();
    let mut checkpoint = None;
    for step in 0..=22 {
        let tick = if step > 18 { step - 12 } else { step };
        if step == 19 {
            s.restore(checkpoint.as_ref().unwrap()).unwrap();
            ring.restore(Some(Tick(7)));
        }
        let density = if abrupt {
            if tick < 6 {
                1.0
            } else {
                0.0
            }
        } else {
            1.0 - tick.min(12) as f32 / 16.0
        };
        let extent = if tick >= 6 { 2.0 } else { 1.0 };
        s.edit(|w| {
            w.query::<&mut Amount>()
                .for_each(|mut a| *a = Amount { density, extent })
        });
        r.advance(
            &mut s,
            &mut [&mut v],
            u64::from(step != 0 && step != 19),
            &Settings::default(),
        );
        if tick == 7 && checkpoint.is_none() {
            checkpoint = Some(s.checkpoint());
        }
        ring.sample(
            Tick(tick),
            Tick(tick),
            Pose::IDENTITY,
            (density * 65536.0) as u32,
            false,
        );
        let look = Emit::stream(Id(0))
            .seed(9871)
            .density(density)
            .extent(extent);
        let at = Particles {
            effect: e,
            look: &look.now,
            owner: &owner,
            pose: Pose::IDENTITY,
            ring: Some(&ring),
            dimensions: 2,
        };
        for phase in [0.0, 0.5, 1.0] {
            let displayed = if phase == 1.0 || tick == 0 {
                tick
            } else {
                tick - 1
            };
            let fraction = if tick == 0 || phase == 1.0 {
                0
            } else {
                (phase * 256.0) as u8
            };
            let want: Vec<_> = (0..e.slots)
                .map(|slot| {
                    expected(
                        at.at(
                            slot,
                            Time {
                                tick: Tick(displayed),
                                phase: fraction,
                            },
                        )
                        .unwrap(),
                    )
                })
                .collect();
            if abrupt && phase == 1.0 && tick >= 7 {
                assert_eq!(
                    want.iter().filter(|p| p[0] != 0).count(),
                    (18u64.saturating_sub(tick + 1)).min(6) as usize
                );
            }
            // A fresh device receives the producer's complete retained state at each tick.
            r.rebuild(1);
            let mut frame = r.frame(
                &s,
                &v,
                phase,
                PresentTarget::SharedTexture(Handle::new(0, 1)),
            );
            for command in &mut frame.commands {
                match command {
                    Command::CreateShaderModule(_, bytes, _) => {
                        let original = std::str::from_utf8(
                            &frame.bytes
                                [bytes.offset as usize..(bytes.offset + bytes.length) as usize],
                        )
                        .unwrap();
                        if let Some(start) = original.find("struct Payload2d") {
                            let body = source(seed)
                                .replace("fn particle_vertex", "fn ordinary_particle_vertex")
                                .replace("fn particle_fragment", "fn ordinary_particle_fragment")
                                .replace("fn dump_vertex", "fn particle_vertex")
                                .replace("fn dump_fragment", "fn particle_fragment");
                            let text = format!("{}{body}", &original[..start]);
                            *bytes = ByteRange {
                                offset: frame.bytes.len() as u32,
                                length: text.len() as u32,
                            };
                            frame.bytes.extend(text.bytes());
                        }
                    }
                    Command::CreateRenderPipeline(_, desc) => {
                        for target in &mut desc.targets {
                            target.blend = None;
                        }
                    }
                    _ => {}
                }
            }
            frame.commands.pop();
            frame.commands.push(Command::ReadTexture {
                texture: Handle::new(0, 1),
                into: 1,
            });
            let reach = e.reach(extent).into_iter().fold(0.0f32, f32::max);
            cases.push((make_target(0, 1, [WIDTH, e.slots]), frame, want, reach));
        }
    }
    cases
}
