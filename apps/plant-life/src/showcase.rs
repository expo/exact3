//! End-to-end showcase wiring exact3's landed engine primitives into live,
//! recordable Plant Life & Cairn artifacts (LLP 1183.015–1183.021):
//!
//! 1. Playable PNG moments (`exAc` chunk) save + unfreeze hash verification.
//! 2. Multi-core `Foresight` parallel rollouts on 3D Cairn physics + retroactive
//!    tuning diff + butterfly divergence map.
//! 3. Modal impact audio (`Terracotta`, `Stone`, `Wood`, `Metal`, `Glass`) rendered
//!    forward and backward (`PcmReverseRing`) into playable WAVs + pre-clamp
//!    `AudioFacts` audit + retained-pose `HitstopPoseTracker`.
//! 4. Self-contained `CarryEnvelope` + `ScrubWindow` rewind landing.
//! 5. World-anchored 3D callout projection (`AnchorTable`) with zero Contract
//!    layout commits during camera motion + `HudMatrixAudit` & `check_surface_keys`.
//! 6. Incremental dirty-page `AutosaveTracker` over crash-safe `DirectoryStore`
//!    with close/reopen recovery and `Sim::copy_audit()`.

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use exact_game_audio::{
    synthesize_modal_impact, Audio, AudioCommand, AudioFacts, AudioKind, Batch, BusId, Gain,
    MaterialProfile, Mixer, ModalImpact, PcmReverseRing, Pitch, Play, Rendered, SoundId, Source,
    PLAY,
};
use exact_game_cairn::{Args as CairnArgs, CairnGame, Piece};
use exact_game_core::{
    assemble_autosave, data, AutosaveTracker, CueKey, Identity, Inbound, InputEvent, InputKind,
    Player, Sim, Tick, WorldPose,
};
use exact_game_durable::{Refusal as DurableRefusal, Store as DurableStore};
use exact_game_foresight::{
    butterfly_divergence, decode_playable_png, encode_playable_png, retroactive_rerun,
    rollout_branches, rollout_branches_parallel, BranchInput, CarryEnvelope, ForesightBudget,
    HitstopPoseTracker, PlayableMoment, ScrubWindow,
};
use exact_game_math::{Pose, Quat, Vec3};
use exact_game_plant_life::contract_hud::{hud_json_from_sim, ContractWindowed, SAY};
use exact_game_plant_life::{Args as PlantArgs, IDENTITY as PLANT_ID, SEED as PLANT_SEED};
use exact_game_ui::{
    audit_contract_matrix, check_surface_keys, AnchorTable, ContractSession, MonospaceMeasurer,
    STANDARD_VIEWPORTS,
};

/// Atomic directory-backed durable store for showcase autosaves (`exact_game_durable::Store`).
struct LocalDirStore {
    root: PathBuf,
}

impl LocalDirStore {
    fn open(root: &Path) -> Result<Self, String> {
        fs::create_dir_all(root).map_err(|e| format!("create autosave dir failed: {e}"))?;
        Ok(Self {
            root: root.to_path_buf(),
        })
    }

    fn path_for(&self, name: &str) -> Result<PathBuf, DurableRefusal> {
        exact_game_durable::valid_name(name)?;
        Ok(self.root.join(name))
    }
}

impl DurableStore for LocalDirStore {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, DurableRefusal> {
        let path = self.path_for(name)?;
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(DurableRefusal::Unavailable),
        }
    }

    fn put(&mut self, name: &str, bytes: &[u8]) -> Result<(), DurableRefusal> {
        let path = self.path_for(name)?;
        let tmp = self.root.join(format!("{name}.tmp"));
        fs::write(&tmp, bytes).map_err(|_| DurableRefusal::Unavailable)?;
        fs::rename(&tmp, &path).map_err(|_| DurableRefusal::Unavailable)?;
        Ok(())
    }

    fn drop(&mut self, name: &str) -> Result<(), DurableRefusal> {
        let path = self.path_for(name)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(DurableRefusal::Unavailable),
        }
    }

    fn names(&self) -> Result<Vec<String>, DurableRefusal> {
        let entries = fs::read_dir(&self.root).map_err(|_| DurableRefusal::Unavailable)?;
        let mut out = Vec::new();
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if !name.ends_with(".tmp") && exact_game_durable::valid_name(name).is_ok() {
                    out.push(name.to_string());
                }
            }
        }
        out.sort();
        Ok(out)
    }
}

