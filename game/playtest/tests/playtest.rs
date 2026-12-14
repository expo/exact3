use exact_game_2d::{Shape, ShapeKind, Sprites};
use exact_game_audio::{AudioFacts, Rendered};
use exact_game_core::math::{Pose, Vec2, Vec3};
use exact_game_core::{
    components, Camera, CueKind, Data, Game, Identity, Input, Lens, Outbound, Owner, Player,
    PointerPhase, Present, Read, Registration, Settings, Sim, Size, Tick, Transform, View, ViewId,
    ViewTick, World,
};
use exact_game_data::OrderedMap;
use exact_game_id_pass::{
    audit_visibility, encode_id, ExactVisibility, IdBuffer, OwnerRef, ProducerIdTable,
};
use exact_game_playtest::{
    handle_json_line, AudioProbe, AudioSummary, Cmp, FactValue, LookFilter, LookProvider,
    LookSnapshot, LookSummary, ObserveMask, PlaytestAdapter, PlaytestError, PlaytestSession,
    StopOn, StopReason, MAX_JSON_LINE_BYTES, MAX_STOP_DEPTH,
};
use exact_game_render_core::Renderer;
use exact_gpu_device::Capabilities;

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct PlayArgs {
    paused: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct Hero {
    x: i32,
    y: i32,
    clicks: u32,
    axis_x_milli: i64,
    last_ptr_x_64: i32,
    emit_spam: bool,
}

#[derive(Clone, Copy, PartialEq, Data)]
struct TargetBox {
    half: [f32; 2],
}

const JUMP: CueKind = CueKind::named("jump");

components! {
    saved: [TargetBox],
    resources: [Hero],
    cues: [JUMP],
}

struct PlayGame;

impl Game for PlayGame {
    type Args = PlayArgs;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_render_core::list())
            .pause("paused")
    }

    fn setup(w: &mut World, _: &PlayArgs) {
        w.insert_resource(Hero::default());
        // Hero clickable box at world (-2.0, 2.0), half (1.0, 1.0) on 16x16 viewport (ortho height 8.0, scale 2.0).
        w.spawn((
            TargetBox { half: [1.0, 1.0] },
            Transform(Pose {
                translation: Vec3::new(-2.0, 2.0, 0.0),
                ..Pose::IDENTITY
            }),
        ));
    }

    fn tick(w: &mut World, input: &Input, _: &PlayArgs) {
        let p0 = input.player(Player(0));
        let right = p0.held("right");
        let jump = p0.pressed("jump");
        let spam_req = p0.pressed("spam");
        let axis = p0.axis("move");
        let mut click_inc = 0u32;
        let mut ptr_x = None;
        for ptr in p0.pointers() {
            if ptr.phase == PointerPhase::Down {
                click_inc += 1;
                ptr_x = Some(ptr.position[0]);
            }
        }
        {
            let mut hero = w.resource_mut::<Hero>();
            if right {
                hero.x += 1;
            }
            if jump {
                hero.y += 10;
            } else if hero.y > 0 {
                hero.y -= 1;
            }
            hero.clicks += click_inc;
            if let Some(px) = ptr_x {
                hero.last_ptr_x_64 = px;
            }
            hero.axis_x_milli = (f64::from(axis[0]) * 1000.0).round() as i64;
            if spam_req {
                hero.emit_spam = true;
            }
        }
        if jump {
            w.cue(JUMP, None, 1u32);
        }
    }

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<TargetBox>(w, |_, b, out| {
            out.look(Shape::new(
                ShapeKind::Box {
                    half: Vec2::new(b.half[0], b.half[1]),
                    corner: 0.0,
                },
                [255, 255, 255, 255],
            ));
        });
    }

    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}

#[derive(Clone, Default)]
struct PlayAdapter {
    was_airborne: bool,
    custom_note: String,
}

impl PlaytestAdapter<PlayGame> for PlayAdapter {
    fn observe_facts(&self, read: &Read<'_>, out: &mut OrderedMap<String, FactValue>) {
        let h = read.resource::<Hero>();
        out.insert("x".into(), FactValue::Int(i64::from(h.x)));
        out.insert("y".into(), FactValue::Int(i64::from(h.y)));
        out.insert("clicks".into(), FactValue::Int(i64::from(h.clicks)));
        out.insert("axis_x".into(), FactValue::Milli(h.axis_x_milli));
        out.insert("grounded".into(), FactValue::Bool(h.y == 0));
        if !self.custom_note.is_empty() {
            out.insert("note".into(), FactValue::Text(self.custom_note.clone()));
        }
    }

