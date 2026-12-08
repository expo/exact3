#![cfg(feature = "delivery")]

use exact_android_session::delivery::{
    AndroidDeliveryHost, BootstrapTrust, HostConfig, SignedUpdateBundle, SignedUpdateMetadata,
};
use exact_android_session::{app_create, session_create, session_destroy, session_drain, App};
use exact_core_plan::Links;
use exact_delivery::{
    encode_hex, ActiveRelease, BinaryEnvelope, Blob, BootId, BundleManifest, PriorTermination,
    Schema,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DOMAIN: &str = "app.exact.android";
const CHANNEL: &str = "prod";
const TARGET: &str = "android-arm64";

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

struct Keys {
    root: Ed25519KeyPair,
    targets: Ed25519KeyPair,
    timestamp: Ed25519KeyPair,
}

impl Keys {
    fn generate() -> Self {
        let mk = |seed: u8| Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        Self {
            root: mk(41),
            targets: mk(42),
            timestamp: mk(43),
        }
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn key_id(pair: &Ed25519KeyPair) -> String {
    encode_hex(sha256(pair.public_key().as_ref()))
}

fn sign_envelope(payload: &str, signer: &Ed25519KeyPair) -> String {
    let sig = signer.sign(payload.as_bytes());
    format!(
        "{payload}\n---\nsig {} {}\n",
        key_id(signer),
        hex_bytes(sig.as_ref())
    )
}

/// Keeps the 64-hex `key_id` intact and flips one hex nibble in the 128-hex signature.
fn flip_signature_nibble(envelope: &str) -> String {
    let (payload, sig_block) = envelope.split_once("\n---\n").unwrap();
    let mut parts = sig_block.trim().split(' ');
    let tag = parts.next().unwrap();
    let kid = parts.next().unwrap();
    let sig_hex = parts.next().unwrap();
    assert_eq!(tag, "sig");
    assert_eq!(kid.len(), 64);
    assert_eq!(sig_hex.len(), 128);
    let flipped = if sig_hex.starts_with('0') { '1' } else { '0' };
    format!("{payload}\n---\nsig {kid} {flipped}{}\n", &sig_hex[1..])
}

fn build_root(keys: &Keys, version: u64, issued_at: u64) -> String {
    let rk = format!(
        "{} {}",
        key_id(&keys.root),
        hex_bytes(keys.root.public_key().as_ref())
    );
    let tk = format!(
        "{} {}",
        key_id(&keys.targets),
        hex_bytes(keys.targets.public_key().as_ref())
    );
    let ts = format!(
        "{} {}",
        key_id(&keys.timestamp),
        hex_bytes(keys.timestamp.public_key().as_ref())
    );
    let body = format!(
        "exact-trust-v1:root\n\
         domain {DOMAIN}\n\
         channel {CHANNEL}\n\
         version {version}\n\
         issued_at {issued_at}\n\
         expires_at {}\n\
         freshness automated:86400\n\
         max_targets_validity 86400\n\
         root_threshold 1\n\
         root_keys 1\n\
         {rk}\n\
         targets_threshold 1\n\
         targets_keys 1\n\
         {tk}\n\
         timestamp_threshold 1\n\
         timestamp_keys 1\n\
         {ts}",
        issued_at + 86_400 * 90
    );
    sign_envelope(&body, &keys.root)
}

fn build_timestamp(keys: &Keys, sequence: u64, issued_at: u64, targets: &str) -> String {
    let targets_sha = encode_hex(sha256(targets.as_bytes()));
    let body = format!(
        "exact-trust-v1:timestamp\n\
         domain {DOMAIN}\n\
         channel {CHANNEL}\n\
         timestamp_seq {sequence}\n\
         issued_at {issued_at}\n\
         expires_at {}\n\
         targets_sequence {sequence}\n\
         targets_sha256 {targets_sha}",
        issued_at + 3_600
    );
    sign_envelope(&body, &keys.timestamp)
}

fn build_signed_bundle(
    keys: &Keys,
    sequence: u64,
    issued_at: u64,
    plan_bytes: &[u8],
) -> SignedUpdateBundle {
    let digest = sha256(plan_bytes);
    let mut assets = BTreeMap::new();
    assets.insert(
        "app.plan".to_string(),
        Blob {
            sha256: digest,
            bytes: plan_bytes.len() as u64,
        },
    );
    let manifest = BundleManifest {
        target: TARGET.to_string(),
        runtime_abi: 1,
        plan_format: 1,
        grants: BTreeSet::new(),
        linked_capabilities: BTreeSet::new(),
        schema: Schema {
            min_read: 1,
            max_read: 2,
            writes: 1,
        },
        assets,
    };
    let manifest_text = serde_json::to_string(&manifest).unwrap();
    let manifest_sha = encode_hex(sha256(manifest_text.as_bytes()));
    let targets_body = format!(
        "exact-trust-v1:targets\n\
         domain {DOMAIN}\n\
         channel {CHANNEL}\n\
         sequence {sequence}\n\
         issued_at {issued_at}\n\
         expires_at {}\n\
         target {TARGET}\n\
         commit {:040x}\n\
         manifest_sha256 {manifest_sha}\n\
         manifest_bytes {}",
        issued_at + 3_600,
        sequence,
        manifest_text.len()
    );
    let targets = sign_envelope(&targets_body, &keys.targets);
    let timestamp = build_timestamp(keys, sequence, issued_at, &targets);
    let mut blobs = BTreeMap::new();
    blobs.insert(encode_hex(digest), plan_bytes.to_vec());
    SignedUpdateBundle {
        root_chain: Vec::new(),
        timestamp: Some(timestamp),
        targets,
        manifest: manifest_text,
        blobs,
    }
}

fn make_config(embedded_dir: &Path, keys: &Keys, base_now: u64, embedded_plan: &[u8]) -> Vec<u8> {
    fs::create_dir_all(embedded_dir).unwrap();
    fs::write(embedded_dir.join("app.plan"), embedded_plan).unwrap();
    let mut embedded_assets = BTreeMap::new();
    embedded_assets.insert(
        "app.plan".to_string(),
        Blob {
            sha256: sha256(embedded_plan),
            bytes: embedded_plan.len() as u64,
        },
    );
    let cfg = HostConfig {
        store_root: PathBuf::from("delivery-store"),
        embedded_dir: embedded_dir.to_path_buf(),
        envelope: BinaryEnvelope {
            target: TARGET.to_string(),
            runtime_abi: 1,
            plan_format: 1,
            grants: BTreeSet::new(),
            linked_capabilities: BTreeSet::new(),
            min_schema_version: 1,
            embedded_bundle_id: "android-v1".to_string(),
            ..BinaryEnvelope::default()
        },
        embedded_schema: Schema {
            min_read: 1,
            max_read: 2,
            writes: 1,
        },
        embedded_assets,
        bootstrap: BootstrapTrust {
            domain: DOMAIN.to_string(),
            channel: CHANNEL.to_string(),
            root_version: 1,
            root_text: build_root(keys, 1, base_now),
            targets_seq_floor: 0,
            time_floor: base_now,
        },
        schema_version: 1,
    };
    serde_json::to_vec(&cfg).unwrap()
}

fn boot_and_verify_session_starts(app: &std::sync::Arc<exact_android_session::App>) {
    let mut session = session_create(
        app,
        Links {
            routes: None,
            data: None,
            fetches: None,
            ..exact_core_link::DYNAMIC
        },
        1,
        360.0,
        640.0,
        2.0,
        1.0,
        [0; 24],
        || {},
    )
    .expect("session starts from delivery app");
    let mut saw_revision = false;
    for _ in 0..40 {
        let drain = session_drain(&mut session).expect("session drains");
        if drain.revision.expect("no boot refusal").is_some() {
            saw_revision = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    session_destroy(&mut session).expect("session destroys cleanly");
    assert!(
        saw_revision,
        "Android session booted from delivery plan must publish a revision"
    );
}

struct Fixture {
    tmp: tempfile::TempDir,
    app: Arc<App>,
    cfg: Vec<u8>,
    keys: Keys,
    base_now: u64,
    plans: [Vec<u8>; 3],
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let files_dir = tmp.path().join("files");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&files_dir).unwrap();
    fs::create_dir_all(&cache_dir).unwrap();
    let plan = |text: &str| {
        contract::compile(&format!("component Hello\n  view\n    text \"{text}\"\n"))
            .unwrap()
            .encode()
    };
    let plans = [
        plan("android-v1"),
        plan("android-v2"),
        plan("android-v3-crash"),
    ];
    assert_ne!(plans[0], plans[1]);
    let app = app_create(&plans[0], files_dir, cache_dir).unwrap();
    let keys = Keys::generate();
    let base_now = current_unix_secs() - 120;
    let cfg = make_config(&tmp.path().join("embedded"), &keys, base_now, &plans[0]);
    Fixture {
        tmp,
        app,
        cfg,
        keys,
        base_now,
        plans,
    }
}

/// Stages `bundle` through the streaming path from a background thread: metadata first, then
/// each missing blob from a downloaded file, then activation at the host clock.
fn stream_update(
    host: &Arc<AndroidDeliveryHost>,
    bundle: &SignedUpdateBundle,
    now: u64,
    dir: &Path,
) {
    let metadata = serde_json::to_vec(&SignedUpdateMetadata {
        root_chain: bundle.root_chain.clone(),
        timestamp: bundle.timestamp.clone(),
        targets: bundle.targets.clone(),
        manifest: bundle.manifest.clone(),
    })
    .unwrap();
    let blobs = bundle.blobs.clone();
    let (host, dir) = (Arc::clone(host), dir.to_path_buf());
    let caller = thread::current().id();
    thread::spawn(move || {
        assert_ne!(thread::current().id(), caller);
        let reply = host.stage_metadata_json(&metadata, now).unwrap();
        let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
        let sequence = reply["sequence"].as_u64().unwrap();
        let manifest = reply["manifest_sha256"].as_str().unwrap();
        for missing in reply["missing_blobs"].as_array().unwrap() {
            let digest = missing["sha256"].as_str().unwrap();
            let download = dir.join(format!("{digest}.part"));
            fs::write(&download, &blobs[digest]).unwrap();
            host.stage_blob_file(sequence, manifest, digest, download.clone())
                .unwrap();
            fs::remove_file(download).unwrap();
        }
        host.activate(sequence, manifest).unwrap();
    })
    .join()
    .expect("a background thread stages and activates");
}

/// With v2 active, one boot crashes before first pixel and the OS kills the next one; returns
/// the launch after the kill, opened with what the host reports about that killed boot.
fn launch_after_a_crash_and_an_os_kill(
    fx: &Fixture,
    prior: impl FnOnce(BootId) -> PriorTermination,
) -> AndroidDeliveryHost {
    let crashed = fx.app.open_delivery(&fx.cfg).expect("launch v2");
    assert!(matches!(crashed.active_release(), ActiveRelease::Staged(id) if id.sequence == 2));
    crashed.abandon().unwrap();
    let killed = fx
        .app
        .open_delivery(&fx.cfg)
        .expect("relaunch v2 after a crash");
    assert!(
        matches!(killed.active_release(), ActiveRelease::Staged(id) if id.sequence == 2),
        "one abnormal exit keeps the staged release"
    );
    let id = killed.boot_id().expect("staged v2 boot_id");
    killed.abandon().unwrap();
    fx.app
        .open_delivery_with_prior(&fx.cfg, prior(id))
        .expect("relaunch after the OS kill")
}

fn activate_v2(fx: &Fixture) {
    let host = Arc::new(fx.app.open_delivery(&fx.cfg).expect("open delivery"));
    let v2 = build_signed_bundle(&fx.keys, 2, fx.base_now + 20, &fx.plans[1]);
    stream_update(&host, &v2, fx.base_now + 20, fx.tmp.path());
}

/// A clock that reads `valid` while the recovery's pin is free and `expired` once it is held:
/// activation pins the recovery while it verifies it, and holds the pin until it commits.
/// `pinned` records that the clock was read with the pin held.
fn recovery_clock(
    pin: &Path,
    valid: u64,
    expired: u64,
    pinned: &Arc<AtomicBool>,
) -> impl FnOnce() -> Option<u64> + Send + 'static {
    let (pin, pinned) = (pin.to_path_buf(), pinned.clone());
    move || {
        let held = fs::File::open(&pin).unwrap().try_lock().is_err();
        pinned.store(held, Ordering::SeqCst);
        Some(if held { expired } else { valid })
    }
}

/// Metadata valid when the host is called that expires while activation verifies the
/// recovery is refused, and the healthy release stays selected: both activation paths read
/// the clock on the worker when activation asks for it, after the recovery is verified.
#[test]
fn metadata_expiring_during_recovery_verification_is_refused_at_activation() {
    let fx = fixture();
    let now = current_unix_secs();
    let launch = |expected: u64| {
        let host = fx.app.open_delivery(&fx.cfg).expect("open delivery");
        assert!(
            matches!(host.active_release(), ActiveRelease::Staged(id) if id.sequence == expected)
        );
        host
    };
    // v2 becomes the healthy release a candidate falls back to.
    let v2 = build_signed_bundle(&fx.keys, 2, now - 60, &fx.plans[1]);
    let pin = fx
        .app
        .files_dir()
        .join("delivery-store/releases")
        .join(encode_hex(sha256(v2.manifest.as_bytes())))
        .join("pin");
    fx.app
        .open_delivery(&fx.cfg)
        .expect("open delivery")
        .apply_update_json(&serde_json::to_vec(&v2).unwrap(), now)
        .unwrap();
    let v3 = build_signed_bundle(&fx.keys, 3, now - 30, &fx.plans[2]);
    let v3_json = serde_json::to_vec(&v3).unwrap();
    let (valid, expired) = (now - 30 + 3_590, now - 30 + 3_610);
    let pinned = Arc::new(AtomicBool::new(false));
    {
        let host = launch(2);
        host.mark_first_pixel(1_000).unwrap();
        host.mark_healthy(31_000).unwrap();
        // Suspending drops this launch's pin on v2: only activation's recovery pin holds it.
        host.suspend().unwrap();
        let metadata = serde_json::to_vec(&SignedUpdateMetadata {
            root_chain: v3.root_chain.clone(),
            timestamp: v3.timestamp.clone(),
            targets: v3.targets.clone(),
            manifest: v3.manifest.clone(),
        })
        .unwrap();
        let reply: serde_json::Value =
            serde_json::from_str(&host.stage_metadata_json(&metadata, now).unwrap()).unwrap();
        let sequence = reply["sequence"].as_u64().unwrap();
        let manifest = reply["manifest_sha256"].as_str().unwrap();
        for missing in reply["missing_blobs"].as_array().unwrap() {
            let digest = missing["sha256"].as_str().unwrap();
            let download = fx.tmp.path().join(format!("{digest}.part"));
            fs::write(&download, &v3.blobs[digest]).unwrap();
            host.stage_blob_file(sequence, manifest, digest, download)
                .unwrap();
        }
        let clock = recovery_clock(&pin, valid, expired, &pinned);
        let streamed = host
            .activate_with_clock(sequence, manifest, clock)
            .unwrap_err();
        assert!(streamed.contains("Expired"), "{streamed}");
        assert!(
            pinned.swap(false, Ordering::SeqCst),
            "read with the recovery pinned"
        );

        let clock = recovery_clock(&pin, valid, expired, &pinned);
        let inline = host
            .apply_update_json_with_clock(&v3_json, now, clock)
            .unwrap_err();
        assert!(inline.contains("Expired"), "{inline}");
        assert!(
            pinned.load(Ordering::SeqCst),
            "read with the recovery pinned"
        );
    }
    let host = launch(2);
    host.suspend().unwrap();
    host.apply_update_json_with_clock(&v3_json, now, move || Some(valid))
        .unwrap();
    drop(host);
    launch(3);
}

#[test]
fn seeded_ignoring_os_termination_after_one_crash_demotes() {
    let fx = fixture();
    activate_v2(&fx);
    let host = launch_after_a_crash_and_an_os_kill(&fx, |_| PriorTermination::Unknown);
    assert_eq!(
        host.active_release(),
        ActiveRelease::Embedded,
        "counting the killed boot as a second abnormal exit demotes v2"
    );
}

#[test]
fn android_delivery_host_executes_v2_plan_runs_off_ui_thread_and_rolls_back_via_crash_marker() {
    let fx = fixture();
    let (app, cfg, keys, base_now) = (&fx.app, &fx.cfg, &fx.keys, fx.base_now);
    let [plan_v1, plan_v2, plan_v3] = &fx.plans;
    let files_dir = app.files_dir().to_path_buf();

    // 1. Boot embedded, verify off-UI worker thread, refuse forged signature + bundle.now + clock=0,
    //    then stream v2 from a background thread.
    {
        let host = Arc::new(app.open_delivery(cfg).expect("open delivery"));
        assert_ne!(
            host.worker_thread_id().unwrap(),
            thread::current().id(),
            "AndroidDeliveryHost must execute off the caller/UI thread"
        );
        assert_eq!(host.active_release(), ActiveRelease::Embedded);
        assert_eq!(&host.open_asset("app.plan").unwrap(), plan_v1);
        assert!(files_dir.join("delivery-store").is_dir());

        // W1 seeded refusal: genuine forged Ed25519 signature (key_id intact, 1 signature nibble flipped, valid matching timestamp).
        let raw_forged = build_signed_bundle(keys, 2, base_now + 10, plan_v2);
        let forged_targets = flip_signature_nibble(&raw_forged.targets);
        let forged = SignedUpdateBundle {
            root_chain: raw_forged.root_chain,
            timestamp: Some(build_timestamp(keys, 2, base_now + 10, &forged_targets)),
            targets: forged_targets,
            manifest: raw_forged.manifest,
            blobs: raw_forged.blobs,
        };
        let err = host
            .apply_update_json(&serde_json::to_vec(&forged).unwrap(), base_now + 10)
            .expect_err("forged Ed25519 signature must be refused");
        assert!(
            err.contains("InsufficientSignatures"),
            "expected InsufficientSignatures refusal, got: {err}"
        );

        // Attacker-supplied bundle.now and zero host clock must be refused.
        let v2 = build_signed_bundle(keys, 2, base_now + 20, plan_v2);
        let mut with_now: serde_json::Value = serde_json::to_value(&v2).unwrap();
        with_now["now"] = serde_json::json!(base_now + 20);
        assert!(host
            .apply_update_json(&serde_json::to_vec(&with_now).unwrap(), base_now + 20)
            .is_err());
        assert!(host
            .apply_update_json(&serde_json::to_vec(&v2).unwrap(), 0)
            .is_err());

        stream_update(&host, &v2, base_now + 20, fx.tmp.path());
    }

    // 2. One crash before first pixel, then an OS kill of the next boot: the kill is not a
    //    second abnormal exit, so v2 stays; then boot a real Android Session on the v2 plan.
    {
        let host = launch_after_a_crash_and_an_os_kill(&fx, PriorTermination::OsTermination);
        assert!(
            matches!(host.active_release(), ActiveRelease::Staged(id) if id.sequence == 2),
            "an OS kill of the matching boot must not count as a second abnormal exit"
        );
        let active_app = app
            .open_active_delivery_app(&host, "app.plan")
            .expect("open v2 App from active delivery generation");
        assert_eq!(&active_app.plan().encode(), plan_v2);
        boot_and_verify_session_starts(&active_app);

        host.mark_first_pixel(1_000).unwrap();
        assert!(host.mark_healthy(10_000).is_err());
        host.mark_healthy(31_000).unwrap();

        let downgrade = build_signed_bundle(keys, 1, base_now + 30, plan_v1);
        assert!(host
            .apply_update_json(&serde_json::to_vec(&downgrade).unwrap(), base_now + 30)
            .is_err());

        let v3 = build_signed_bundle(keys, 3, base_now + 40, plan_v3);
        host.apply_update_json(&serde_json::to_vec(&v3).unwrap(), base_now + 40)
            .expect("activate v3");
    }

    // 3. Crash-loop v3 twice inside 30s stability window: the marker is armed as soon as open
    //    returns, and another thread writes it while the worker serves first pixel.
    for _ in 0..2 {
        let host = Arc::new(app.open_delivery(cfg).expect("launch v3"));
        assert!(matches!(host.active_release(), ActiveRelease::Staged(id) if id.sequence == 3));
        assert!(
            host.mark_crash_marker(500),
            "the crash marker is armed when open returns"
        );
        host.mark_first_pixel(1_000).unwrap();
        let marker = Arc::clone(&host);
        assert!(thread::spawn(move || marker.mark_crash_marker(2_500))
            .join()
            .unwrap());
        host.abandon().unwrap();
    }

    let recovered = app.open_delivery(cfg).expect("recovered launch");
    assert!(matches!(recovered.active_release(), ActiveRelease::Staged(id) if id.sequence == 2));
    let recovered_app = app
        .open_active_delivery_app(&recovered, "app.plan")
        .expect("open recovered v2 App");
    assert_eq!(&recovered_app.plan().encode(), plan_v2);
    boot_and_verify_session_starts(&recovered_app);
    recovered.mark_clean_exit().unwrap();
}

#[test]
fn ota_open_refuses_unverified_plan_and_baked_aot_codec_fails_closed() {
    use exact_android_session::app_create_ota_with;
    use exact_core_plan::PlanCodec;
    use exact_plan::asm::Asm;
    use exact_plan::{ActionsRow, Code, Opcode, ParamsRange, Plan, StrId, WritesRange};

    let tmp = tempfile::tempdir().unwrap();
    let files = tmp.path().join("files");
    let cache = tmp.path().join("cache");

    // 1. Crafted plan with stack underflow passes `Plan::decode` but MUST fail `app_create_ota_with`!
    let mut bad_plan = Plan::default();
    bad_plan.seed_generic_stacks();
    bad_plan.strings.push("bad".to_owned());
    let bad_code = vec![Opcode::Pop as u8, Opcode::Return as u8];
    let code = Code {
        offset: bad_plan.code.len() as u32,
        len: bad_code.len() as u32,
    };
    bad_plan.code.to_mut().extend_from_slice(&bad_code);
    bad_plan.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: code,
    });
    let bad_bytes = bad_plan.encode();
    assert!(
        Plan::decode(&bad_bytes).is_ok(),
        "sanity: crafted stack-underflow plan decodes structurally"
    );
    let err = app_create_ota_with(&bad_bytes, files.clone(), cache.clone(), PlanCodec::DYNAMIC)
        .err()
        .expect("OTA loader must refuse plan failing VerifiedPlan::verify");
    assert!(
        err.to_string().contains("OTA plan verification failed"),
        "unexpected error: {err}"
    );

    // 2. Wiring baked AOT `PlanCodec::admitted()` into `app_create_ota_with` MUST fail closed!
    let mut good_plan = Plan::default();
    good_plan.seed_generic_stacks();
    good_plan.strings.push("good".to_owned());
    let mut asm = Asm::new();
    asm.simple(Opcode::Unit);
    let good_raw = asm.finish();
    let good_code = Code {
        offset: good_plan.code.len() as u32,
        len: good_raw.len() as u32,
    };
    good_plan.code.to_mut().extend_from_slice(&good_raw);
    good_plan.actions.push(ActionsRow {
        name: StrId(0),
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: good_code,
    });
    let good_bytes = good_plan.encode();
    let aot_codec = PlanCodec::admitted::<{ exact_plan::table_id::ALL_MASK }>();
    let err = app_create_ota_with(&good_bytes, files, cache, aot_codec)
        .err()
        .expect("baked AOT PlanCodec without ota_verify must fail closed on OTA path");
    assert!(
        err.to_string().contains("has no on-device verifier"),
        "unexpected error: {err}"
    );
}