/// Summary returned by [`run_demo_reel`].
#[derive(Clone, Debug)]
pub struct DemoReelReport {
    pub moment_png_bytes: usize,
    pub moment_hash_matched: bool,
    pub foresight_branches: usize,
    pub foresight_parallel_matched: bool,
    pub retroactive_diverged_at: Option<u64>,
    pub butterfly_entities_diverged: usize,
    pub forward_wav_bytes: usize,
    pub reverse_wav_bytes: usize,
    pub audio_peak: f32,
    pub audio_clipped: bool,
    pub hitstop_frames_frozen: usize,
    pub carry_rewind_hash_matched: bool,
    pub anchor_camera_frames: usize,
    pub anchor_contract_commits: usize,
    pub hud_missing_keys: usize,
    pub hud_issues: usize,
    pub autosave_commits: usize,
    pub autosave_exact_parity: bool,
    pub copy_audit_columns: usize,
}

fn send_plant_say(sim: &mut Sim, cmd: &str) -> Result<(), String> {
    sim.input(InputEvent {
        at: sim.tick(),
        player: Player(0),
        kind: InputKind::Message(Inbound {
            topic: SAY.into(),
            payload: data::encode(&cmd.to_string()),
        }),
    })
    .map_err(|e| format!("plant command refused: {e}"))
}

/// Renders a crisp synthetic 320×180 garden preview RGBA buffer for a playable PNG moment.
fn render_garden_card(width: u32, height: u32, tick: u64) -> Vec<u8> {
    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height {
        let v = y as f32 / height.max(1) as f32;
        for x in 0..width {
            let u = x as f32 / width.max(1) as f32;
            let idx = ((y * width + x) as usize) * 4;
            let (r, g, b) = if v < 0.42 {
                // Warm golden-hour sky gradient.
                let t = v / 0.42;
                (
                    (118.0 + 110.0 * t) as u8,
                    (178.0 + 48.0 * t) as u8,
                    (226.0 - 40.0 * t) as u8,
                )
            } else {
                // Sunlit garden plots with subtle checkerboard rows.
                let cell = (((u * 8.0) as u32 + (v * 6.0) as u32 + (tick as u32 % 2)) & 1) == 0;
                if cell {
                    (86, 138, 72)
                } else {
                    (74, 122, 62)
                }
            };
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = 255;
        }
    }
    rgba
}

/// Writes an interleaved stereo f32 PCM stream as a standard 16-bit signed PCM WAV file.
fn encode_stereo_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample / 8);
    let block_align = channels * (bits_per_sample / 8);
    let data_bytes = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let q = (clamped * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    out
}

/// Saves a live Plant Life playable PNG moment (`exAc` chunk) to `out_png`.
pub fn save_plant_life_moment(out_png: &Path) -> Result<(Tick, u64, usize), String> {
    let mut sim = Sim::new::<ContractWindowed>(PlantArgs::default(), PLANT_SEED, PLANT_ID)
        .map_err(|e| format!("plant-life boot failed: {e:?}"))?;
    sim.step(1);
    send_plant_say(&mut sim, "buy 0")?;
    sim.step(2);
    send_plant_say(&mut sim, "act")?;
    sim.step(5);

    let moment = PlayableMoment {
        identity: PLANT_ID,
        tick: sim.tick(),
        save_bytes: sim.save(),
    };
    let rgba = render_garden_card(320, 180, sim.tick().0);
    let png = encode_playable_png(320, 180, &rgba, &moment)
        .map_err(|e| format!("playable png encode failed: {e:?}"))?;
    if let Some(parent) = out_png.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
        }
    }
    fs::write(out_png, &png).map_err(|e| format!("write png failed: {e}"))?;
    Ok((sim.tick(), sim.hash(), png.len()))
}

