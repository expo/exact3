//! Positional commands derived from an admitted world pose.

use super::*;

struct Situated;
impl Game for Situated {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_audio::list())
            .list(common::list())
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Ears>(w, |_, _, out| {
            out.look(Listener);
            out.look(Voice::new(DRONE));
        });
    }
}

fn audio_pose(rotation: Quat, child: bool, raw: bool) -> ([u32; 7], [u32; 3], u64) {
    let mut sim = Sim::new::<Situated>((), 1, Identity::default()).unwrap();
    #[cfg(debug_assertions)]
    if raw {
        sim.inject_hier(HierFault::CopyAsGiven);
    }
    let _ = raw;
    let e = sim.edit(|w| {
        let p = w.spawn(Transform(Pose::IDENTITY));
        let e = w.spawn((
            Ears { on: true },
            Transform(Pose {
                translation: Vec3::new(-0.0, 1.0, 2.0),
                rotation,
                ..Pose::IDENTITY
            }),
        ));
        if child {
            w.set_parent(e, Some(p)).unwrap();
        }
        e
    });
    sim.present(&Settings::default());
    let commands = Commands::from_looks(sim.looks(), 0, &sim.world());
    let mut listener = None;
    let mut voice = None;
    for c in commands {
        match c.kind {
            AudioKind::Listener {
                position: p,
                rotation: q,
            } => listener = Some([p.x, p.y, p.z, q.x, q.y, q.z, q.w].map(f32::to_bits)),
            AudioKind::Start { voice: v, .. } => {
                voice = v.place.map(|p| [p.x, p.y, p.z].map(f32::to_bits))
            }
            _ => {}
        }
    }
    sim.edit(|w| w.set_parent(e, None).unwrap());
    (listener.unwrap(), voice.unwrap(), sim.hash())
}

#[test]
fn listener_and_voice_commands_use_the_admitted_world_frame() {
    for q in [
        Quat::default(),
        Quat {
            y: 1.0,
            w: 1.75,
            ..Quat::default()
        },
        Quat::IDENTITY,
    ] {
        assert_eq!(audio_pose(q, false, false), audio_pose(q, true, false));
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_raw_audio_changes_both_listener_and_voice_bits() {
    let q = Quat::default();
    let (listener, voice, _) = audio_pose(q, false, true);
    let (other, place, _) = audio_pose(q, true, false);
    assert_ne!(listener, other);
    assert_ne!(voice, place);
}
