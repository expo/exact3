//! End-to-end verification for:
//! 1. Shipping consumer `apps/notes/assistant.contract` (`source/resource ... as remote X3RS`,
//!    `<remote-surface>`, `<widget-surface>`, HTTPS + `Accept: application/vnd.exact.x3rs+bin`).
//! 2. Contract W1 refusals (`as remote X3WD` and non-HTTPS remote URLs refused).
//! 3. Full Notes Assistant streaming pipeline through the session-owned C-ABI FFI (`exact_sdui_*`)
//!    into Android HWUI `HwuiVectorScene::decode`, Client `ComponentDef` island preservation across
//!    `X3RS` refreshes, cross-profile FFI refusals, and Tier 2b detent sheet lifecycle.

use exact_android_session::runtime_vector::HwuiVectorScene;
use exact_markdown::{segments_with_fences, Segment};
use exact_sdui_host::ffi::{
    exact_sdui_copy_last_texts_json, exact_sdui_copy_projected_scene_json,
    exact_sdui_deliver_x3rs_frame, exact_sdui_dismiss_artifact_sheet, exact_sdui_host_create,
    exact_sdui_host_destroy, exact_sdui_mount_x3wd_widget, exact_sdui_open_artifact_sheet,
    exact_sdui_register_action, exact_sdui_register_component, exact_sdui_remote_get_island_number,
    exact_sdui_remote_set_island_number, exact_sdui_widget_lower_chart,
    exact_sdui_widget_set_number_cell, SDUI_ERR_INVALID_ARG, SDUI_ERR_PROFILE_MISMATCH, SDUI_OK,
};
use exact_sdui_server::{EnvelopeManifest, JsonlCompiler, ScreenBuilder};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn read_last_texts(host: *const exact_sdui_host::ffi::ExactSduiHost) -> Vec<String> {
    let mut cap = 8192usize;
    let mut buf = vec![0u8; cap];
    let mut len = 0usize;
    let rc = unsafe { exact_sdui_copy_last_texts_json(host, buf.as_mut_ptr(), cap, &mut len) };
    assert_eq!(rc, SDUI_OK);
    cap = len;
    buf.truncate(cap);
    serde_json::from_slice(&buf).expect("valid JSON string array")
}

#[test]
fn notes_assistant_contract_compiles_with_x3rs_accept_header_and_surface_views() {
    let path = repo_root().join("apps/notes/assistant.contract");
    let plan = contract::compile_path(&path)
        .unwrap_or_else(|e| panic!("apps/notes/assistant.contract failed to compile: {e}"));

    let feed = plan
        .fetch_named("assistantFeed")
        .expect("assistantFeed fetch row emitted in plan");
    let headers: Vec<(&str, &str)> = plan.fetch_parts(feed.headers).collect();
    assert!(
        headers.iter().any(
            |(k, v)| k.eq_ignore_ascii_case("Accept") && *v == "application/vnd.exact.x3rs+bin"
        ),
        "expected Accept: application/vnd.exact.x3rs+bin header, got {headers:?}"
    );
}

#[test]
fn seeded_contract_refuses_as_remote_x3wd_and_plaintext_http_remote_source() {
    let x3wd_src = r#"
source bad() as remote X3WD
  url "https://notes.example/bad"

component Main
  view
    text "ok"
"#;
    let err = contract::compile(x3wd_src).expect_err("as remote X3WD must be refused");
    assert_eq!(err.id, "syntax-remote-profile");

    let http_src = r#"
source insecure() as remote X3RS
  url "http://notes.example/screens/home"

component Main
  view
    text "ok"
"#;
    let err =
        contract::compile(http_src).expect_err("non-HTTPS remote X3RS source must be refused");
    assert_eq!(err.id, "source-remote-https");

    let loopback_src = r#"
source localDev() as remote X3RS
  url "http://127.0.0.1:8080/screens/home"

component Main
  resource home = localDev() as remote X3RS else empty() keep
  view
    remote-surface width="100%"
      text "ok"
"#;
    let plan = contract::compile(loopback_src).expect("loopback dev remote X3RS must compile");
    let row = plan.fetch_named("localDev").expect("localDev fetch row");
    assert!(plan
        .fetch_parts(row.headers)
        .any(|(k, v)| k == "Accept" && v == "application/vnd.exact.x3rs+bin"));
}