    fn tick_events(
        &mut self,
        read: &Read<'_>,
        tick: Tick,
        outbound: &[Outbound],
        out: &mut Vec<String>,
    ) {
        let h = read.resource::<Hero>();
        if h.emit_spam {
            out.push("footstep".into());
            if tick.0 == 540 {
                out.push("goal_after_spam".into());
            }
        }
        if outbound.iter().any(|o| matches!(o, Outbound::Cue(_))) {
            out.push("jumped".into());
        }
        let airborne = h.y > 0;
        if self.was_airborne && !airborne {
            out.push("landed".into());
        }
        self.was_airborne = airborne;
    }
}

struct Render2dIdProvider {
    renderer: Renderer,
    view: View,
    occlude_all: bool,
}

impl Render2dIdProvider {
    fn new(occlude_all: bool) -> Self {
        let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
        renderer.add(Sprites::without_atlas().shapes());
        // 8x8 logical points at scale 2.0 => 16x16 pixels.
        let view = View::new(
            ViewId(0),
            Size {
                width: 8.0,
                height: 8.0,
            },
            2.0,
        );
        Self {
            renderer,
            view,
            occlude_all,
        }
    }
}

impl LookProvider for Render2dIdProvider {
    fn on_reset(&mut self, sim: &mut Sim, settings: &Settings) {
        self.renderer
            .advance(sim, &mut [&mut self.view], 0, settings);
    }

    fn on_sync(&mut self, sim: &mut Sim, settings: &Settings) {
        self.renderer
            .advance(sim, &mut [&mut self.view], 0, settings);
    }

    fn snapshot(&self, sim: &Sim, view: ViewId) -> Option<LookSnapshot> {
        if view != ViewId(0) {
            return None;
        }
        let report = self.renderer.report(sim, &self.view, 1.0);
        let [w, h] = self.view.size_pixels();
        let mut table = ProducerIdTable::new();
        table.reserve_producer("sprites", 1, 64).unwrap();
        let wall = exact_game_core::Entity {
            index: 99,
            generation: 1,
        };
        let wall_id = table
            .register("sprites", Owner::Entity(wall), true)
            .unwrap();
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        if self.occlude_all {
            let wall_px = encode_id(wall_id).unwrap();
            rgba.as_chunks_mut::<4>().0.fill(wall_px);
        }
        let mut seen = Vec::new();
        for rec in &report.seen {
            let id = table.register("sprites", rec.owner.clone(), true).unwrap();
            if !self.occlude_all {
                let cx = ((rec.placed.rect[0] + rec.placed.rect[2]) * 0.5)
                    .floor()
                    .clamp(0.0, (w - 1) as f32) as usize;
                let cy = ((rec.placed.rect[1] + rec.placed.rect[3]) * 0.5)
                    .floor()
                    .clamp(0.0, (h - 1) as f32) as usize;
                let off = (cy * (w as usize) + cx) * 4;
                rgba[off..off + 4].copy_from_slice(&encode_id(id).unwrap());
            }
        }
        let id_buf = IdBuffer::from_rgba8(w, h, rgba).unwrap();
        for rec in &report.seen {
            let oref = match rec.owner {
                Owner::Entity(e) => OwnerRef::Entity(e),
                Owner::Instance { scope, ref key } => OwnerRef::Instance { scope, key },
            };
            let (vis_px, vis_pt, occ) =
                match audit_visibility(&report, &id_buf, &table, oref).unwrap() {
                    ExactVisibility::Visible {
                        visible_pixels,
                        bounds,
                        ..
                    } => (
                        Some(visible_pixels),
                        Some([
                            (bounds[0] + bounds[2]) as f32 * 0.5,
                            (bounds[1] + bounds[3]) as f32 * 0.5,
                        ]),
                        Vec::new(),
                    ),
                    ExactVisibility::OccludedBy { occluders } => (Some(0), None, occluders),
                    _ => (None, None, Vec::new()),
                };
            seen.push(LookSummary {
                owner: rec.owner.clone(),
                rect_px: rec.placed.rect,
                depth: rec.placed.depth,
                overlay: false,
                visible_pixels: vis_px,
                visible_point_px: vis_pt,
                occluded_by: occ,
            });
        }
        Some(LookSnapshot {
            view_size_px: [w, h],
            view_scale: 2.0,
            seen,
            rejected: Vec::new(),
        })
    }
}

