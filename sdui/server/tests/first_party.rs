//! Slice 4 integration & W1 seeded verification tests:
//! `FirstParty` (`X3RS`) end-to-end Server SDK, TypeScript codegen, `envelope_digest`,
//! Client `ComponentDef` island state preservation + graceful fallback degradation,
//! reorder/drop/cancel `actor_v2` streams, offline `keep` cache, and hard profile isolation.

use exact_core::sub_arena::{SubArenaId, SubArenaQuota, SubArenaTable};
use exact_core::CoreSession;
use exact_sdui_host::{RemoteRegion, WidgetHost, WidgetRegion};
use exact_sdui_server::{
    validate_first_party_url, ComponentSignature, EnvelopeManifest, JsonlCompiler, ScreenBuilder,
};
use exact_sdui_wire::{ScalarValue, WireError};

fn sample_manifest() -> EnvelopeManifest {
    EnvelopeManifest {
        linked_primitives: vec!["column".into(), "text".into(), "button".into()],
        forma_tokens: vec!["surface.primary".into(), "accent.solid".into()],
        components: vec![ComponentSignature {
            name: "NoteComposer".into(),
            props: vec![
                ("draftId".into(), "string".into()),
                ("pinned".into(), "bool".into()),
            ],
            slots: vec!["header".into()],
            schema_hash: 0xDEAD_BEEF_1234,
        }],
        server_actions: vec!["save_note".into(), "archive_note".into()],
        server_action_params: Default::default(),
    }
}

#[test]
fn first_party_x3rs_islands_preserve_state_degrade_unknowns_and_cache_offline_keep() {
    let manifest = sample_manifest();
    let digest = manifest.envelope_digest();
    let ts_sdk = manifest.generate_typescript_sdk();
    assert!(ts_sdk.contains("export type FormaToken = \"surface.primary\" | \"accent.solid\";"));
    assert!(ts_sdk.contains("export function islandNoteComposer("));
    assert!(ts_sdk.contains(&format!("ENVELOPE_DIGEST = {digest}n")));

    // Build initial FirstParty screen with:
    // - known Client ComponentDef island (`NoteComposer`) carrying a remote child subtree
    // - unknown newer ComponentDef (`FutureRichEditor`) carrying a primitive fallback subtree
    // - deferred async slot (`feed_tail`)
    // - Server Action button (`save_note`)
    let mut b1 = ScreenBuilder::new("notes-feed", "Notes Feed", digest);
    let root = b1.column(u16::MAX);
    let known_island = b1.island(root, "NoteComposer", "header", None);
    let _remote_child_in_island = b1.text(known_island, "Remote Header v1");
    let fb_text = b1.text(root, "Upgrade app for Rich Editor");
    let _unknown_island = b1.island(root, "FutureRichEditor", "main", Some(fb_text));
    let deferred = b1.deferred_slot(root, "feed_tail", "Loading feed...");
    let save_btn = b1.button_server_action(root, "Save", "save_note");
    let (skel_id, skel_bytes) = b1.encode_skeleton(1);

    let mut session = CoreSession::new(401);
    let mut arenas = SubArenaTable::default();
    let mut region = RemoteRegion::new(
        SubArenaId(10),
        digest,
        ["NoteComposer".to_string()],
        ["save_note".to_string()],
    );

    let texts = region
        .deliver_frame(&mut session, &mut arenas, 1, &skel_bytes)
        .unwrap();
    assert!(texts.contains(&"Remote Header v1".to_string()));
    assert!(texts.contains(&"Upgrade app for Rich Editor".to_string()));
    assert!(texts.contains(&"Loading feed...".to_string()));
    assert_eq!(
        region.degraded_islands,
        vec!["FutureRichEditor".to_string()]
    );

    // Mutate local state inside the mounted Client ComponentDef island.
    region
        .set_island_local_state(
            "NoteComposer",
            "header",
            "cursor_offset",
            ScalarValue::Number(42.0),
        )
        .unwrap();

    // Deliver deferred async slot update (seq = 1).
    let delta1 = ScreenBuilder::encode_slot_delta(
        skel_id,
        1,
        vec![(deferred, ScalarValue::Str("42 Notes Loaded".into()))],
    );
    let after_delta = region
        .deliver_frame(&mut session, &mut arenas, 1, &delta1)
        .unwrap();
    assert!(after_delta.contains(&"42 Notes Loaded".to_string()));

    // Trigger Server Action validated against envelope_digest + allow-list.
    let dispatched = region.invoke_server_action(usize::from(save_btn)).unwrap();
    assert_eq!(dispatched.action_name, "save_note");
    assert_eq!(dispatched.envelope_digest, digest);

    // Save offline `keep` snapshot before refresh.
    let keep_snap = region.save_keep_snapshot();

    // Server sends refreshed X3RS skeleton (v2): remote header inside island updates,
    // while Client ComponentDef local_state (`cursor_offset = 42`) MUST SURVIVE!
    let mut b2 = ScreenBuilder::new("notes-feed", "Notes Feed", digest);
    let r2 = b2.column(u16::MAX);
    let i2 = b2.island(r2, "NoteComposer", "header", None);
    let _child2 = b2.text(i2, "Remote Header v2");
    let (_, skel_v2) = b2.encode_skeleton(2);
    let after_refresh = region
        .deliver_frame(&mut session, &mut arenas, 1, &skel_v2)
        .unwrap();
    assert!(after_refresh.contains(&"Remote Header v2".to_string()));
    let preserved = &region.islands[&("NoteComposer".into(), "header".into())];
    assert_eq!(
        preserved.local_state.get("cursor_offset"),
        Some(&ScalarValue::Number(42.0))
    );
    assert_eq!(
        preserved.remote_children_texts,
        vec!["Remote Header v2".to_string()]
    );

    // Offline cold boot restores `keep` snapshot immediately without network RTT.
    let mut cold_session = CoreSession::new(402);
    let mut cold_arenas = SubArenaTable::default();
    let mut cold_region = RemoteRegion::new(
        SubArenaId(11),
        digest,
        ["NoteComposer".to_string()],
        ["save_note".to_string()],
    );
    let cold_texts = cold_region
        .restore_keep_snapshot(&mut cold_session, &mut cold_arenas, &keep_snap)
        .unwrap();
    assert!(cold_texts.contains(&"42 Notes Loaded".to_string()));
}

