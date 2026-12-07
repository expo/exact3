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
fn seeded_reorder_drop_cancel_credit_transport_and_profile_isolation_hold() {
    // Transport security (LLP 1193 D2): refuse plaintext remote HTTP in production.
    assert!(validate_first_party_url("https://app.example/screens/feed", false).is_ok());
    assert!(validate_first_party_url("wss://app.example/stream", false).is_ok());
    assert!(validate_first_party_url("http://app.example/screens/feed", false).is_err());
    assert!(validate_first_party_url("http://127.0.0.1:8080/feed", false).is_err());
    assert!(validate_first_party_url("http://127.0.0.1:8080/feed", true).is_ok());

    let digest = sample_manifest().envelope_digest();
    let mut b = ScreenBuilder::new("s", "S", digest);
    let root = b.column(u16::MAX);
    let slot = b.deferred_slot(root, "s0", "init");
    let btn = b.button_server_action(root, "Go", "save_note");
    let (skel_id, skel_bytes) = b.encode_skeleton(1);

    let mut session = CoreSession::new(403);
    let mut arenas = SubArenaTable::default();
    let mut region = RemoteRegion::new(SubArenaId(12), digest, [], ["save_note".to_string()]);
    region.credit = 1;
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

    // Credit exhausted (started with credit=1, consumed by d5): seq=6 must fail until credit granted!
    let d6 =
        ScreenBuilder::encode_slot_delta(skel_id, 6, vec![(slot, ScalarValue::Str("v6".into()))]);
    assert_eq!(
        region.deliver_frame(&mut session, &mut arenas, 1, &d6),
        Err(WireError::BudgetExceeded)
    );
    region.grant_credit(2);
    // Cancel stream 1 -> late frame on stream 1 is dropped cleanly without updating state.
    region.cancel_stream(1);
    let after_cancel = region
        .deliver_frame(&mut session, &mut arenas, 1, &d6)
        .unwrap();
    assert!(after_cancel.contains(&"v5".to_string()));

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

    // 1. Cold subscriber (no skeleton_id) gets full Init + Skeleton + 2 deltas.
    let sub_cold = hub.subscribe("feed", None, 0);
    assert_eq!(sub_cold.catchup_frames.len(), 4);

    let mut host = WidgetHost::new(901);
    let mut remote = RemoteRegion::new(SubArenaId(1), digest, [], []);
    for chunk in &sub_cold.catchup_frames {
        remote
            .feed_push_chunk(&mut host.session, &mut host.arenas, 1, chunk)
            .unwrap();
    }
    assert_eq!(remote.resume_cursor(), (Some(skel_id), 2));
    assert!(remote.visible_texts().contains(&"Rev 2".to_string()));

    // 2. Resuming subscriber at (skel_id, seq=1) gets ONLY delta seq=2 (1 frame, no Skeleton re-send!).
    let sub_resume = hub.subscribe("feed", Some(skel_id), 1);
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

    // 4. Duplicate replayed seq=3 is idempotently ignored without failing the stream.
    let (dup_applied, _) = remote
        .feed_push_chunk(&mut host.session, &mut host.arenas, 1, &live_msg)
        .unwrap();
    assert_eq!(dup_applied, 1);
    assert_eq!(remote.resume_cursor(), (Some(skel_id), 3));

    // 5. Seeded backpressure: unread subscriber saturating MAX_SUBSCRIBER_QUEUE is evicted cleanly.
    let _slow = hub.subscribe("feed", Some(skel_id), 3);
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