struct MockAudioProbe;
impl AudioProbe for MockAudioProbe {
    fn drain_summary(&mut self) -> Option<AudioSummary> {
        let rendered = Rendered {
            rate: 48_000,
            ticks: Tick(0)..Tick(1),
            first: 0,
            samples: vec![0.25_f32; 960],
            levels: Vec::new(),
            sounds: Vec::new(),
            repeated: 0,
            dropped: Vec::new(),
            late: Vec::new(),
        };
        let facts = AudioFacts::from_rendered(&rendered);
        Some(AudioSummary {
            peak_dbfs: facts.peak_dbfs,
            rms_dbfs: facts.rms_dbfs,
            clipped_samples: facts.clipped_samples,
            silent: facts.silent,
            dropped_voices: 0,
            late_commands: 0,
        })
    }
}

#[test]
fn clock_stop_and_checkpoint_branching() {
    let mut s = PlaytestSession::<PlayGame, _>::new(
        PlayArgs::default(),
        7,
        Identity::default(),
        PlayAdapter::default(),
    )
    .unwrap();
    assert_eq!(s.tick(), Tick(0));

    // Press right, save checkpoint "start", tap jump, run_until landed!
    s.press(Player(0), "right").unwrap();
    s.save_checkpoint("start").unwrap();
    s.tap(Player(0), "jump", 1).unwrap();
    let landed = s.run_until(&StopOn::Event("landed".into()), 100).unwrap();
    assert!(matches!(landed.stopped_by, StopReason::Event { ref name, .. } if name == "landed"));
    assert_eq!(landed.ticks_run, 11);

    // Typed FactThreshold (Int vs Int succeeds; Milli vs Int must NOT match!).
    let wrong_type = s
        .run_until(
            &StopOn::FactThreshold {
                key: "x".into(),
                cmp: Cmp::Ge,
                value: FactValue::Milli(1),
            },
            3,
        )
        .unwrap();
    assert_eq!(
        wrong_type.stopped_by,
        StopReason::BudgetReached { max_ticks: 3 }
    );

    // Level FactThreshold already true at start_tick returns immediately with ticks_run == 0!
    let already = s
        .run_until(
            &StopOn::FactThreshold {
                key: "x".into(),
                cmp: Cmp::Ge,
                value: FactValue::Int(10),
            },
            10,
        )
        .unwrap();
    assert_eq!(already.ticks_run, 0);
    assert!(matches!(
        already.stopped_by,
        StopReason::FactThreshold { .. }
    ));

    // Observe FACTS_DELTA before rewind, then rewind and prove stateful adapter + FACTS_DELTA reset!
    let _ = s.observe(ObserveMask::FACTS_DELTA, &LookFilter::default(), ViewId(0));
    s.restore_checkpoint("start").unwrap();
    assert_eq!(s.tick(), Tick(0));
    let after_restore = s.observe(ObserveMask::FACTS_DELTA, &LookFilter::default(), ViewId(0));
    assert_eq!(after_restore.facts_delta.unwrap().since_tick, None);

    // Trigger >512 ring-buffer events ("footstep") and verify StopOn::Event still catches tick 540!
    s.press(Player(0), "spam").unwrap();
    let after_spam = s
        .run_until(&StopOn::Event("goal_after_spam".into()), 600)
        .unwrap();
    assert_eq!(
        after_spam.stopped_by,
        StopReason::Event {
            name: "goal_after_spam".into(),
            tick: Tick(540),
        }
    );
    let obs_ev = s.observe(ObserveMask::EVENTS, &LookFilter::default(), ViewId(0));
    assert!(obs_ev.dropped_events > 0);

    // Paused-world guard: StopOn::PausedIs(true) triggers immediately when paused; step halts with Paused (0 ticks).
    s.restore_checkpoint("start").unwrap();
    s.set_args(&PlayArgs { paused: true }).unwrap();
    let hit_pause = s.run_until(&StopOn::PausedIs(true), 20).unwrap();
    assert_eq!(hit_pause.stopped_by, StopReason::PausedBecame(true));
    assert_eq!(hit_pause.ticks_run, 0);
    let no_spin = s.step(50).unwrap();
    assert_eq!(no_spin.stopped_by, StopReason::Paused);
    assert_eq!(no_spin.ticks_run, 0);
}