#[test]
fn seeded_reorder_drop_cancel_transport_and_profile_isolation_hold() {
    // Transport security (LLP 1193 D2): refuse plaintext remote HTTP in production.
    assert!(validate_first_party_url("https://app.example/screens/feed", false).is_ok());
    assert!(validate_first_party_url("wss://app.example/stream", false).is_ok());
    assert!(validate_first_party_url("http://app.example/screens/feed", false).is_err());
    assert!(validate_first_party_url("http://127.0.0.1:8080/feed", false).is_err());
    assert!(validate_first_party_url("http://127.0.0.1:8080/feed", true).is_ok());
    assert!(validate_first_party_url("http://[::1]:8080/feed", true).is_ok());
    assert!(validate_first_party_url("ws://localhost:3000/stream", true).is_ok());
    // Authority bypasses, userinfo, and control characters must all be refused.
    assert!(validate_first_party_url("http://127.0.0.1.evil.example/feed", true).is_err());
    assert!(validate_first_party_url("http://localhost.evil.example/feed", true).is_err());
    assert!(validate_first_party_url("http://localhost@evil.example/feed", true).is_err());
    assert!(validate_first_party_url("https://user@good.example/feed", false).is_err());
    assert!(validate_first_party_url("https://good.example\r\nX-Inj: 1", false).is_err());
    assert!(validate_first_party_url("https://good.example/feed?a=1\n", false).is_err());
    assert!(validate_first_party_url("http://127.0.0.1\\@evil.example/feed", true).is_err());

    let digest = sample_manifest().envelope_digest();
    let mut b = ScreenBuilder::new("s", "S", digest);
    let root = b.column(u16::MAX);
    let slot = b.deferred_slot(root, "s0", "init");
    let btn = b.button_server_action(root, "Go", "save_note");
    let (skel_id, skel_bytes) = b.encode_skeleton(1);

    let mut session = CoreSession::new(403);
    let mut arenas = SubArenaTable::default();
    let mut region = RemoteRegion::new(SubArenaId(12), digest, [], ["save_note".to_string()]);
    region
        .deliver_frame(&mut session, &mut arenas, 1, &skel_bytes)
        .unwrap();

    // Reorder / stale seq: deliver seq=5 first, then late reordered seq=3 -> must not regress!
    let d5 =
        ScreenBuilder::encode_slot_delta(skel_id, 5, vec![(slot, ScalarValue::Str("v5".into()))]);
    let d3 =
        ScreenBuilder::encode_slot_delta(skel_id, 3, vec![(slot, ScalarValue::Str("v3".into()))]);
    let t5 = region
        .deliver_frame(&mut session, &mut arenas, 1, &d5)
        .unwrap();
    assert!(t5.contains(&"v5".to_string()));
    let t3 = region
        .deliver_frame(&mut session, &mut arenas, 1, &d3)
        .unwrap();
    assert!(t3.contains(&"v5".to_string()));

    // Cancel stream 1 -> late frame on stream 1 is dropped cleanly without updating state,
    // while consecutive reconnect on stream 2 is accepted.
    let d6 =
        ScreenBuilder::encode_slot_delta(skel_id, 6, vec![(slot, ScalarValue::Str("v6".into()))]);
    region.cancel_stream(1);
    let after_cancel = region
        .deliver_frame(&mut session, &mut arenas, 1, &d6)
        .unwrap();
    assert!(after_cancel.contains(&"v5".to_string()));
    assert_eq!(
        region.begin_push_connection(1, 1),
        Err(WireError::InvalidTag)
    );
    region
        .begin_push_connection(2, 1)
        .expect("consecutive push reconnect ID 2 must succeed after cancel_stream(1)");

    // Seeded tampered envelope_digest on Server Action must be refused.
    region.local_envelope_digest = digest ^ 0xFF;
    assert_eq!(
        region.invoke_server_action(usize::from(btn)),
        Err(WireError::ProfileMismatch)
    );

    // Hard profile isolation: X3WD fed into RemoteRegion MUST return ProfileMismatch,
    // and X3RS fed into WidgetRegion MUST return ProfileMismatch!
    let (x3wd_frames, _) = JsonlCompiler::compile_document(
        "{\"op\":\"init\",\"id\":\"w\",\"title\":\"W\"}\n{\"op\":\"done\"}\n",
    )
    .unwrap();
    assert_eq!(
        region.deliver_frame(&mut session, &mut arenas, 2, &x3wd_frames[0].bytes),
        Err(WireError::ProfileMismatch)
    );
    let mut whost = WidgetHost::new(404);
    let mut wreg = WidgetRegion::new(SubArenaId(1), 1, 99, "fallback");
    assert_eq!(
        wreg.mount_skeleton_frame(&mut whost, &skel_bytes, SubArenaQuota::SANDBOXED_DEFAULT),
        Err(WireError::ProfileMismatch)
    );
}

