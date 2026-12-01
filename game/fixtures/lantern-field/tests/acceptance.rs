use exact_game_core::{data, InputEvent, InputKind, Player, Tick, Transform};
#[cfg(debug_assertions)]
use exact_game_core::{Settings, Size, View, ViewId};
use exact_game_input::{ConnectionId, Device, Hub, RawEvent};
#[cfg(debug_assertions)]
use exact_game_lantern_field::sprites;
#[cfg(debug_assertions)]
use exact_game_lantern_field::Round;
use exact_game_lantern_field::{
    bindings, scenarios, scenarios_seeded, start, Args, Keeper, LanternField, Seeded,
};
use exact_game_scenario::Status;
use exact_game_web::Session;
#[cfg(debug_assertions)]
use exact_gpu_device::{encode, Handle, PresentTarget, SurfaceId};

#[test]
fn acceptance_scenarios_pass_and_each_seed_is_refused() {
    let scenarios = scenarios();
    assert_eq!(scenarios.len(), 6, "the six required drives must exist");
    for scenario in &scenarios {
        scenario.run::<LanternField>().assert();
    }

    let seeds = [
        Seeded::LanternNeverBurns,
        Seeded::KeeperCannotRelight,
        Seeded::MothIgnoresBell,
        Seeded::SaveDiverges,
        Seeded::ReplayDiverges,
        Seeded::ChanceOutsideWorld,
    ];
    for (index, seed) in seeds.into_iter().enumerate() {
        let report = scenarios_seeded(seed).remove(index).run::<LanternField>();
        assert!(
            report
                .lines
                .iter()
                .any(|line| matches!(line.status, Status::Failed | Status::Refused)),
            "seed {seed:?} was not refused: {:#?}",
            report.lines
        );
    }
}

#[test]
fn physical_wasd_axes_move_the_keeper_in_their_named_directions() {
    for (code, axis) in [
        ("KeyW", [0.0, 1.0]),
        ("KeyA", [-1.0, 0.0]),
        ("KeyS", [0.0, -1.0]),
        ("KeyD", [1.0, 0.0]),
    ] {
        let mut hub = Hub::new(bindings());
        let keyboard = ConnectionId(1);
        hub.join(keyboard, Device::keyboard("test"), Some(Player(0)), Tick(0))
            .unwrap();
        let [event] = hub
            .raw(
                keyboard,
                RawEvent::Key {
                    code: code.into(),
                    down: true,
                },
                Tick(0),
            )
            .try_into()
            .unwrap();
        assert_eq!(event.kind, InputKind::Axis("move".into(), axis));
        let mut sim = start(Args::default(), 64);
        sim.input(event).unwrap();
        sim.step(1);
        let world = sim.world();
        let keeper = world.query::<&Keeper>().iter().next().unwrap().0;
        let point = world.require::<Transform>(keeper).0.translation;
        assert!(
            point.x * axis[0] + point.y * axis[1] > 0.0,
            "{code} moved to {point:?}"
        );
    }
}

#[test]
fn pause_stops_ticks_and_wall_stops_the_keeper() {
    let mut sim = start(Args::default(), 64);
    sim.set_args(Args {
        paused: true,
        ..Args::default()
    });
    sim.step(60);
    assert_eq!(sim.tick(), Tick(0));
    sim.set_args(Args::default());
    sim.input(InputEvent {
        at: Tick(0),
        player: Player(0),
        kind: InputKind::Pressed("right".into()),
    })
    .unwrap();
    sim.step(600);
    let world = sim.world();
    let keeper = world.query::<&Keeper>().iter().next().unwrap().0;
    assert!(world.require::<Transform>(keeper).0.translation.x < 18.0);
}

#[test]
fn web_boundary_reports_the_world_after_ten_seconds() {
    let mut session = Session::new(1, 1);
    session.bytes = data::encode(&Args::default());
    session.bytes.extend(55u64.to_le_bytes());
    assert_eq!(session.make::<LanternField>(), 0, "{}", session.message);
    assert_eq!(
        session.attach(0, 640.0, 360.0, 1.0),
        0,
        "{}",
        session.message
    );
    assert_eq!(session.advance(600), 0, "{}", session.message);
    assert_eq!(session.report(0, 1.0), 0, "{}", session.message);
    let picture = String::from_utf8(session.output.clone()).unwrap();
    assert!(picture.contains("\"tick\":600"), "{picture}");
    assert_eq!(session.state(), 0, "{}", session.message);
    let world = String::from_utf8(session.output.clone()).unwrap();
    assert!(world.contains("\"tick\":600"), "{world}");
}

#[cfg(debug_assertions)]
#[test]
fn tick_cost_is_bounded_at_two_field_sizes() {
    // Bound fixed before the run: six steering calls per moth and no more than
    // 64 spatial candidates per moth, at normal and eightfold field width.
    for field_scale in [1, 8] {
        let mut sim = start(
            Args {
                moths: 400,
                field_scale,
                ..Args::default()
            },
            12,
        );
        sim.step(1);
        let before = sim.edit(|world| exact_game_spatial::of(world).work());
        sim.step(1);
        let (round, after) = sim.edit(|world| {
            let view = exact_game_spatial::of(world);
            (*view.reader().resource::<Round>(), view.work())
        });
        let visited_cells = after.cells - before.cells;
        assert!(
            cost_holds(&round, visited_cells),
            "{round:?}, {before:?} -> {after:?}"
        );

        sim.edit(|world| {
            exact_game_spatial::inject(world, exact_game_spatial::Seed::RepeatQueryWork)
        });
        let seeded_before = sim.edit(|world| exact_game_spatial::of(world).work());
        sim.step(1);
        let seeded_after = sim.edit(|world| exact_game_spatial::of(world).work());
        assert!(
            !cost_holds(&round, seeded_after.cells - seeded_before.cells),
            "the retained excess index walk must be refused"
        );
    }
}