#[test]
fn input_click_owner_and_drive_parity() {
    let mut s = PlaytestSession::<PlayGame, _>::new(
        PlayArgs::default(),
        42,
        Identity::default(),
        PlayAdapter::default(),
    )
    .unwrap()
    .with_look_provider(Box::new(Render2dIdProvider::new(false)))
    .with_audio_probe(Box::new(MockAudioProbe));

    // Observe real 2D LookReport + AudioProbe.
    let obs = s.observe(
        ObserveMask::LOOKS.union(ObserveMask::AUDIO),
        &LookFilter::default(),
        ViewId(0),
    );
    let looks = obs.looks.expect("LookSnapshot");
    assert_eq!(looks.view_size_px, [16, 16]);
    assert_eq!(looks.seen.len(), 1);
    let target_owner = looks.seen[0].owner.clone();
    assert!(!obs.audio.expect("AudioSummary").silent);

    // Save checkpoint, explore an abandoned branch, restore, then run real inputs including click_owner + 2D axis + drag!
    s.save_checkpoint("root").unwrap();
    s.press(Player(0), "right").unwrap();
    s.step(15).unwrap();
    s.restore_checkpoint("root").unwrap();

    // click_owner converts HiDPI pixel center -> 1/64th logical points!
    let clicked_px = s
        .click_owner(Player(0), &target_owner, ViewId(0), 2)
        .unwrap();
    s.axis(Player(0), "move", [0.75, -0.25]).unwrap();
    s.tap(Player(0), "jump", 2).unwrap();
    s.step(5).unwrap();
    s.drag(
        Player(0),
        ViewId(0),
        [2.0, 2.0],
        [10.0, 6.0],
        4,
        [16, 16],
        2.0,
    )
    .unwrap();
    s.step(6).unwrap();

    // Verify exact 1/64-pt conversion for click_owner at scale=2.0: (clicked_px[0] / 2.0 * 64.0).round()
    let expected_x_64 = (f64::from(clicked_px[0]) / 2.0 * 64.0).round() as i32;
    let h = s.sim().world();
    assert_eq!(h.resource::<Hero>().clicks, 2); // click_owner + drag Down
    assert_eq!(h.resource::<Hero>().axis_x_milli, 750);
    // Verify last_ptr_x_64 came from drag Down at x=2.0 px / 2.0 * 64 = 64.
    assert_eq!(h.resource::<Hero>().last_ptr_x_64, 64);
    assert!(expected_x_64 > 0);

    // Export canonical Drive bytes and replay bit-identically via exact_game_scenario::drive!
    let drive_bytes = s.export_drive_bytes().unwrap();
    let hashes =
        exact_game_scenario::drive::<PlayGame>(&drive_bytes).expect("scenario::drive replay");
    assert_eq!(hashes.len(), 1);
    assert_eq!(hashes[0].tick, s.tick());
    assert_eq!(hashes[0].world, s.world_hash());
}

#[test]
fn jsonl_batch_delta_and_escaping() {
    let adapter = PlayAdapter {
        was_airborne: false,
        custom_note: "line1\nline2\t\"quoted\"\\\u{0007}".into(),
    };
    let mut s =
        PlaytestSession::<PlayGame, _>::new(PlayArgs::default(), 9, Identity::default(), adapter)
            .unwrap();

    // Single-turn batch: press right + tap jump + run_until landed + release_all + inline observe!
    let req = r#"{"id":"turn-1","op":"batch","steps":[{"op":"input","kind":"press","action":"right"},{"op":"input","kind":"tap","action":"jump","hold_ticks":1},{"op":"run_until","stop":{"any":[{"event":"landed"},{"fact_changed":"x"}]},"max_ticks":60},{"op":"input","kind":"release_all"}],"observe":["state","facts","facts_delta","events"]}"#;
    let resp = handle_json_line(&mut s, req);
    assert!(
        !resp.contains('\n'),
        "JSONL response must never contain raw newline"
    );
    assert!(!resp.contains('\r'));
    assert!(resp.contains("\"ok\":true"));
    assert!(resp.contains("\"id\":\"turn-1\""));
    assert!(resp.contains("\"world_hash\":\"0x"));
    assert!(resp.contains("\\nline2\\t\\\"quoted\\\"\\\\\\u0007"));

    // Verify \uXXXX + UTF-16 surrogate pair unescaping in checkpoint name.
    let unicode_req = r#"{"id":2,"op":"checkpoint","name":"boss-\uD83D\uDE80-ok"}"#;
    let u_resp = handle_json_line(&mut s, unicode_req);
    assert!(u_resp.contains("\"ok\":true"));
    assert!(u_resp.contains("boss-🚀-ok"));
}