#[test]
fn seeded_push_hub_resumable_catchup_keepalives_and_slow_subscriber_eviction_hold() {
    use exact_sdui_server::{PushHub, MAX_SUBSCRIBER_QUEUE};
    use exact_sdui_wire::{encode_frame, Frame, Profile, KEEPALIVE_PING};

    let manifest = EnvelopeManifest {
        linked_primitives: vec!["column".into(), "text".into()],
        forma_tokens: vec![],
        components: vec![],
        server_actions: vec![],
        server_action_params: Default::default(),
    };
    let digest = manifest.envelope_digest();
    let mut sb = ScreenBuilder::new("push-screen", "Push Feed", digest);
    let root = sb.column(u16::MAX);
    let slot_idx = sb.text(root, "Initial");
    let (skel_id, skel_bytes) = sb.encode_skeleton(1);
    let init_bytes = encode_frame(
        Profile::FirstParty,
        &Frame::Init {
            id: "push-screen".into(),
            title: "Push Feed".into(),
            envelope_digest: digest,
        },
    );

    let hub = PushHub::new();
    hub.publish_skeleton("feed", skel_id, 0, &init_bytes, &skel_bytes);

    let d1 = ScreenBuilder::encode_slot_delta(
        skel_id,
        1,
        vec![(slot_idx, ScalarValue::Str("Rev 1".into()))],
    );
    let d2 = ScreenBuilder::encode_slot_delta(
        skel_id,
        2,
        vec![(slot_idx, ScalarValue::Str("Rev 2".into()))],
    );
    hub.publish_delta("feed", skel_id, 1, &d1);
    hub.publish_delta("feed", skel_id, 2, &d2);

    // 1. Cold subscriber (no skeleton_id) gets Init + Skeleton + 1 compacted checkpoint delta + Done.
    let sub_cold = hub.subscribe("feed", None, None, 0);
    assert_eq!(sub_cold.catchup_frames.len(), 4);
    assert_ne!(sub_cold.epoch, 0);

    let mut host = WidgetHost::new(901);
    let mut remote = RemoteRegion::new(SubArenaId(1), digest, [], []);
    remote.begin_push_connection(1, sub_cold.epoch).unwrap();
    for chunk in &sub_cold.catchup_frames {
        remote
            .feed_push_chunk(&mut host.session, &mut host.arenas, 1, chunk)
            .unwrap();
    }
    assert_eq!(remote.resume_cursor(), (true, sub_cold.epoch, skel_id, 2));
    assert!(remote.visible_texts().contains(&"Rev 2".to_string()));

    // 2. Resuming subscriber at (epoch, skel_id, seq=1) gets ONLY delta seq=2 (1 frame, no Skeleton re-send!).
    let sub_resume = hub.subscribe("feed", Some(sub_cold.epoch), Some(skel_id), 1);
    assert_eq!(sub_resume.catchup_frames.len(), 1);

    // 3. Live broadcast + keepalive ping reaches live subscribers immediately.
    let d3 = ScreenBuilder::encode_slot_delta(
        skel_id,
        3,
        vec![(slot_idx, ScalarValue::Str("Rev 3 Live".into()))],
    );
    hub.publish_delta("feed", skel_id, 3, &d3);
    hub.send_keepalive("feed");
    let live_msg = sub_cold.rx.try_recv().unwrap();
    let ping_msg = sub_cold.rx.try_recv().unwrap();
    assert_eq!(ping_msg, KEEPALIVE_PING);
    let (applied, keepalives) = remote
        .feed_push_chunk(
            &mut host.session,
            &mut host.arenas,
            1,
            &[live_msg.as_slice(), ping_msg.as_slice()].concat(),
        )
        .unwrap();
    assert_eq!((applied, keepalives), (1, 1));
    assert!(remote.visible_texts().contains(&"Rev 3 Live".to_string()));

    // 4. Duplicate replayed seq=3 is idempotently ignored without reporting state advancement.
    let (dup_applied, _) = remote
        .feed_push_chunk(&mut host.session, &mut host.arenas, 1, &live_msg)
        .unwrap();
    assert_eq!(dup_applied, 0);
    assert_eq!(remote.resume_cursor(), (true, sub_cold.epoch, skel_id, 3));

    // 5. Seeded backpressure: unread subscriber saturating MAX_SUBSCRIBER_QUEUE is evicted cleanly.
    let _slow = hub.subscribe("feed", Some(sub_cold.epoch), Some(skel_id), 3);
    let before = hub.subscriber_count("feed");
    for i in 4..=(4 + MAX_SUBSCRIBER_QUEUE as u64 + 5) {
        let di = ScreenBuilder::encode_slot_delta(
            skel_id,
            i,
            vec![(slot_idx, ScalarValue::Str(format!("Burst {i}")))],
        );
        hub.publish_delta("feed", skel_id, i, &di);
    }
    assert!(
        hub.subscriber_count("feed") < before,
        "saturated slow subscriber must be evicted cleanly"
    );
}

