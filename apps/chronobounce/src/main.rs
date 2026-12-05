//! CLI entry and full end-to-end verification suite for ChronoBounce.
#![forbid(unsafe_code)]

use chronobounce::{hud_json, send_cmd, Args, ChronoBounce, IDENTITY_V2};
use exact_game_core::Sim;
use exact_game_ui::{
    audit_contract_matrix, check_surface_keys, ContractSession, MonospaceMeasurer,
    STANDARD_VIEWPORTS,
};

const CONTRACT_SOURCE: &str = include_str!("../app.contract");

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--check-hud") => {
            let (missing, issues) = verify_hud().expect("HUD check failed");
            println!("chronobounce hud check: missing_keys={missing} matrix_issues={issues}");
            assert_eq!(missing, 0);
            assert_eq!(issues, 0);
        }
        _ => {
            let mut sim = Sim::new::<ChronoBounce>(Args::default(), 7, IDENTITY_V2)
                .expect("chronobounce boot");
            send_cmd(&mut sim, "fire").unwrap();
            sim.step(90);
            println!("{}", hud_json(&sim, "Shot simulated"));
        }
    }
}

fn verify_hud() -> Result<(usize, usize), String> {
    let mut sim =
        Sim::new::<ChronoBounce>(Args::default(), 7, IDENTITY_V2).map_err(|e| format!("{e:?}"))?;
    sim.step(1);
    let json = hud_json(&sim, "Aim & fire to strike crystal chimes");
    let keys = check_surface_keys(CONTRACT_SOURCE, "world", &json)?;
    let mut ui = ContractSession::boot(
        "world",
        CONTRACT_SOURCE,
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

#[cfg(test)]
mod tests {
    use super::*;
    use chronobounce::{
        fire_tick_event, sample_orb_pos, ScoreV2, CMD_TOPIC, IDENTITY_V1, SHARD_CARRY_TAG,
    };
    use exact_game_audio::{
        synthesize_modal_impact, Audio, AudioCommand, AudioExpect, AudioFacts, AudioKind, Batch,
        BusId, Gain, MaterialProfile, Mixer, ModalImpact, Pitch, Play, Rendered, SoundId, Source,
        PLAY,
    };
    use exact_game_core::{assemble_autosave, AutosaveTracker, CueKey, Tick};
    use exact_game_durable::{Refusal as DurableRefusal, Store as DurableStore};
    use exact_game_foresight::{
        decode_playable_png, encode_playable_png, rollout_branches, rollout_branches_parallel,
        BranchInput, CarryEnvelope, ForesightBudget, PlayableMoment, ScrubWindow,
    };
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct MemStore(BTreeMap<String, Vec<u8>>);

    impl DurableStore for MemStore {
        fn get(&self, name: &str) -> Result<Option<Vec<u8>>, DurableRefusal> {
            exact_game_durable::valid_name(name)?;
            Ok(self.0.get(name).cloned())
        }
        fn put(&mut self, name: &str, bytes: &[u8]) -> Result<(), DurableRefusal> {
            exact_game_durable::valid_name(name)?;
            self.0.insert(name.to_string(), bytes.to_vec());
            Ok(())
        }
        fn drop(&mut self, name: &str) -> Result<(), DurableRefusal> {
            exact_game_durable::valid_name(name)?;
            self.0.remove(name);
            Ok(())
        }
        fn names(&self) -> Result<Vec<String>, DurableRefusal> {
            Ok(self.0.keys().cloned().collect())
        }
    }

    #[test]
    fn chronobounce_hud_has_zero_missing_keys_and_zero_layout_issues() {
        let (missing, issues) = verify_hud().expect("HUD audit runs");
        assert_eq!(missing, 0);
        assert_eq!(issues, 0);
    }

    #[test]
    fn chronobounce_exercises_migration_foresight_rewind_audio_png_and_autosave() {
        // 1. Declarative v1 -> v2 save evolution (LLP 1183.017).
        let mut legacy =
            Sim::new::<chronobounce::v1::ChronoBounceV1>(Args::default(), 7, IDENTITY_V1)
                .expect("v1 boot");
        legacy.step(2);
        let v1_bytes = legacy.save();
        let mut sim = Sim::load::<ChronoBounce>(&v1_bytes).expect("v1->v2 migration");
        assert_eq!(sim.world().resource::<ScoreV2>().points, 150);
        assert_eq!(sim.world().resource::<ScoreV2>().combo, 1);

        // 2. Multi-core vs serial aim foresight parity (LLP 1183.018).
        let base_tick = sim.tick().0;
        let candidates: Vec<Vec<BranchInput>> = [
            vec!["aim_left", "aim_left", "fire"],
            vec!["fire"],
            vec!["aim_right", "fire"],
            vec!["aim_right", "aim_right", "fire"],
        ]
        .iter()
        .map(|cmds| {
            cmds.iter()
                .enumerate()
                .map(|(i, cmd)| BranchInput {
                    offset_tick: i as u32,
                    event: fire_tick_event(Tick(base_tick + i as u64), cmd),
                })
                .collect()
        })
        .collect();
        let budget = ForesightBudget {
            branches: 4,
            horizon_ticks: 40,
            ..ForesightBudget::default()
        };
        let serial = rollout_branches(&mut sim, &candidates, budget, sample_orb_pos).unwrap();
        let frozen = sim.freeze();
        let parallel = rollout_branches_parallel::<ChronoBounce>(
            &frozen,
            &candidates,
            budget,
            2,
            &sample_orb_pos,
        )
        .unwrap();
        assert_eq!(serial.branches.len(), 4);
        for (a, b) in serial.branches.iter().zip(&parallel.branches) {
            assert_eq!(a.end_hash, b.end_hash);
            assert_eq!(a.samples, b.samples);
        }

        // 3. Rewind with CarryEnvelope carrying a crystal shard backward (LLP 1183.016).
        let mut scrub = ScrubWindow::new(8);
        scrub.capture(&mut sim);
        let rewind_tick = sim.tick();
        send_cmd(&mut sim, "fire").unwrap();
        sim.step(60);
        scrub.capture(&mut sim);
        let carry = CarryEnvelope::pack(SHARD_CARRY_TAG, &2u16);
        let (_, mut rewound) = scrub
            .land_with_carry(rewind_tick, CMD_TOPIC, carry)
            .expect("rewind landing");
        rewound.step(2);
        assert_eq!(rewound.world().resource::<ScoreV2>().shards_carried, 2);
        assert_eq!(rewound.world().resource::<ScoreV2>().points, 250);

        // 4. Playable PNG moment round-trip (LLP 1183.016).
        let png = encode_playable_png(
            2,
            2,
            &[
                20, 40, 80, 255, 60, 120, 200, 255, 40, 80, 140, 255, 255, 209, 102, 255,
            ],
            &PlayableMoment {
                identity: IDENTITY_V2,
                tick: rewound.tick(),
                save_bytes: rewound.save(),
            },
        )
        .expect("png encode");
        let decoded = decode_playable_png(&png, Some(IDENTITY_V2)).expect("png decode");
        let unfrozen = Sim::load::<ChronoBounce>(&decoded.save_bytes).expect("png load");
        assert_eq!(unfrozen.hash(), rewound.hash());

        // 5. Procedural modal impact audio (Glass chime + Metal bumper) & AudioFacts (LLP 1183.015).
        let bank = Audio::new()
            .sound(
                "chime",
                Source::Samples(synthesize_modal_impact(ModalImpact::new(
                    MaterialProfile::Glass,
                    0.9,
                    0.75,
                ))),
            )
            .sound(
                "bumper",
                Source::Samples(synthesize_modal_impact(ModalImpact::new(
                    MaterialProfile::Metal,
                    1.0,
                    0.7,
                ))),
            );
        let mut mixer = Mixer::new(48_000, &bank);
        mixer
            .push(&Batch {
                history: 1,
                first: 0,
                hz: 60,
                rate: 48_000,
                commands: vec![
                    AudioCommand::at(Tick(0), AudioKind::History),
                    AudioCommand::at(
                        Tick(0),
                        AudioKind::Play {
                            key: CueKey {
                                tick: Tick(0),
                                kind: PLAY.id,
                                source: None,
                                n: 0,
                            },
                            play: Play {
                                sound: SoundId::named("chime"),
                                bus: BusId::MASTER,
                                gain: Gain::new(0.6),
                                pitch: Pitch::UNITY,
                                place: None,
                            },
                        },
                    ),
                    AudioCommand::at(
                        Tick(6),
                        AudioKind::Play {
                            key: CueKey {
                                tick: Tick(6),
                                kind: PLAY.id,
                                source: None,
                                n: 1,
                            },
                            play: Play {
                                sound: SoundId::named("bumper"),
                                bus: BusId::MASTER,
                                gain: Gain::new(0.55),
                                pitch: Pitch::UNITY,
                                place: None,
                            },
                        },
                    ),
                ],
            })
            .unwrap();
        let mut rendered = Rendered::default();
        mixer.render(Tick(0)..Tick(30), 60, &mut rendered).unwrap();
        AudioFacts::from_rendered(&rendered)
            .check(&AudioExpect::clean_audible())
            .expect("modal impacts audible and non-clipping");

        // 6. Incremental dirty-page autosave parity (LLP 1183.019).
        let mut store = MemStore::default();
        let mut tracker = AutosaveTracker::new("chronobounce").unwrap();
        let d0 = tracker.capture_delta(&rewound);
        tracker.commit(&mut store, d0).unwrap();
        send_cmd(&mut rewound, "fire").unwrap();
        rewound.step(20);
        let d1 = tracker.capture_delta(&rewound);
        tracker.commit(&mut store, d1).unwrap();
        let assembled = assemble_autosave(&store, "chronobounce").unwrap();
        assert_eq!(assembled, rewound.save());
    }
}