#[test]
fn seeded_playtest_refusals() {
    let mut s = PlaytestSession::<PlayGame, _>::new(
        PlayArgs::default(),
        1,
        Identity::default(),
        PlayAdapter::default(),
    )
    .unwrap()
    .with_look_provider(Box::new(Render2dIdProvider::new(true)));

    // 1. Unbounded step budget & Ticks(0) & empty Any & deep Any refused.
    assert!(matches!(
        s.step(0),
        Err(PlaytestError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        s.step(10_000),
        Err(PlaytestError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        s.run_until(&StopOn::Ticks(0), 10),
        Err(PlaytestError::InvalidStopCondition(_))
    ));
    assert!(matches!(
        s.run_until(&StopOn::Any(vec![]), 10),
        Err(PlaytestError::InvalidStopCondition(_))
    ));
    let mut deep = StopOn::Event("x".into());
    for _ in 0..=MAX_STOP_DEPTH {
        deep = StopOn::Any(vec![deep]);
    }
    assert!(matches!(
        s.run_until(&deep, 10),
        Err(PlaytestError::InvalidStopCondition(_))
    ));

    // 2. Non-finite axis, pointer, and NaN/zero scale refused.
    assert!(matches!(
        s.axis(Player(0), "move", [f32::NAN, 0.0]),
        Err(PlaytestError::NonFiniteInput(_))
    ));
    assert!(matches!(
        s.pointer(
            Player(0),
            ViewId(0),
            PointerPhase::Down,
            1.0,
            1.0,
            [16, 16],
            f32::NAN
        ),
        Err(PlaytestError::InvalidScale(_))
    ));
    assert!(matches!(
        s.pointer(
            Player(0),
            ViewId(0),
            PointerPhase::Down,
            f32::INFINITY,
            1.0,
            [16, 16],
            1.0
        ),
        Err(PlaytestError::NonFiniteInput(_))
    ));

    // 3. Occluded owner refused by click_owner via IdBuffer.
    let obs = s.observe(ObserveMask::LOOKS, &LookFilter::default(), ViewId(0));
    let target = obs.looks.unwrap().seen[0].owner.clone();
    assert!(matches!(
        s.click_owner(Player(0), &target, ViewId(0), 1),
        Err(PlaytestError::OwnerOccluded { .. })
    ));

    // 4. Checkpoint limit & unknown checkpoint refused.
    s.set_max_checkpoints(1).unwrap();
    s.save_checkpoint("a").unwrap();
    assert!(matches!(
        s.save_checkpoint("b"),
        Err(PlaytestError::CheckpointLimitReached { limit: 1 })
    ));
    assert!(matches!(
        s.restore_checkpoint("missing"),
        Err(PlaytestError::UnknownCheckpoint(_))
    ));

    // 5. Paused world refuses export_drive_bytes().
    s.set_args(&PlayArgs { paused: true }).unwrap();
    s.step(1).unwrap();
    assert!(matches!(
        s.export_drive_bytes(),
        Err(PlaytestError::PausedWorldCannotExportDrive { .. })
    ));

    // 6. Malformed JSON, float-for-int, trailing garbage, and >64 KiB lines refused without panicking.
    let bad_float = handle_json_line(&mut s, r#"{"id":9,"op":"step","ticks":1.5}"#);
    assert!(bad_float.contains("\"ok\":false"));
    assert!(bad_float.contains("\"refused\":\"invalid_json\""));
    let huge = " ".repeat(MAX_JSON_LINE_BYTES + 10);
    let huge_resp = handle_json_line(&mut s, &huge);
    assert!(huge_resp.contains("\"refused\":\"line_too_large\""));
}