#[test]
fn seeded_push_hub_ring_rollover_interruption_epoch_restart_and_seq_max_hold() {
    use exact_sdui_server::{PushHub, ScreenNode, ScreenSession, ScreenTemplate, StyleSpec};

    let digest = sample_manifest().envelope_digest();
    let children: Vec<ScreenNode> = (0..80)
        .map(|i| ScreenNode::Text {
            slot: Some(format!("s{i}")),
            style: StyleSpec::default(),
            text: format!("init-{i}"),
        })
        .collect();
    let root = ScreenNode::Column {
        style: StyleSpec::default(),
        children,
    };
    let compiled = ScreenTemplate::from_root("rollover", "Rollover", digest, root)
        .compile(1)
        .unwrap();
    let skel_id = compiled.skeleton_id;

    let hub = PushHub::with_epoch(0xABCD_0001);
    let epoch = hub.attach_session("feed", ScreenSession::new(compiled.clone()));
    assert_eq!(epoch, 0xABCD_0001);

    // Subscriber A follows live from delta 0 through all 200 sparse updates.
    let sub_a = hub.subscribe("feed", None, None, 0);
    let mut host_a = WidgetHost::new(910);
    let mut remote_a = RemoteRegion::new(SubArenaId(1), digest, [], []);
    remote_a.begin_push_connection(1, sub_a.epoch).unwrap();
    for f in &sub_a.catchup_frames {
        remote_a
            .feed_push_chunk(&mut host_a.session, &mut host_a.arenas, 1, f)
            .unwrap();
    }

    // Delta 1 touches slot 0 (never touched again!) and mutates slot 1.
    hub.update_session(
        "feed",
        &[
            ("s0", ScalarValue::Str("slot0-from-delta-1".into())),
            ("s1", ScalarValue::Str("slot1-temp".into())),
        ],
    )
    .unwrap();
    // Delta 2 reverts slot 1 back to its initial skeleton default ("init-1").
    hub.update_session("feed", &[("s1", ScalarValue::Str("init-1".into()))])
        .unwrap();

    // Feed deltas 1..=2 to Subscriber B, then let B disconnect while 198 more deltas roll the ring!
    let mut host_b = WidgetHost::new(911);
    let mut remote_b = RemoteRegion::new(SubArenaId(2), digest, [], []);
    let sub_b_init = hub.subscribe("feed", None, None, 0);
    remote_b.begin_push_connection(1, sub_b_init.epoch).unwrap();
    for f in &sub_b_init.catchup_frames {
        remote_b
            .feed_push_chunk(&mut host_b.session, &mut host_b.arenas, 1, f)
            .unwrap();
    }
    drop(sub_b_init);
    assert_eq!(remote_b.resume_cursor(), (true, epoch, skel_id, 2));

    // Drain deltas 1..=2 on A, then drive deltas 3..=200 across slots 2..80 (overflowing 64-entry ring).
    while let Ok(msg) = sub_a.rx.try_recv() {
        remote_a
            .feed_push_chunk(&mut host_a.session, &mut host_a.arenas, 1, &msg)
            .unwrap();
    }
    for step in 3..=200u64 {
        let slot_idx = 2 + (step as usize % 78);
        let slot_name = format!("s{slot_idx}");
        hub.update_session(
            "feed",
            &[(&slot_name, ScalarValue::Str(format!("v{step}-s{slot_idx}")))],
        )
        .unwrap();
        while let Ok(msg) = sub_a.rx.try_recv() {
            remote_a
                .feed_push_chunk(&mut host_a.session, &mut host_a.arenas, 1, &msg)
                .unwrap();
        }
    }
    assert_eq!(remote_a.resume_cursor(), (true, epoch, skel_id, 200));

    // Subscriber B reconnects with stale cursor (epoch, skel_id, seq=2) behind the 64-entry ring!
    // Must receive cold checkpoint (> 64 non-default slots split into multi-chunk SlotDeltas + Done)
    // and converge to the exact 80-slot visible state of live Subscriber A!
    let sub_b_resync = hub.subscribe("feed", Some(epoch), Some(skel_id), 2);
    assert!(
        sub_b_resync.catchup_frames.len() >= 5,
        "expected Init + Skeleton + >=2 checkpoint SlotDeltas + Done, got {}",
        sub_b_resync.catchup_frames.len()
    );

    // Seeded interruption: feed only Init + Skeleton + first checkpoint delta (WITHOUT Done) to B;
    // B's committed cursor & visible texts MUST stay at rev 2 until Done arrives!
    remote_b
        .begin_push_connection(2, sub_b_resync.epoch)
        .unwrap();
    for partial in &sub_b_resync.catchup_frames[..3] {
        let (applied, _) = remote_b
            .feed_push_chunk(&mut host_b.session, &mut host_b.arenas, 2, partial)
            .unwrap();
        assert_eq!(
            applied, 0,
            "staged cold checkpoint must not commit before Done"
        );
    }
    assert_eq!(
        remote_b.resume_cursor(),
        (true, epoch, skel_id, 2),
        "interrupted cold checkpoint must not advance committed cursor"
    );

    // Now reconnect B cleanly on stream 3 and deliver all cold checkpoint frames through Done.
    let sub_b_full = hub.subscribe("feed", Some(epoch), Some(skel_id), 2);
    remote_b.begin_push_connection(3, sub_b_full.epoch).unwrap();
    let mut total_applied = 0usize;
    for chunk in &sub_b_full.catchup_frames {
        let (applied, _) = remote_b
            .feed_push_chunk(&mut host_b.session, &mut host_b.arenas, 3, chunk)
            .unwrap();
        total_applied += applied;
    }
    assert!(total_applied >= 1);
    assert_eq!(remote_b.resume_cursor(), (true, epoch, skel_id, 200));
    assert_eq!(
        remote_b.visible_texts(),
        remote_a.visible_texts(),
        "ring-rollover cold resync must match live subscriber across all 80 slots (including delta 1 & reverted slot 1)"
    );
    assert!(remote_b
        .visible_texts()
        .contains(&"slot0-from-delta-1".to_string()));
    assert!(remote_b.visible_texts().contains(&"init-1".to_string()));

    // Seeded u64::MAX cursor overflow probe: must not panic or wrap; returns full cold checkpoint.
    let sub_max = hub.subscribe("feed", Some(epoch), Some(skel_id), u64::MAX);
    assert!(sub_max.catchup_frames.len() >= 5);

    // Seeded server restart (fresh PushHub with new epoch, same skeleton_id & lower seq=1):
    // client's old (epoch1, skel_id, seq=200) MUST NOT suppress updates from restarted server!
    let hub2 = PushHub::with_epoch(0xABCD_9999);
    let mut fresh_session = ScreenSession::new(compiled);
    fresh_session
        .diff(&[("s0", ScalarValue::Str("after-restart-v1".into()))])
        .unwrap();
    let epoch2 = hub2.attach_session("feed", fresh_session);
    assert_ne!(epoch2, epoch);
    let sub_restart = hub2.subscribe("feed", Some(epoch), Some(skel_id), 200);
    assert!(sub_restart.catchup_frames.len() >= 4);
    remote_b
        .begin_push_connection(4, sub_restart.epoch)
        .unwrap();
    for chunk in &sub_restart.catchup_frames {
        remote_b
            .feed_push_chunk(&mut host_b.session, &mut host_b.arenas, 4, chunk)
            .unwrap();
    }
    assert_eq!(remote_b.resume_cursor(), (true, epoch2, skel_id, 1));
    assert!(remote_b
        .visible_texts()
        .contains(&"after-restart-v1".to_string()));
}