#[cfg(debug_assertions)]
fn cost_holds(round: &Round, visited_cells: u64) -> bool {
    round.steering_calls == 2_400 && visited_cells <= 25_600
}

#[cfg(debug_assertions)]
fn camera_pictures(boundary: u8, drop_earlier: bool) -> Vec<u64> {
    let args = Args {
        moths: 200,
        ..Args::default()
    };
    let mut sim = start(args, 17);
    sim.hold_confirmation();
    sim.input(InputEvent {
        at: Tick(0),
        player: Player(0),
        kind: InputKind::Pressed("right".into()),
    })
    .unwrap();
    let mut view = View::new(
        ViewId(1),
        Size {
            width: 640.,
            height: 360.,
        },
        1.,
    );
    let mut renderer = exact_game_render_core::Renderer::new(Default::default(), 0, 1);
    renderer.add(sprites());
    renderer.advance(&mut sim, &mut [&mut view], 5, &Settings::default());
    if boundary == 1 {
        let kept = view.keep();
        let previous = sim;
        sim = exact_game_core::Sim::load::<LanternField>(&previous.save()).unwrap();
        sim.hold_confirmation();
        view = View::new(
            ViewId(1),
            Size {
                width: 640.,
                height: 360.,
            },
            1.,
        );
        if !drop_earlier {
            let kept = kept.transfer(&previous, &sim).unwrap();
            view.put_back(&sim, kept).unwrap();
        }
        renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    } else if boundary == 2 {
        renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    } else if boundary == 3 {
        let checkpoint = sim.checkpoint();
        let kept = view.keep();
        renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        sim.restore(&checkpoint).unwrap();
        if !drop_earlier {
            view.put_back(&sim, kept).unwrap();
        }
        renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    }
    let mut pictures = Vec::new();
    for offset in 0..4 {
        for phase in [0.25, 0.5, 1.0] {
            let mut sample = exact_game_core::Sim::load::<LanternField>(&sim.save()).unwrap();
            let kept = view.keep().transfer(&sim, &sample).unwrap();
            let mut sample_view = View::new(
                ViewId(1),
                Size {
                    width: 640.,
                    height: 360.,
                },
                1.,
            );
            sample_view.put_back(&sample, kept).unwrap();
            let mut picture = exact_game_render_core::Renderer::new(Default::default(), 0, 1);
            picture.add(sprites());
            picture.advance(
                &mut sample,
                &mut [&mut sample_view],
                0,
                &Settings::default(),
            );
            let frame = picture.frame(
                &sample,
                &sample_view,
                phase,
                PresentTarget::Surface {
                    surface: SurfaceId(0),
                    texture: Handle::new(0, 1),
                },
            );
            pictures.push(
                encode(&frame)
                    .into_iter()
                    .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
                        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
                    }),
            );
        }
        if offset != 3 {
            renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        }
    }
    pictures
}

#[cfg(debug_assertions)]
#[test]
fn rollback_and_load_keep_the_follow_rigs_picture() {
    for (boundary, uninterrupted) in [(1, 0), (3, 2)] {
        let expected = camera_pictures(uninterrupted, false);
        assert_eq!(camera_pictures(boundary, false), expected);
        assert_ne!(camera_pictures(boundary, true), expected);
    }
}

#[test]
fn portable_drive_keeps_a_hash_with_the_unsigned_bit_set() {
    let mut drive = scenarios().remove(5).drive().unwrap();
    drive.seed = 12;
    let hashes = exact_game_scenario::drive::<LanternField>(&drive.encode()).unwrap();
    assert_eq!(hashes[0].world, 10_101_726_556_878_016_546);
    assert_eq!(hashes[0].emitted, 1_659_859_561_393_241_920);
    assert_eq!(hashes[0].world >> 63, 1);
}

/// The first tick at which `inspect` writes other text than the page's inspection
/// was written with `format!`: the text recorded at db2978b00, before it was
/// joined from parts.
fn first_inspection_difference(inspect: fn(&exact_game_core::Sim) -> String) -> Option<u64> {
    let pinned = [
        (
            0,
            r#"{"tick":0,"score":0,"left":10800,"moths":240,"dark":0,"lanterns":5}"#,
        ),
        (
            700,
            r#"{"tick":700,"score":58,"left":10100,"moths":240,"dark":0,"lanterns":5}"#,
        ),
    ];
    let mut sim = start(Args::default(), 7);
    let found = pinned.into_iter().find(|(tick, text)| {
        sim.step(tick - sim.tick().0);
        inspect(&sim) != *text
    });
    found.map(|(tick, _)| tick)
}

#[test]
fn the_page_inspection_is_the_json_it_has_always_been() {
    use exact_game_web::WebGame;
    assert_eq!(first_inspection_difference(LanternField::inspect), None);
}

#[test]
fn seeded_inspection_with_a_space_after_a_colon_is_refused() {
    use exact_game_web::WebGame;
    let spaced = |sim: &_| LanternField::inspect(sim).replacen(':', ": ", 1);
    assert_eq!(first_inspection_difference(spaced), Some(0));
}