#[test]
fn notes_assistant_ffi_streams_x3wd_chart_and_x3rs_islands_end_to_end() {
    let assistant_markdown = concat!(
        "Here is your mortgage estimate:\n\n",
        "```x3wd\n",
        "{\"op\":\"init\",\"id\":\"notes-calc\",\"title\":\"Mortgage Estimate\"}\n",
        "{\"op\":\"cell\",\"id\":\"loan\",\"kind\":\"number\",\"value\":400000}\n",
        "{\"op\":\"cell\",\"id\":\"years\",\"kind\":\"number\",\"value\":30}\n",
        "{\"op\":\"calc\",\"id\":\"r\",\"expr\":\"0.065 / 12\"}\n",
        "{\"op\":\"calc\",\"id\":\"pmt\",\"expr\":\"loan * r * pow(1 + r, years * 12) / (pow(1 + r, years * 12) - 1)\"}\n",
        "{\"op\":\"series\",\"id\":\"amort\",\"var\":\"y\",\"from\":1,\"to\":\"years\",\"max\":60,\"x\":\"y\",\"y\":\"loan * (1 - y / years)\"}\n",
        "{\"op\":\"node\",\"id\":\"n1\",\"parent\":\"root\",\"kind\":\"slider\",\"cell\":\"loan\",\"min\":50000,\"max\":1000000,\"fmt\":\"USD\"}\n",
        "{\"op\":\"node\",\"id\":\"n2\",\"parent\":\"root\",\"kind\":\"kpi\",\"label\":\"Monthly\",\"ref\":\"pmt\",\"fmt\":\"USD\"}\n",
        "{\"op\":\"node\",\"id\":\"n3\",\"parent\":\"root\",\"kind\":\"chart\",\"mark\":\"area\",\"series\":\"amort\",\"fmt\":\"USD\"}\n",
        "{\"op\":\"done\"}\n",
        "```\n\n",
        "Drag the slider to explore different loan amounts.\n"
    );

    let segs = segments_with_fences(assistant_markdown, 0);
    let widget_body = segs
        .iter()
        .find_map(|s| match s {
            Segment::Widget { kind, body, closed } if *kind == "x3wd" && *closed => Some(*body),
            _ => None,
        })
        .expect("markdown splitter extracts closed x3wd widget segment");

    let (x3wd_frames, degraded) = JsonlCompiler::compile_document(widget_body).unwrap();
    assert_eq!(degraded, 0);
    let x3wd_skel = &x3wd_frames[x3wd_frames.len() - 2].bytes;

    let manifest = EnvelopeManifest {
        linked_primitives: vec!["column".into(), "text".into(), "button".into()],
        forma_tokens: vec!["surface.primary".into()],
        components: vec![],
        server_actions: vec!["save_note".into()],
        server_action_params: Default::default(),
        requires_component_frames: false,
    };
    let digest = manifest.envelope_digest();

    let mut sb1 = ScreenBuilder::new("notes-assistant-feed", "Assistant Feed", digest);
    let root1 = sb1.column(u16::MAX);
    let island1 = sb1.island(root1, "NoteComposer", "header", None);
    let _t1 = sb1.text(island1, "Recent Notes v1");
    let (_, x3rs_skel_v1) = sb1.encode_skeleton(1);

    let mut sb2 = ScreenBuilder::new("notes-assistant-feed", "Assistant Feed", digest);
    let root2 = sb2.column(u16::MAX);
    let island2 = sb2.island(root2, "NoteComposer", "header", None);
    let _t2 = sb2.text(island2, "Recent Notes v2");
    let (_, x3rs_skel_v2) = sb2.encode_skeleton(2);

    let host = exact_sdui_host_create(9001, digest, 844.0);
    assert!(!host.is_null());

    unsafe {
        let comp = b"NoteComposer";
        assert_eq!(
            exact_sdui_register_component(host, comp.as_ptr(), comp.len()),
            SDUI_OK
        );
        let act = b"save_note";
        assert_eq!(
            exact_sdui_register_action(host, act.as_ptr(), act.len()),
            SDUI_OK
        );

        // 1. Mount Sandboxed X3WD widget through C-ABI FFI.
        let fb = b"Mortgage Estimate fallback";
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                1,
                101,
                0xABCD,
                x3wd_skel.as_ptr(),
                x3wd_skel.len(),
                fb.as_ptr(),
                fb.len()
            ),
            SDUI_OK
        );
        let initial_texts = read_last_texts(host);
        assert!(initial_texts.iter().any(|t| t.contains("$2,528")));

        let mut scene_buf = vec![0u8; 16_384];
        let mut scene_len = 0usize;
        assert_eq!(
            exact_sdui_copy_projected_scene_json(
                host,
                scene_buf.as_mut_ptr(),
                scene_buf.len(),
                &mut scene_len
            ),
            SDUI_OK
        );
        let scene_json: serde_json::Value =
            serde_json::from_slice(&scene_buf[..scene_len]).expect("projected scene JSON");
        assert_eq!(scene_json["arenaId"], 1);
        let nodes = scene_json["nodes"].as_array().expect("nodes array");
        assert!(nodes
            .iter()
            .any(|n| n["tag"] == "slider" && n["boundCell"] == 0 && n["min"] == 50000.0));
        assert!(nodes
            .iter()
            .any(|n| n["tag"] == "kpi" && n["label"] == "Monthly"));
        assert!(nodes
            .iter()
            .any(|n| n["tag"] == "chart" && n["chart"]["mark"] == 2));

        // 2. Drag loan slider via FFI and verify instant reactive update.
        assert_eq!(
            exact_sdui_widget_set_number_cell(host, 1, 0, 600_000.0),
            SDUI_OK
        );
        let updated_texts = read_last_texts(host);
        assert!(updated_texts.iter().any(|t| t.contains("$3,792")));

        // 3. Lower chart vector wire via FFI and decode into Android HWUI VectorScene.
        let mut wire = vec![0u8; 65_536];
        let mut wire_len = 0usize;
        assert_eq!(
            exact_sdui_widget_lower_chart(
                host,
                1,
                0,
                320.0,
                180.0,
                wire.as_mut_ptr(),
                wire.len(),
                &mut wire_len
            ),
            SDUI_OK
        );
        wire.truncate(wire_len);
        let hwui = HwuiVectorScene::decode(
            &wire,
            0x2563_EB66,
            0x2563_EB00,
            "10.0|90.0|0|0|Y1\n160.0|45.0|0|15|Y15\n310.0|10.0|0|29|Y30\n",
            false,
        )
        .expect("HWUI VectorScene decodes FFI-lowered chart bytes");
        assert!(!hwui.ops.is_empty());
        assert_eq!(hwui.scrub_target(158.0).unwrap().label, "Y15");

        // 4. Mount FirstParty X3RS feed, mutate Client Island local state, refresh v2, verify preserved.
        assert_eq!(
            exact_sdui_deliver_x3rs_frame(host, 2, 1, x3rs_skel_v1.as_ptr(), x3rs_skel_v1.len()),
            SDUI_OK
        );
        let slot = b"header";
        let key = b"cursor_pos";
        assert_eq!(
            exact_sdui_remote_set_island_number(
                host,
                2,
                comp.as_ptr(),
                comp.len(),
                slot.as_ptr(),
                slot.len(),
                key.as_ptr(),
                key.len(),
                77.0
            ),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_deliver_x3rs_frame(host, 2, 1, x3rs_skel_v2.as_ptr(), x3rs_skel_v2.len()),
            SDUI_OK
        );
        let feed_texts = read_last_texts(host);
        assert!(feed_texts.iter().any(|t| t == "Recent Notes v2"));

        let mut preserved = 0.0f64;
        assert_eq!(
            exact_sdui_remote_get_island_number(
                host,
                2,
                comp.as_ptr(),
                comp.len(),
                slot.as_ptr(),
                slot.len(),
                key.as_ptr(),
                key.len(),
                &mut preserved
            ),
            SDUI_OK
        );
        assert_eq!(preserved, 77.0);

        // 5. Tier 2b artifact sheet lifecycle (open + dismiss).
        let art = b"artifact-42";
        assert_eq!(
            exact_sdui_open_artifact_sheet(host, art.as_ptr(), art.len(), false),
            SDUI_OK
        );
        assert_eq!(exact_sdui_dismiss_artifact_sheet(host), SDUI_OK);

        exact_sdui_host_destroy(host);
    }
}