#[test]
fn seeded_missed_delta_action_response_and_legacy_republish_epoch_rotation_hold() {
    use exact_sdui_server::{PushHub, ScreenNode, ScreenSession, ScreenTemplate, StyleSpec};
    use exact_sdui_wire::ScalarValue;

    let digest = 0x1222_BEEFu64;
    let mut tpl = ScreenTemplate::new("replay-screen", "Replay", digest);
    tpl.column(StyleSpec::default(), |col| {
        col.slot_text("slot_a", StyleSpec::default(), "A0");
        col.slot_text("slot_b", StyleSpec::default(), "B0");
    });
    let compiled = tpl.compile(1).unwrap();
    let skel_id = compiled.skeleton_id;

    let hub = PushHub::with_epoch(0x7777);
    let epoch = hub.attach_session("main", ScreenSession::new(compiled.clone()));

    // Client starts at (epoch, skel_id, seq=0).
    let mut host = WidgetHost::new(922);
    let mut remote = RemoteRegion::new(SubArenaId(1), digest, [], []);
    let (_, init_stream) = hub
        .snapshot_stream_for_channel("main", None, None, None, None)
        .unwrap();
    remote
        .feed_stream_bytes(&mut host.session, &mut host.arenas, 1, &init_stream)
        .unwrap();
    assert_eq!(remote.resume_cursor(), (true, 0, skel_id, 0));

    // Another client updates slot_a -> "A1" (seq=1) while our client is offline.
    hub.update_session("main", &[("slot_a", ScalarValue::Str("A1".into()))])
        .unwrap();
    // Now our client (still at last_seq=0!) sends an action updating slot_b -> "B2" (seq=2).
    let (_, delta2) = hub
        .update_session("main", &[("slot_b", ScalarValue::Str("B2".into()))])
        .unwrap();
    let delta2_bytes = delta2.map(|(_, d)| d);
    let (resp_epoch, action_stream) = hub
        .snapshot_stream_for_channel(
            "main",
            Some(epoch),
            Some(skel_id),
            Some(0),
            delta2_bytes.as_deref(),
        )
        .unwrap();
    assert_eq!(resp_epoch, epoch);
    // Because client_last_seq (0) != latest_seq - 1 (1), server MUST return full checkpoint
    // containing BOTH A1 and B2 rather than jumping seq 0 -> 2 and dropping A1!
    remote
        .feed_stream_bytes(&mut host.session, &mut host.arenas, 2, &action_stream)
        .unwrap();
    let texts = remote.visible_texts();
    assert!(
        texts.contains(&"A1".to_string()),
        "missed slot_a=A1 must be present: {texts:?}"
    );
    assert!(
        texts.contains(&"B2".to_string()),
        "action slot_b=B2 must be present: {texts:?}"
    );
    assert_eq!(remote.resume_cursor().3, 2);

    // When client IS caught up at seq=2 and triggers seq=3, 1-delta shortcut fires cleanly!
    let (_, delta3) = hub
        .update_session("main", &[("slot_b", ScalarValue::Str("B3".into()))])
        .unwrap();
    let delta3_bytes = delta3.map(|(_, d)| d);
    let (_, fast_stream) = hub
        .snapshot_stream_for_channel(
            "main",
            Some(epoch),
            Some(skel_id),
            Some(2),
            delta3_bytes.as_deref(),
        )
        .unwrap();
    assert!(
        fast_stream.len() < action_stream.len(),
        "caught-up client must receive compact single-delta stream"
    );
    remote
        .feed_stream_bytes(&mut host.session, &mut host.arenas, 3, &fast_stream)
        .unwrap();
    assert!(remote.visible_texts().contains(&"A1".to_string()));
    assert!(remote.visible_texts().contains(&"B3".to_string()));
    assert_eq!(remote.resume_cursor().3, 3);

    // Legacy publish_skeleton republishing the same skeleton_id MUST rotate channel epoch!
    let legacy_hub = PushHub::with_epoch(0x4444);
    legacy_hub.publish_skeleton(
        "leg",
        skel_id,
        0,
        &compiled.init_bytes,
        &compiled.skeleton_bytes,
    );
    let ep1 = legacy_hub.channel_epoch("leg");
    let d1 =
        ScreenBuilder::encode_slot_delta(skel_id, 1, vec![(1, ScalarValue::Str("OldInc".into()))]);
    assert!(legacy_hub.publish_delta("leg", skel_id, 1, &d1));
    // Republish same skeleton_id (restarting seq at 0): epoch must rotate!
    legacy_hub.publish_skeleton(
        "leg",
        skel_id,
        0,
        &compiled.init_bytes,
        &compiled.skeleton_bytes,
    );
    let ep2 = legacy_hub.channel_epoch("leg");
    assert_ne!(
        ep1, ep2,
        "legacy publish_skeleton must rotate channel epoch"
    );
    let d1_new =
        ScreenBuilder::encode_slot_delta(skel_id, 1, vec![(1, ScalarValue::Str("NewInc".into()))]);
    assert!(legacy_hub.publish_delta("leg", skel_id, 1, &d1_new));
    // Old client presenting (ep1, skel_id, seq=1) must receive full cold catchup with NewInc!
    let sub_old = legacy_hub.subscribe("leg", Some(ep1), Some(skel_id), 1);
    assert_eq!(sub_old.epoch, ep2);
    assert!(
        sub_old.catchup_frames.len() >= 4,
        "stale legacy epoch cursor must trigger full cold catchup"
    );
    let _ = ScreenNode::Text {
        slot: None,
        style: StyleSpec::default(),
        text: String::new(),
    };
}