/// Loads and verifies a Plant Life playable PNG moment from `in_png`.
pub fn load_plant_life_moment(in_png: &Path) -> Result<(Tick, u64, String), String> {
    let bytes = fs::read(in_png).map_err(|e| format!("read png failed: {e}"))?;
    let moment = decode_playable_png(&bytes, Some(PLANT_ID))
        .map_err(|e| format!("playable png decode refused: {e:?}"))?;
    let sim = Sim::load::<ContractWindowed>(&moment.save_bytes)
        .map_err(|e| format!("sim load failed: {e}"))?;
    let json = hud_json_from_sim(&sim, "Loaded playable PNG moment");
    Ok((sim.tick(), sim.hash(), json))
}

/// Audits `contract_source` against live Plant Life surface keys and standard viewports.
pub fn check_plant_life_hud(contract_source: &str) -> Result<(usize, usize), String> {
    let mut sim = Sim::new::<ContractWindowed>(PlantArgs::default(), PLANT_SEED, PLANT_ID)
        .map_err(|e| format!("plant-life boot failed: {e:?}"))?;
    sim.step(1);
    let json = hud_json_from_sim(&sim, "Ready");
    let keys = check_surface_keys(contract_source, "world", &json)?;
    let mut ui = ContractSession::boot(
        "world",
        contract_source,
        Box::new(MonospaceMeasurer::default()),
        [1280.0, 720.0],
    )?;
    let matrix = audit_contract_matrix(
        &mut ui,
        &json,
        STANDARD_VIEWPORTS,
        false,
        true,
        |text, size, _| (text.chars().count() as f32) * size * 0.6,
    )?;
    Ok((keys.missing_in_json.len(), matrix.issues.len()))
}