#[test]
fn seeded_ffi_refuses_cross_profile_injection_and_null_pointers() {
    let (x3wd_frames, _) = JsonlCompiler::compile_document(
        "{\"op\":\"init\",\"id\":\"w\",\"title\":\"W\"}\n{\"op\":\"done\"}\n",
    )
    .unwrap();
    let x3wd_skel = &x3wd_frames[x3wd_frames.len() - 2].bytes;

    let mut sb = ScreenBuilder::new("s", "S", 123);
    let r = sb.column(u16::MAX);
    let _ = sb.text(r, "hi");
    let (_, x3rs_skel) = sb.encode_skeleton(1);

    let host = exact_sdui_host_create(9002, 123, 800.0);
    unsafe {
        // Cross-profile refusal: X3RS frame into X3WD mount MUST fail with SDUI_ERR_PROFILE_MISMATCH.
        let fb = b"fb";
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                1,
                1,
                1,
                x3rs_skel.as_ptr(),
                x3rs_skel.len(),
                fb.as_ptr(),
                fb.len()
            ),
            SDUI_ERR_PROFILE_MISMATCH
        );

        // Cross-profile refusal: X3WD frame into X3RS deliver MUST fail with SDUI_ERR_PROFILE_MISMATCH.
        assert_eq!(
            exact_sdui_deliver_x3rs_frame(host, 2, 1, x3wd_skel.as_ptr(), x3wd_skel.len()),
            SDUI_ERR_PROFILE_MISMATCH
        );

        // Null pointer safety.
        assert_eq!(
            exact_sdui_deliver_x3rs_frame(
                std::ptr::null_mut(),
                2,
                1,
                x3rs_skel.as_ptr(),
                x3rs_skel.len()
            ),
            SDUI_ERR_INVALID_ARG
        );
        exact_sdui_host_destroy(std::ptr::null_mut());
        exact_sdui_host_destroy(host);
    }
}