#[test]
fn seeded_template_depth_cap_and_codegen_escaping_dedup() {
    use exact_sdui_server::{ScreenNode, ScreenTemplate, StyleSpec};

    // Deeply nested ScreenTemplate (> 32 levels) fails closed with DEPTH_EXCEEDED without stack overflow.
    let mut deep = ScreenNode::Text {
        slot: None,
        style: StyleSpec::default(),
        text: "leaf".into(),
    };
    for _ in 0..40 {
        deep = ScreenNode::Column {
            style: StyleSpec::default(),
            children: vec![deep],
        };
    }
    let err = ScreenTemplate::from_root("deep", "Deep", 0, deep)
        .compile(1)
        .expect_err("depth > 32 must be refused");
    assert_eq!(err.code, "DEPTH_EXCEEDED");

    // Escaping + colliding slot/action/component names emit valid, non-colliding Rust and TS.
    let mut tmpl = ScreenTemplate::new("esc", "Esc", 0);
    tmpl.column(StyleSpec::default(), |c| {
        c.slot_text("foo-bar", StyleSpec::default(), "a");
        c.slot_text("foo_bar", StyleSpec::default(), "b");
        c.slot_text("bad\"\\n\nname", StyleSpec::default(), "c");
    });
    let compiled = tmpl.compile(1).unwrap();
    let rust_consts = compiled.generate_rust_slot_constants();
    assert!(rust_consts.contains("pub const SLOT_FOO_BAR: &str = \"foo-bar\";"));
    assert!(rust_consts.contains("pub const SLOT_FOO_BAR_2: &str = \"foo_bar\";"));
    assert!(rust_consts.contains("\"bad\\\"\\\\n\\nname\""));
    assert!(!rust_consts.contains("bad\"\\n\nname"));

    let manifest = EnvelopeManifest {
        linked_primitives: vec!["column".into()],
        forma_tokens: vec!["tok\"\\x\ny".into()],
        components: vec![
            ComponentSignature {
                name: "foo-bar".into(),
                props: vec![("bad\"key".into(), "string".into())],
                slots: vec!["s\"1\n2".into()],
                schema_hash: 1,
            },
            ComponentSignature {
                name: "foo_bar".into(),
                props: vec![],
                slots: vec![],
                schema_hash: 2,
            },
        ],
        server_actions: vec!["act\"\\\n1".into()],
        server_action_params: Default::default(),
    };
    let ts = manifest.generate_typescript_sdk_with_slots(Some(&compiled.slots));
    assert!(ts.contains("export interface foo_barProps"));
    assert!(ts.contains("export interface foo_bar_2Props"));
    assert!(ts.contains("export function islandfoo_bar("));
    assert!(ts.contains("export function islandfoo_bar_2("));
    assert!(ts.contains("componentId: \"foo-bar\""));
    assert!(ts.contains("\"bad\\\"key\": string"));
    assert!(ts.contains("\"act\\\"\\\\\\n1\""));
    assert!(ts.contains("\"tok\\\"\\\\x\\ny\""));
    assert!(ts.contains("\"bad\\\"\\\\n\\nname\""));
}
