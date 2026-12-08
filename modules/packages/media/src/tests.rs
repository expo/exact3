use super::*;
use crate::native::{
    create_unique_capture_file, MediaEdge, UnboundMediaEdge, MAX_RECORDING_DURATION_MS,
};
use exact_module_schema::closure::{
    solve_closure, AppModulePlan, ArtifactKind, ArtifactPlan, EmbedMode, SymbolRef,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

struct TestMediaEdge {
    session_tag: u64,
    capture: CaptureSession,
    temp_dir: PathBuf,
    temp_files: Vec<PathBuf>,
    next_seq: u64,
    started_at_ms: Option<u64>,
    destroyed: bool,
}

impl TestMediaEdge {
    fn new(temp_dir: PathBuf, session_tag: u64, pcm_ring_capacity: u32) -> Self {
        Self {
            session_tag,
            capture: CaptureSession::new(pcm_ring_capacity),
            temp_dir,
            temp_files: Vec::new(),
            next_seq: 0,
            started_at_ms: None,
            destroyed: false,
        }
    }

    fn allocate_temp_file(
        &mut self,
        prefix: &str,
        ext: &str,
        contents: &[u8],
    ) -> Result<PathBuf, MediaError> {
        self.next_seq += 1;
        let path = create_unique_capture_file(
            &self.temp_dir,
            self.session_tag,
            self.next_seq,
            prefix,
            ext,
            contents,
        )?;
        self.temp_files.push(path.clone());
        Ok(path)
    }
}

impl MediaEdge for TestMediaEdge {
    fn start_audio_recording(
        &mut self,
        now_ms: u64,
        codec: AudioCodec,
    ) -> Result<PathBuf, MediaError> {
        if self.destroyed {
            return Err(MediaError::Destroyed);
        }
        self.capture.start_recording(true, false, codec, now_ms)?;
        self.started_at_ms = Some(now_ms);
        self.allocate_temp_file("audio", "m4a", b"ftypisom")
    }

    fn push_pcm_chunk(&mut self, chunk: PcmChunk) -> Result<(), MediaError> {
        self.capture.push_pcm_chunk(chunk)
    }

    fn drain_pcm_tap(&mut self, max_batch: usize) -> Vec<LossTolerantRecord<PcmChunk>> {
        self.capture.drain_pcm_tap(max_batch)
    }

    fn stop_recording(&mut self, now_ms: u64) -> Result<RecordingOutput, MediaError> {
        if let Some(started) = self.started_at_ms {
            if now_ms.saturating_sub(started) > MAX_RECORDING_DURATION_MS {
                let _ = self
                    .capture
                    .stop_recording(started + MAX_RECORDING_DURATION_MS);
                self.started_at_ms = None;
                return Err(MediaError::InvalidConfig(format!(
                    "recording duration exceeds {MAX_RECORDING_DURATION_MS} ms cap"
                )));
            }
        }
        self.started_at_ms = None;
        self.capture.stop_recording(now_ms)
    }

    fn capture_photo(&mut self) -> Result<PathBuf, MediaError> {
        if self.destroyed {
            return Err(MediaError::Destroyed);
        }
        self.allocate_temp_file("photo", "jpg", b"\xff\xd8\xff\xd9")
    }

    fn temp_file_count(&self) -> usize {
        self.temp_files.len()
    }

    fn destroy(&mut self) -> usize {
        self.destroyed = true;
        self.started_at_ms = None;
        self.capture.destroy();
        let files = std::mem::take(&mut self.temp_files);
        let count = files.len();
        for p in files {
            let _ = std::fs::remove_file(p);
        }
        count
    }

    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}

#[test]
fn audio_only_closure_links_zero_camera_units_and_pcm_tap_reports_gaps() {
    let s = schema();
    s.validate().unwrap();

    // `1172.008.000/closure-scoped-providers`: audio-only links ZERO camera units or grants.
    let plan = AppModulePlan {
        app_id: "app.audio-notes".into(),
        target: Target::Ios,
        profile: DistributionProfile::AppStore,
        embed_mode: EmbedMode::Standalone,
        selected_providers: BTreeMap::new(),
        config_values: BTreeMap::new(),
        acknowledged_privileged: BTreeSet::new(),
        artifacts: vec![ArtifactPlan {
            kind: ArtifactKind::MainExecutable,
            id: "main".into(),
            reached_symbols: vec![
                SymbolRef::Operation {
                    package_id: PACKAGE_ID.into(),
                    name: "startAudioRecording".into(),
                },
                SymbolRef::Stream {
                    package_id: PACKAGE_ID.into(),
                    name: "pcmTap".into(),
                },
            ],
            link_ahead_slices: vec![],
            opted_in_activation_roots: vec![],
        }],
    };
    let resolved = solve_closure(&[&s], &plan).unwrap();
    assert!(resolved
        .linked_slices
        .iter()
        .all(|ls| !ls.link_unit.contains("camera")));
    assert!(!resolved.grants.contains(&GrantSpec::Capability {
        name: "media.camera".into()
    }));
    assert!(!resolved.contributions.iter().any(|c| matches!(
        c,
        BundleContribution::InfoPlist { key, .. } if key == "NSCameraUsageDescription"
    )));

    // Simultaneous audio+video with millisecond duration + fragmented MP4 + PCM ring overrun Gap.
    let mut cap = CaptureSession::new(2);
    cap.start_recording(true, true, AudioCodec::Rfc6716Voice, 1_000)
        .unwrap();
    for seq in 1..=5 {
        cap.push_pcm_chunk(PcmChunk {
            seq,
            sample_rate_hz: 48_000,
            channels: 1,
            duration_ms: 20,
            peak_permille: 420,
        })
        .unwrap();
    }
    let drained = cap.drain_pcm_tap(16);
    assert!(drained.iter().any(|item| matches!(
        item,
        LossTolerantRecord::Gap {
            dropped_count: 3,
            ..
        }
    )));

    let out = cap.stop_recording(4_250).unwrap();
    assert_eq!(out.duration_ms, 3_250);
    assert!(out.has_audio && out.has_video && out.fragmented_mp4);

    cap.destroy();
}

#[test]
fn seeded_refuses_empty_track_config_double_start_and_post_destroy() {
    let mut cap = CaptureSession::new(4);
    assert!(matches!(
        cap.start_recording(false, false, AudioCodec::Aac, 0),
        Err(MediaError::InvalidConfig(_))
    ));
    cap.start_recording(true, false, AudioCodec::Aac, 10)
        .unwrap();
    assert_eq!(
        cap.start_recording(true, false, AudioCodec::Aac, 20),
        Err(MediaError::AlreadyRecording)
    );
    cap.destroy();
    assert_eq!(cap.stop_recording(30), Err(MediaError::Destroyed));
}

#[test]
fn native_media_host_matches_l1_parity_cleans_temp_files_and_isolates_sessions() {
    use crate::native::MediaNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{
        Binding, CallOrigin, DoorError, ModuleDoor, PermissionState, SessionGrants,
    };
    use exact_module_doubles::{compare_door_traces, L0Interpreter, L1SessionHost};
    use std::collections::BTreeMap;

    let l0 = L0Interpreter::new(schema());
    assert!(l0.evaluate_operation("startAudioRecording").is_ok());
    assert!(l0.evaluate_operation("takePhoto").is_ok());

    let make_door = |session_id: u64, target: Target, binding: Binding, slices: &[&str]| {
        let mut grants = SessionGrants::default();
        grants.capabilities.insert("media.microphone".into());
        grants.capabilities.insert("media.camera".into());
        let mut door =
            ModuleDoor::new(session_id, 1, target, vec![schema()], grants, false).unwrap();
        door.bind_package(
            PACKAGE_ID,
            "default",
            binding,
            slices.iter().map(|s| (*s).to_string()).collect(),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        door
    };

    // Canonical scenario under Binding::Double (L1SessionHost).
    let mut coords_d = HostCoordinatorRegistry::default();
    let mut door_d = make_door(1, Target::Ios, Binding::Double, &["audio", "camera"]);
    let mut l1 = L1SessionHost::new(PACKAGE_ID, "default", Binding::Double, MediaReducer);
    l1.advance_clock(&mut door_d, &mut coords_d, 100).unwrap();
    l1.call(
        &mut door_d,
        &mut coords_d,
        "startAudioRecording",
        BTreeMap::new(),
        1,
        CallOrigin::App,
        false,
        true,
        None,
    )
    .unwrap();
    l1.advance_clock(&mut door_d, &mut coords_d, 600).unwrap();
    let (stop_ctx, _) = l1
        .call(
            &mut door_d,
            &mut coords_d,
            "stopAudioRecording",
            BTreeMap::new(),
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .unwrap();
    assert_eq!(
        l1.completed_replies[&stop_ctx.request_id].as_ref().unwrap()["durationMs"],
        500
    );
    l1.call(
        &mut door_d,
        &mut coords_d,
        "takePhoto",
        BTreeMap::new(),
        1,
        CallOrigin::App,
        false,
        true,
        None,
    )
    .unwrap();
    door_d.destroy(&mut coords_d);

    // Canonical scenario under Binding::Real (MediaNativeHost).
    let root_dir = std::env::temp_dir().join(format!("exact-media-native-{}", std::process::id()));
    let mut coords_r = HostCoordinatorRegistry::default();
    let mut door_r = make_door(2, Target::Ios, Binding::Real, &["audio", "camera"]);
    let mut native = MediaNativeHost::new(TestMediaEdge::new(root_dir.join("canon"), 2, 4));
    let photo = native
        .run_canonical_scenario(&mut door_r, &mut coords_r)
        .unwrap();
    assert!(photo.as_str().unwrap().starts_with("doc:/1/"));
    assert!(native.is_destroyed());
    assert!(!native.last_audio_path().unwrap().exists());
    assert!(!native.last_photo_path().unwrap().exists());
    compare_door_traces(door_d.trace(), door_r.trace()).unwrap();

    // Two concurrent real sessions sharing the EXACT SAME temp directory never collide or delete each other's files.
    let shared_dir = root_dir.join("shared");
    let mut coords_a = HostCoordinatorRegistry::default();
    let mut coords_b = HostCoordinatorRegistry::default();
    let mut door_a = make_door(10, Target::Android, Binding::Real, &["audio", "camera"]);
    let mut door_b = make_door(11, Target::Web, Binding::Real, &["audio", "camera"]);
    let mut host_a = MediaNativeHost::new(TestMediaEdge::new(shared_dir.clone(), 10, 4));
    let mut host_b = MediaNativeHost::new(TestMediaEdge::new(shared_dir, 11, 4));

    host_a.set_clock(0);
    host_a
        .start_audio_recording(&mut door_a, &mut coords_a, 1)
        .unwrap();
    let audio_a = host_a.last_audio_path().unwrap().to_path_buf();
    assert!(audio_a.exists());
    assert!(matches!(
        host_a.stop_audio_recording(&mut door_a, &mut coords_a, 1, MAX_RECORDING_DURATION_MS + 1),
        Err(DoorError::Custom { ref code, .. }) if code == "DurationExceeded"
    ));

    host_b.set_clock(100);
    host_b
        .start_audio_recording(&mut door_b, &mut coords_b, 1)
        .unwrap();
    let audio_b = host_b.last_audio_path().unwrap().to_path_buf();
    assert!(audio_b.exists());
    assert_ne!(
        audio_a, audio_b,
        "two sessions sharing the same temp_dir must receive distinct atomic temp file paths"
    );

    assert_eq!(host_a.destroy(&mut door_a, &mut coords_a), 1);
    assert!(!audio_a.exists());
    assert!(audio_b.exists());
    assert!(matches!(
        host_a.start_audio_recording(&mut door_a, &mut coords_a, 1),
        Err(DoorError::SessionDestroyed { session_id: 10 })
    ));

    let out_b = host_b
        .stop_audio_recording(&mut door_b, &mut coords_b, 1, 600)
        .unwrap();
    assert_eq!(out_b.duration_ms, 500);
    assert_eq!(host_b.destroy(&mut door_b, &mut coords_b), 1);
    assert!(!audio_b.exists());

    // Double-start parity: second start refuses with AlreadyRecording and keeps original timestamp.
    let mut coords_p = HostCoordinatorRegistry::default();
    let mut door_p = make_door(12, Target::Android, Binding::Double, &["audio"]);
    let mut l1_p = L1SessionHost::new(PACKAGE_ID, "default", Binding::Double, MediaReducer);
    l1_p.call(
        &mut door_p,
        &mut coords_p,
        "startAudioRecording",
        BTreeMap::new(),
        1,
        CallOrigin::App,
        false,
        false,
        None,
    )
    .unwrap();
    l1_p.advance_clock(&mut door_p, &mut coords_p, 100).unwrap();
    let (dup_ctx, _) = l1_p
        .call(
            &mut door_p,
            &mut coords_p,
            "startAudioRecording",
            BTreeMap::new(),
            1,
            CallOrigin::App,
            false,
            false,
            None,
        )
        .unwrap();
    assert_eq!(
        l1_p.completed_replies[&dup_ctx.request_id],
        Err("AlreadyRecording".to_string())
    );
    l1_p.advance_clock(&mut door_p, &mut coords_p, 250).unwrap();
    let (out_ctx, _) = l1_p
        .call(
            &mut door_p,
            &mut coords_p,
            "stopAudioRecording",
            BTreeMap::new(),
            1,
            CallOrigin::App,
            false,
            false,
            None,
        )
        .unwrap();
    assert_eq!(
        l1_p.completed_replies[&out_ctx.request_id],
        Ok(json!({ "durationMs": 250, "fragmentedMp4": false }))
    );
    door_p.destroy(&mut coords_p);
    let _ = std::fs::remove_dir_all(&root_dir);
}

#[test]
fn seeded_media_enforces_p9_audio_only_closure_and_refuses_desktop_targets() {
    use crate::native::MediaNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, DoorError, ModuleDoor, PermissionState, SessionGrants};
    use std::collections::BTreeSet;

    // P9: audio-only closure requires zero camera grants and refuses `takePhoto` as Unlinked.
    let mut audio_grants = SessionGrants::default();
    audio_grants.capabilities.insert("media.microphone".into());
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = ModuleDoor::new(
        30,
        1,
        Target::Ios,
        vec![schema()],
        audio_grants.clone(),
        false,
    )
    .unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["audio".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("exact-media-p9-{}", std::process::id()));
    let mut host = MediaNativeHost::new(TestMediaEdge::new(dir.clone(), 30, 4));
    assert!(host
        .start_audio_recording(&mut door, &mut coords, 1)
        .is_ok());
    assert!(matches!(
        host.take_photo(&mut door, &mut coords, 1, true),
        Err(DoorError::Unlinked { slice, .. }) if slice == "camera"
    ));
    let _ = host.destroy(&mut door, &mut coords);
    let _ = std::fs::remove_dir_all(&dir);

    // Unbound production edge honestly refuses without fabricating files.
    let mut all_grants = SessionGrants::default();
    all_grants.capabilities.insert("media.microphone".into());
    all_grants.capabilities.insert("media.camera".into());
    let mut coords_u = HostCoordinatorRegistry::default();
    let mut door_u = ModuleDoor::new(
        32,
        1,
        Target::Ios,
        vec![schema()],
        all_grants.clone(),
        false,
    )
    .unwrap();
    door_u
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["audio".into(), "camera".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let mut unbound = MediaNativeHost::new(UnboundMediaEdge::default());
    assert!(matches!(
        unbound.start_audio_recording(&mut door_u, &mut coords_u, 1),
        Err(DoorError::Custom { code, .. }) if code == "Unavailable"
    ));
    assert!(matches!(
        unbound.take_photo(&mut door_u, &mut coords_u, 1, true),
        Err(DoorError::Custom { code, .. }) if code == "CameraUnavailable"
    ));

    // Admission::Queued cancellation regression: takePhoto while camera lease is held returns Busy
    // AND cancels its queued waiter so call 3 succeeds after call 1 completes (zero deadlock).
    let q_dir = std::env::temp_dir().join(format!("exact-media-q-{}", std::process::id()));
    let mut coords_q = HostCoordinatorRegistry::default();
    let mut door_q =
        ModuleDoor::new(33, 1, Target::Ios, vec![schema()], all_grants, false).unwrap();
    door_q
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["audio".into(), "camera".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let mut host_q = MediaNativeHost::new(TestMediaEdge::new(q_dir.clone(), 33, 4));
    let (ctx1, adm1) = door_q
        .admit_call(
            &mut coords_q,
            PACKAGE_ID,
            "takePhoto",
            &BTreeMap::new(),
            1,
            exact_module_door::CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    assert!(matches!(
        adm1,
        exact_module_door::lease::Admission::Acquired(_)
    ));
    // Call 2 is queued by LeaseManager, then cancelled before returning Busy.
    assert!(matches!(
        host_q.take_photo(&mut door_q, &mut coords_q, 1, true),
        Err(DoorError::Busy { .. })
    ));
    // Call 1 completes and releases lease.
    door_q
        .deliver_reply(
            &mut coords_q,
            ctx1.request_id,
            &Ok(json!("doc:/1/first.jpg")),
        )
        .unwrap();
    // Call 3 must acquire the camera lease cleanly with zero deadlock.
    assert!(host_q
        .take_photo(&mut door_q, &mut coords_q, 1, true)
        .is_ok());
    let _ = host_q.destroy(&mut door_q, &mut coords_q);
    let _ = std::fs::remove_dir_all(&q_dir);

    // Windows, Linux, and tvOS refuse Binding::Real without fallback.
    for refused in [Target::Windows, Target::Linux, Target::Tvos] {
        let mut d =
            ModuleDoor::new(31, 1, refused, vec![schema()], audio_grants.clone(), false).unwrap();
        assert!(matches!(
            d.bind_package(
                PACKAGE_ID,
                "default",
                Binding::Real,
                BTreeSet::from(["audio".into()]),
                true,
                PermissionState::Granted,
            ),
            Err(DoorError::ProviderFallbackRefused { .. })
        ));
    }
}

fn step_pcm_reducer(
    reducer: &MediaReducer,
    state: ReducerState,
    input: ReducerInput,
) -> (ReducerState, Vec<ReducerEffect>) {
    let env = StepEnv {
        now_ms: 0,
        target: Target::Ios,
        provider: "default".into(),
        grants: BTreeSet::new(),
        binding: exact_module_door::Binding::Double,
    };
    reducer.step(&state, &input, &env)
}

fn pcm_tap_records_after(
    capacity_override: Option<u32>,
    chunks: u64,
) -> Vec<LossTolerantRecord<PcmChunk>> {
    let reducer = MediaReducer;
    let mut state = reducer.initial_state();
    if let Some(capacity) = capacity_override {
        state = step_pcm_reducer(
            &reducer,
            state,
            ReducerInput::Stimulus {
                kind: "configurePcmRing".into(),
                payload: json!({ "capacity": capacity }),
            },
        )
        .0;
    }
    for seq in 1..=chunks {
        let chunk = PcmChunk {
            seq,
            sample_rate_hz: 48_000,
            channels: 1,
            duration_ms: 20,
            peak_permille: 500,
        };
        state = step_pcm_reducer(
            &reducer,
            state,
            ReducerInput::Stimulus {
                kind: "pcmChunk".into(),
                payload: serde_json::to_value(chunk).unwrap(),
            },
        )
        .0;
    }
    let (_, effects) = step_pcm_reducer(
        &reducer,
        state,
        ReducerInput::StreamTick {
            stream_name: "pcmTap".into(),
        },
    );
    effects
        .into_iter()
        .map(|effect| match effect {
            ReducerEffect::EmitStream { item, .. } => serde_json::from_value(item).unwrap(),
            other => panic!("pcmTap tick emitted a non-stream effect: {other:?}"),
        })
        .collect()
}

#[test]
fn reducer_default_pcm_capacity_matches_declared_stream_capacity() {
    let declared = schema()
        .streams
        .iter()
        .find(|s| s.name == "pcmTap")
        .map(|s| s.contract)
        .expect("pcmTap declared");
    assert_eq!(
        declared,
        StreamContract::LossTolerant { capacity: 32 },
        "pcmTap declares capacity 32"
    );
    assert_eq!(PCM_TAP_CAPACITY, 32);
    let initial = MediaReducer.initial_state();
    assert_eq!(initial.session["pcmCapacity"], json!(32));

    // 32 chunks fit the declared ring: 32 items, no Gap.
    let full = pcm_tap_records_after(None, 32);
    assert_eq!(full.len(), 32);
    assert!(full
        .iter()
        .all(|r| matches!(r, LossTolerantRecord::Item { .. })));

    // The 33rd chunk overruns the declared ring by exactly one.
    let overrun = pcm_tap_records_after(None, 33);
    assert_eq!(overrun.len(), 33);
    assert!(matches!(
        overrun[0],
        LossTolerantRecord::Gap {
            dropped_count: 1,
            first_lost_seq: 1,
            last_lost_seq: 1,
            ..
        }
    ));

    // The small-capacity override still produces the parity test's overrun shape.
    let small = pcm_tap_records_after(Some(2), 5);
    assert_eq!(small.len(), 3);
    assert!(matches!(
        small[0],
        LossTolerantRecord::Gap {
            dropped_count: 3,
            first_lost_seq: 1,
            last_lost_seq: 3,
            ..
        }
    ));
}

fn reply_at(
    state: &ReducerState,
    operation: &str,
    now_ms: u64,
) -> (ReducerState, Vec<ReducerEffect>) {
    let env = StepEnv {
        now_ms,
        target: Target::Ios,
        provider: "default".into(),
        grants: BTreeSet::new(),
        binding: exact_module_door::Binding::Double,
    };
    let call = ReducerInput::Call {
        request_id: now_ms,
        operation: operation.into(),
        args: BTreeMap::new(),
    };
    MediaReducer.step(state, &call, &env)
}

#[test]
fn stop_audio_recording_returns_the_recording_output_and_refuses_when_idle() {
    let idle = MediaReducer.initial_state();
    let (unchanged, refused) = reply_at(&idle, "stopAudioRecording", 5);
    assert_eq!(unchanged, idle);
    assert_eq!(
        refused,
        [ReducerEffect::Reply {
            request_id: 5,
            result: Err("NotRecording".into()),
        }]
    );
    let (recording, _) = reply_at(&idle, "startAudioRecording", 1_000);
    let (stopped, reply) = reply_at(&recording, "stopAudioRecording", 1_250);
    assert_eq!(
        reply,
        [ReducerEffect::Reply {
            request_id: 1_250,
            result: Ok(json!({ "durationMs": 250, "fragmentedMp4": false })),
        }]
    );
    assert_eq!(stopped.session["recording"], json!(false));
    let (_, again) = reply_at(&stopped, "stopAudioRecording", 1_300);
    assert!(
        matches!(&again[..], [ReducerEffect::Reply { result: Err(e), .. }] if e == "NotRecording")
    );
}

/// `fragmentedMp4` is read from the top-level boxes of the file the recorder wrote: a `moof`
/// box is fragmented framing; one `moov` and no `moof`, WebM, or no file observed is not.
#[test]
fn fragmented_mp4_is_read_from_the_recorded_boxes() {
    let fragmented = |boxes: Option<&[&str]>| {
        let (mut state, _) = reply_at(&MediaReducer.initial_state(), "startAudioRecording", 0);
        if let Some(boxes) = boxes {
            let env = StepEnv {
                now_ms: 10,
                target: Target::Web,
                provider: "default".into(),
                grants: BTreeSet::new(),
                binding: exact_module_door::Binding::Double,
            };
            let wrote = ReducerInput::Stimulus {
                kind: "recordedBoxes".into(),
                payload: json!({ "boxes": boxes }),
            };
            state = MediaReducer.step(&state, &wrote, &env).0;
        }
        let (stopped, reply) = reply_at(&state, "stopAudioRecording", 20);
        let [ReducerEffect::Reply {
            result: Ok(out), ..
        }] = &reply[..]
        else {
            panic!("{reply:?}");
        };
        // The next recording starts with no framing observed.
        let (next, _) = reply_at(&stopped, "startAudioRecording", 30);
        assert!(next.session["recordedBoxes"].is_null());
        out["fragmentedMp4"].as_bool().unwrap()
    };
    assert!(!fragmented(None));
    assert!(!fragmented(Some(&["ftyp", "moov", "mdat"])));
    assert!(!fragmented(Some(&["ftyp", "mdat", "moov"])));
    assert!(!fragmented(Some(&[])));
    assert!(fragmented(Some(&["ftyp", "moov", "moof", "mdat"])));
}

/// The audio slice reaches `RecordingOutput` through `stopAudioRecording`; the camera
/// slice reaches neither media type, and no adapter names `AudioCodec`, so no file declares it.
#[test]
fn audio_files_declare_recording_output_and_camera_files_declare_no_media_type() {
    use exact_module_schema::codegen::{generate_kotlin, generate_rust, generate_swift6};
    let s = schema();
    let audio = [
        generate_kotlin(&s, "audio").unwrap(),
        generate_swift6(&s, "audio", "ExactModules").unwrap(),
        generate_rust(&s, "audio").unwrap(),
    ];
    for file in &audio {
        let declared = [
            "data class RecordingOutput(",
            "public struct RecordingOutput:",
            "pub struct RecordingOutput {",
        ];
        let count: usize = declared
            .iter()
            .map(|d| file.content.matches(d).count())
            .sum();
        assert_eq!(count, 1, "{}", file.relative_path);
        assert!(
            !file.content.contains("AudioCodec"),
            "{}",
            file.relative_path
        );
    }
    assert!(audio[0].content.contains(
        "suspend fun stopAudioRecording(context: CallContext, args: ExactMedia_StopAudioRecordingArgs): RecordingOutput"
    ));
    for file in [
        generate_kotlin(&s, "camera").unwrap(),
        generate_swift6(&s, "camera", "ExactModules").unwrap(),
        generate_rust(&s, "camera").unwrap(),
    ] {
        for name in ["RecordingOutput", "AudioCodec"] {
            assert!(
                !file.content.contains(name),
                "{} names {name}",
                file.relative_path
            );
        }
    }
}
