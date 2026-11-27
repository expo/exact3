use exact_game_core::*;
use exact_game_fx::Emit;
use exact_game_lantern_field::{sprites, start, Args, BellRing, Keeper, LanternField, Round};
use exact_game_render_core::Renderer;
use exact_gpu_device::{Command, Handle, PresentTarget, SurfaceId};

fn check(tick: u64, missing_draw: bool) -> Result<(), &'static str> {
    let mut sim = start(Args::default(), 17);
    sim.hold_confirmation();
    sim.step(tick);
    sim.input(InputEvent {
        at: Tick(tick),
        player: Player(0),
        kind: InputKind::Pressed("ring".into()),
    })
    .unwrap();
    sim.step(if tick == 0 { 1 } else { 10 });
    sim.present(&Settings::default());
    let keeper = sim.world().query::<&Keeper>().iter().next().unwrap().0;
    let look = sim
        .looks()
        .get::<Emit>(keeper)
        .cloned()
        .ok_or("bell has no burst")?;
    if look.now.since != sim.world().resource::<Round>().bell_at || look.now.layer <= 2 {
        return Err("burst does not retain its cause and layer");
    }
    let ring = sim
        .looks()
        .instances::<BellRing>()
        .next()
        .map(|(_, r)| r.clone())
        .ok_or("bell has no circle")?;
    let cp = sim.checkpoint();
    let mut restored = Sim::load::<LanternField>(&sim.save()).unwrap();
    restored.present(&Settings::default());
    if restored.looks().get::<Emit>(keeper) != Some(&look) {
        return Err("loaded burst differs");
    }
    if restored
        .looks()
        .instances::<BellRing>()
        .next()
        .map(|(_, r)| r)
        != Some(&ring)
    {
        return Err("loaded bell circle differs");
    }
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(sprites());
    let mut v = View::new(
        ViewId(0),
        Size {
            width: 640.0,
            height: 360.0,
        },
        1.0,
    );
    r.advance(&mut sim, &mut [&mut v], 0, &Settings::default());
    let mut frame = r.frame(
        &sim,
        &v,
        1.0,
        PresentTarget::Surface {
            surface: SurfaceId(0),
            texture: Handle::new(0, 1),
        },
    );
    if missing_draw {
        frame.commands.retain(
            |c| !matches!(c, Command::Draw(vertices, _) if vertices.end - vertices.start == 24 * 6),
        );
    }
    let draws = frame
        .commands
        .iter()
        .filter(
            |c| matches!(c, Command::Draw(vertices, _) if vertices.end - vertices.start == 24 * 6),
        )
        .count();
    if draws != 1 {
        return Err("bell has no counted spark draw");
    }
    sim.step(4);
    sim.restore(&cp).unwrap();
    r.advance(&mut sim, &mut [&mut v], 0, &Settings::default());
    if sim.looks().get::<Emit>(keeper) != Some(&look) {
        return Err("restored burst differs");
    }
    if sim.looks().instances::<BellRing>().next().map(|(_, r)| r) != Some(&ring) {
        return Err("restored bell circle differs");
    }
    Ok(())
}
#[test]
fn bell_sparks_come_from_saved_tick_and_survive_load_and_restore() {
    check(40, false).unwrap();
}
#[test]
fn first_tick_sparks_survive_load_and_restore() {
    check(0, false).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_missing_draw_is_refused() {
    assert_eq!(check(40, true), Err("bell has no counted spark draw"));
}