/// Executes the complete end-to-end showcase across Plant Life and Cairn, writing
/// tangible playable PNG, forward/reverse modal WAVs, disk autosaves, and a JSON
/// report into `out_dir`.
pub fn run_demo_reel(contract_source: &str, out_dir: &Path) -> Result<DemoReelReport, String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("create demo dir failed: {e}"))?;

    // 1. Playable PNG Moment (LLP 1183.016 D1) on Plant Life.
    let moment_path = out_dir.join("plant-life-moment.png");
    let (saved_tick, saved_hash, moment_png_bytes) = save_plant_life_moment(&moment_path)?;
    let (loaded_tick, loaded_hash, _) = load_plant_life_moment(&moment_path)?;
    let moment_hash_matched = saved_tick == loaded_tick && saved_hash == loaded_hash;
    if !moment_hash_matched {
        return Err("playable PNG moment round-trip hash mismatch".into());
    }

    // 2. Multi-Core Foresight + Retroactive Tuning + Butterfly Divergence (LLP 1183.016 D2 + 1183.018 F3) on Cairn.
    let cairn_id = Identity {
        logic: 0xCA18_DE00,
        content: 1,
    };
    let mut cairn = Sim::new::<CairnGame>(CairnArgs::default(), 11, cairn_id)
        .map_err(|e| format!("cairn boot failed: {e:?}"))?;
    cairn.step(2);
    let base_tick = cairn.tick().0;
    let press_at = |offset: u32, action: &str| BranchInput {
        offset_tick: offset,
        event: InputEvent {
            player: Player(0),
            at: Tick(base_tick + u64::from(offset)),
            kind: InputKind::Pressed(action.into()),
        },
    };
    let candidates: Vec<Vec<BranchInput>> = (0..4u32)
        .map(|i| {
            let mut v = Vec::new();
            for step in 0..i {
                v.push(press_at(step, if i % 2 == 0 { "right" } else { "left" }));
            }
            v.push(press_at(i, "throw"));
            v
        })
        .collect();
    let sample_ball = |r: &exact_game_core::Read<'_>| {
        r.query::<(&Piece, &WorldPose)>()
            .iter()
            .find(|(_, (p, _))| matches!(p, Piece::Ball(_)))
            .map(|(_, (_, pose))| pose.0.translation)
    };
    let budget = ForesightBudget {
        branches: 4,
        horizon_ticks: 24,
        ..ForesightBudget::default()
    };
    let serial = rollout_branches(&mut cairn, &candidates, budget, sample_ball)?;
    let snapshot = cairn.freeze();
    let parallel =
        rollout_branches_parallel::<CairnGame>(&snapshot, &candidates, budget, 2, &sample_ball)?;
    let foresight_parallel_matched = serial.branches.len() == parallel.branches.len()
        && serial
            .branches
            .iter()
            .zip(&parallel.branches)
            .all(|(a, b)| a.end_hash == b.end_hash && a.samples == b.samples);

    let ancestor = cairn.checkpoint();
    let retro = retroactive_rerun(
        &ancestor,
        &candidates[1],
        20,
        |w| {
            w.resource_mut::<exact_game_cairn::Cairn>().yaw += 0.18;
        },
        sample_ball,
    )?;
    let butterfly = butterfly_divergence(
        &ancestor,
        20,
        |sim| {
            sim.edit(|w| {
                for (_, (piece, mut pose)) in w
                    .query::<(&Piece, &mut exact_game_core::Transform)>()
                    .iter()
                {
                    if matches!(piece, Piece::Stone(0)) {
                        pose.0.translation.x += 0.35;
                    }
                }
            });
        },
        |r| {
            r.query::<&WorldPose>()
                .iter()
                .map(|(e, p)| (e, p.0.translation))
                .collect()
        },
    );

    // 3. Modal Impact Audio + PcmReverseRing + HitstopPoseTracker (LLP 1183.016 D3 + 1183.015 A3).
    let materials = [
        ("terracotta", MaterialProfile::Terracotta, 1.0_f32),
        ("terracotta_half", MaterialProfile::Terracotta, 0.5_f32),
        ("stone", MaterialProfile::Stone, 1.0_f32),
        ("wood", MaterialProfile::Wood, 0.85_f32),
        ("metal", MaterialProfile::Metal, 1.0_f32),
        ("glass", MaterialProfile::Glass, 0.7_f32),
    ];
    let mut audio_bank = Audio::new();
    for &(name, mat, scale) in &materials {
        let clip = synthesize_modal_impact(ModalImpact::new(mat, scale, 0.85));
        audio_bank = audio_bank.sound(name, Source::Samples(clip));
    }
    let mut mixer = Mixer::new(48_000, &audio_bank);
    let mut commands = vec![AudioCommand::at(Tick(0), AudioKind::History)];
    for (idx, &(name, _, _)) in materials.iter().enumerate() {
        let at = Tick((idx as u64) * 10);
        commands.push(AudioCommand::at(
            at,
            AudioKind::Play {
                key: CueKey {
                    tick: at,
                    kind: PLAY.id,
                    source: None,
                    n: idx as u32,
                },
                play: Play {
                    sound: SoundId::named(name),
                    bus: BusId::MASTER,
                    gain: Gain::new(0.8),
                    pitch: Pitch::UNITY,
                    place: None,
                },
            },
        ));
    }
    mixer
        .push(&Batch {
            history: 1,
            first: 0,
            hz: 60,
            rate: 48_000,
            commands,
        })
        .map_err(|e| format!("mixer push failed: {e:?}"))?;
    let mut rendered = Rendered::default();
    mixer
        .render(Tick(0)..Tick(75), 60, &mut rendered)
        .map_err(|e| format!("mixer render failed: {e:?}"))?;
    let facts = AudioFacts::from_rendered(&rendered);
    let forward_wav = encode_stereo_wav(&rendered.samples, 48_000);
    fs::write(out_dir.join("cairn-impacts.wav"), &forward_wav)
        .map_err(|e| format!("write forward wav failed: {e}"))?;

    let frames = rendered.samples.len() / 2;
    let mut ring = PcmReverseRing::new(frames.max(1));
    ring.push_interleaved(&rendered.samples);
    let reversed = ring.read_reversed(0, frames);
    let reverse_wav = encode_stereo_wav(&reversed, 48_000);
    fs::write(out_dir.join("cairn-reverse.wav"), &reverse_wav)
        .map_err(|e| format!("write reverse wav failed: {e}"))?;

    let mut hitstop = HitstopPoseTracker::new();
    let frozen_pose = Pose {
        translation: Vec3::new(1.0, 2.0, 3.0),
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };
    hitstop.trigger(frozen_pose, 4, 0.02, 0.35);
    let mut hitstop_frames_frozen = 0usize;
    for step in 0..6u32 {
        let live = Pose {
            translation: Vec3::new(10.0 + step as f32, 0.0, 0.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        };
        let (shown, gain) = hitstop.sample_frame(live);
        if (shown.translation.x - frozen_pose.translation.x).abs() < 0.05 && gain < 1.0 {
            hitstop_frames_frozen += 1;
        }
    }

    // 4. CarryEnvelope + ScrubWindow rewind landing (LLP 1183.016 D5).
    let mut scrub = ScrubWindow::new(8);
    let mut scrub_sim = Sim::new::<ContractWindowed>(PlantArgs::default(), PLANT_SEED, PLANT_ID)
        .map_err(|e| format!("scrub sim boot failed: {e:?}"))?;
    scrub_sim.step(1);
    scrub.capture(&mut scrub_sim);
    let rewind_tick = scrub_sim.tick();
    send_plant_say(&mut scrub_sim, "buy 0")?;
    scrub_sim.step(4);
    scrub.capture(&mut scrub_sim);
    let carried = CarryEnvelope::pack(0x504C_414E, &"buy 0".to_string());
    let (_, mut landed) = scrub.land_with_carry(rewind_tick, SAY, carried.clone())?;
    landed.step(2);
    // Replay the exact same carry message from a second landing to prove determinism.
    let (_, mut landed_again) = scrub.land_with_carry(rewind_tick, SAY, carried)?;
    landed_again.step(2);
    let carry_rewind_hash_matched = landed.hash() == landed_again.hash();

    // 5. World-Anchored 3D Callouts + HudMatrixAudit & surface-key check (LLP 1183.016 D4 + 1183.015 A6).
    let mut ui = ContractSession::boot(
        "world",
        contract_source,
        Box::new(MonospaceMeasurer::default()),
        [1280.0, 720.0],
    )?;
    let mut plant_sim = Sim::new::<ContractWindowed>(PlantArgs::default(), PLANT_SEED, PLANT_ID)
        .map_err(|e| format!("plant sim boot failed: {e:?}"))?;
    plant_sim.step(1);
    let hud_json = hud_json_from_sim(&plant_sim, "Showcase live");
    assert!(ui.set_world_record(&hud_json)?);
    let _ = ui.layout()?;
    let mut anchor_contract_commits = 0usize;
    let anchor_camera_frames = 12usize;
    let mut last_plot0_x = None;
    for frame in 0..anchor_camera_frames {
        let cam_x = -2.0 + (frame as f32) * 0.35;
        let view_proj = [
            0.1,
            0.0,
            0.0,
            0.0,
            0.0,
            0.1,
            0.0,
            0.0,
            0.0,
            0.0,
            0.1,
            0.0,
            -cam_x * 0.1,
            0.0,
            0.5,
            1.0,
        ];
        let table = AnchorTable::project_all(
            frame as u64,
            [("plot-0", [-1.5, 0.4, 0.0]), ("plot-1", [1.5, 0.4, 0.0])],
            view_proj,
            [1280.0, 720.0],
        );
        if let Some(a) = table.get("plot-0") {
            last_plot0_x = Some(a.screen_x);
        }
        if ui.set_world_record(&hud_json)? {
            anchor_contract_commits += 1;
        }
    }
    assert!(last_plot0_x.is_some());
    drop(ui);
    let (hud_missing_keys, hud_issues) = check_plant_life_hud(contract_source)?;

    // 6. Incremental Dirty-Page Autosave over real disk Store + CopyAudit (LLP 1183.019 + 1183.020).
    let autosave_dir = out_dir.join("autosave");
    let _ = fs::remove_dir_all(&autosave_dir);
    let mut store = LocalDirStore::open(&autosave_dir)?;
    let mut tracker = AutosaveTracker::new("plant-life")
        .map_err(|e| format!("AutosaveTracker new failed: {e:?}"))?;
    let mut autosave_commits = 0usize;
    let d0 = tracker.capture_delta(&plant_sim);
    tracker
        .commit(&mut store, d0)
        .map_err(|e| format!("autosave commit 0 failed: {e:?}"))?;
    autosave_commits += 1;
    for cmd in ["buy 0", "act", "water"] {
        send_plant_say(&mut plant_sim, cmd)?;
        plant_sim.step(3);
        let delta = tracker.capture_delta(&plant_sim);
        tracker
            .commit(&mut store, delta)
            .map_err(|e| format!("autosave commit failed: {e:?}"))?;
        autosave_commits += 1;
    }
    let expected_save = plant_sim.save();
    let expected_hash = plant_sim.hash();
    let audit = plant_sim.copy_audit();
    drop(store);

    let reopened = LocalDirStore::open(&autosave_dir)?;
    let assembled = assemble_autosave(&reopened, "plant-life")
        .map_err(|e| format!("assemble_autosave failed: {e:?}"))?;
    let reloaded_auto = Sim::load::<ContractWindowed>(&assembled)
        .map_err(|e| format!("reloaded autosave failed: {e}"))?;
    let autosave_exact_parity = assembled == expected_save && reloaded_auto.hash() == expected_hash;

    let report = DemoReelReport {
        moment_png_bytes,
        moment_hash_matched,
        foresight_branches: parallel.branches.len(),
        foresight_parallel_matched,
        retroactive_diverged_at: retro.first_divergent_tick.map(|t| t.0),
        butterfly_entities_diverged: butterfly.len(),
        forward_wav_bytes: forward_wav.len(),
        reverse_wav_bytes: reverse_wav.len(),
        audio_peak: facts.peak_linear,
        audio_clipped: facts.clipped_samples > 0,
        hitstop_frames_frozen,
        carry_rewind_hash_matched,
        anchor_camera_frames,
        anchor_contract_commits,
        hud_missing_keys,
        hud_issues,
        autosave_commits,
        autosave_exact_parity,
        copy_audit_columns: audit.columns.len(),
    };

    let summary_json = format!(
        "{{\n  \"moment_png_bytes\": {},\n  \"moment_hash_matched\": {},\n  \"foresight_branches\": {},\n  \"foresight_parallel_matched\": {},\n  \"retroactive_diverged_at\": {},\n  \"butterfly_entities_diverged\": {},\n  \"forward_wav_bytes\": {},\n  \"reverse_wav_bytes\": {},\n  \"audio_peak\": {:.4},\n  \"audio_clipped\": {},\n  \"hitstop_frames_frozen\": {},\n  \"carry_rewind_hash_matched\": {},\n  \"anchor_camera_frames\": {},\n  \"anchor_contract_commits\": {},\n  \"hud_missing_keys\": {},\n  \"hud_issues\": {},\n  \"autosave_commits\": {},\n  \"autosave_exact_parity\": {},\n  \"copy_audit_columns\": {}\n}}\n",
        report.moment_png_bytes,
        report.moment_hash_matched,
        report.foresight_branches,
        report.foresight_parallel_matched,
        report
            .retroactive_diverged_at
            .map_or_else(|| "null".to_string(), |t| t.to_string()),
        report.butterfly_entities_diverged,
        report.forward_wav_bytes,
        report.reverse_wav_bytes,
        report.audio_peak,
        report.audio_clipped,
        report.hitstop_frames_frozen,
        report.carry_rewind_hash_matched,
        report.anchor_camera_frames,
        report.anchor_contract_commits,
        report.hud_missing_keys,
        report.hud_issues,
        report.autosave_commits,
        report.autosave_exact_parity,
        report.copy_audit_columns,
    );
    fs::write(out_dir.join("demo-reel-report.json"), summary_json)
        .map_err(|e| format!("write demo report failed: {e}"))?;
    Ok(report)
}
