#![cfg(all(feature = "delivery", feature = "ibex-carrier"))]

use exact_android_session::app_create;
use exact_android_session::delivery::{BootstrapTrust, HostConfig, SignedUpdateBundle};
use exact_delivery::{encode_hex, ActiveRelease, BinaryEnvelope, Blob, BundleManifest, Schema};
use exact_engine_api::Reply;
use exact_js_api::EngineConfig;
use exact_js_ibex_compile::compile_module;
use exact_plan::Value;
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const DOMAIN: &str = "app.exact.android";
const CHANNEL: &str = "prod";
const TARGET: &str = "android-arm64";

const CONTRACT_V1: &str = r#"
component AndroidDeliveryIbexV1
  state label = "notes"
  resource doubled = doubleLen(label) as shape number else empty()
  view
    text `LenV1: ${doubled}`
"#;

const CONTRACT_V2: &str = r#"
component AndroidDeliveryIbexV2
  state label = "notes"
  resource doubled = doubleLen(label) as shape number else empty()
  view
    text `LenV2: ${doubled}`
"#;

const CONTRACT_V3: &str = r#"
component AndroidDeliveryIbexV3
  state label = "notes"
  resource doubled = doubleLen(label) as shape number else empty()
  view
    text `LenV3: ${doubled}`
"#;

const MODULE_V1: &str = r#"
export function doubleLen(label: string): number {
  return label.length * 2;
}
"#;

const MODULE_V2: &str = r#"
export function doubleLen(label: string): number {
  return label.length * 3;
}
"#;

struct Keys {
    root: Ed25519KeyPair,
    targets: Ed25519KeyPair,
    timestamp: Ed25519KeyPair,
}

impl Keys {
    fn generate() -> Self {
        let mk = |seed: u8| Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        Self {
            root: mk(51),
            targets: mk(52),
            timestamp: mk(53),
        }
    }
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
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
    named_assets: &[(&str, &[u8])],
) -> SignedUpdateBundle {
    let mut assets = BTreeMap::new();
    let mut blobs = BTreeMap::new();
    for &(name, bytes) in named_assets {
        let digest = sha256(bytes);
        assets.insert(
            name.to_string(),
            Blob {
                sha256: digest,
                bytes: bytes.len() as u64,
            },
        );
        blobs.insert(encode_hex(digest), bytes.to_vec());
    }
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
        plan_requirements: None,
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
    SignedUpdateBundle {
        root_chain: Vec::new(),
        timestamp: Some(timestamp),
        targets,
        manifest: manifest_text,
        blobs,
    }
}

fn make_config(
    embedded_dir: &Path,
    keys: &Keys,
    base_now: u64,
    embedded_plan: &[u8],
    embedded_ibc: &[u8],
) -> Vec<u8> {
    fs::create_dir_all(embedded_dir).unwrap();
    fs::write(embedded_dir.join("app.plan"), embedded_plan).unwrap();
    fs::write(embedded_dir.join("app.ibc"), embedded_ibc).unwrap();
    let mut embedded_assets = BTreeMap::new();
    for (name, bytes) in [("app.plan", embedded_plan), ("app.ibc", embedded_ibc)] {
        embedded_assets.insert(
            name.to_string(),
            Blob {
                sha256: sha256(bytes),
                bytes: bytes.len() as u64,
            },
        );
    }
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
            embedded_bundle_id: "android-ibex-v1".to_string(),
            plan_format_contract: None,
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

fn eval_double_len(
    host: &exact_android_session::delivery::AndroidDeliveryHost,
    input: &str,
) -> f64 {
    let worker = host
        .open_ibex_worker("app.plan", "app.ibc", EngineConfig::default())
        .expect("open generation-atomic ibex worker");
    let args = Value::list(vec![Value::str(input)]).to_bytes();
    match worker.call("doubleLen".into(), args) {
        Reply::Called(Ok(bytes)) => match Value::from_bytes(&bytes).unwrap() {
            Value::Number(n) => n,
            other => panic!("expected Number reply, got {other:?}"),
        },
        other => panic!("unexpected ibex worker reply: {other:?}"),
    }
}

#[test]
fn android_delivery_swaps_app_ibc_on_ota_and_reopens_embedded_on_rollback() {
    let tmp = tempfile::tempdir().unwrap();
    let files_dir = tmp.path().join("files");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&files_dir).unwrap();
    fs::create_dir_all(&cache_dir).unwrap();

    let plan_v1 = contract::compile(CONTRACT_V1).unwrap().encode();
    let plan_v2 = contract::compile(CONTRACT_V2).unwrap().encode();
    let ibc_v1 = compile_module("app.ts", MODULE_V1).unwrap().bytes;
    let ibc_v2 = compile_module("app.ts", MODULE_V2).unwrap().bytes;
    assert_ne!(plan_v1, plan_v2);
    assert_ne!(ibc_v1, ibc_v2);

    let app = app_create(&plan_v1, files_dir.clone(), cache_dir.clone()).unwrap();
    let keys = Keys::generate();
    let base_now = current_unix_secs() - 120;
    let cfg = make_config(
        &tmp.path().join("embedded"),
        &keys,
        base_now,
        &plan_v1,
        &ibc_v1,
    );

    // 1. Embedded v1 serves paired (plan_v1, ibc_v1), then stages & activates signed OTA v2.
    {
        let host = app.open_delivery(&cfg).expect("open delivery v1");
        assert_eq!(host.active_release(), ActiveRelease::Embedded);
        let (active_app, active_ibc) = host
            .open_app_and_ibc("app.plan", "app.ibc", files_dir.clone(), cache_dir.clone())
            .expect("open paired embedded app + ibc");
        assert_eq!(active_app.plan().encode(), plan_v1);
        assert_eq!(active_ibc, ibc_v1);
        assert_eq!(eval_double_len(&host, "exact3"), 12.0);

        let v2 = build_signed_bundle(
            &keys,
            2,
            base_now + 20,
            &[("app.plan", &plan_v2), ("app.ibc", &ibc_v2)],
        );
        host.apply_update_json(&serde_json::to_vec(&v2).unwrap(), base_now + 20)
            .expect("activate signed OTA v2");
        host.mark_clean_exit().unwrap();
    }

    // 2. Next launch boots OTA v2 with paired (plan_v2, ibc_v2); reporting unhealthy demotes
    //    back to embedded and reopens v1 bytecode with zero stale v2 code.
    {
        let host = app.open_delivery(&cfg).expect("open delivery v2");
        assert!(matches!(host.active_release(), ActiveRelease::Staged(id) if id.sequence == 2));
        let (active_app, active_ibc) = host
            .open_app_and_ibc("app.plan", "app.ibc", files_dir.clone(), cache_dir.clone())
            .expect("open paired OTA v2 app + ibc");
        assert_eq!(active_app.plan().encode(), plan_v2);
        assert_eq!(active_ibc, ibc_v2);
        assert_eq!(eval_double_len(&host, "exact3"), 18.0);

        host.mark_first_pixel(100).unwrap();
        let demoted = host
            .report_unhealthy("canary failed", 200)
            .expect("demote unhealthy v2");
        assert_eq!(demoted, ActiveRelease::Embedded);
        assert_eq!(host.active_release(), ActiveRelease::Embedded);

        let (rolled_app, rolled_ibc) = host
            .open_app_and_ibc("app.plan", "app.ibc", files_dir, cache_dir)
            .expect("open rolled-back embedded app + ibc");
        assert_eq!(rolled_app.plan().encode(), plan_v1);
        assert_eq!(rolled_ibc, ibc_v1);
        assert_eq!(eval_double_len(&host, "exact3"), 12.0);
        host.mark_clean_exit().unwrap();
    }
}

#[test]
fn seeded_android_delivery_ota_missing_ibc_fails_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let files_dir = tmp.path().join("files");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&files_dir).unwrap();
    fs::create_dir_all(&cache_dir).unwrap();

    let plan_v1 = contract::compile(CONTRACT_V1).unwrap().encode();
    let plan_v3 = contract::compile(CONTRACT_V3).unwrap().encode();
    let ibc_v1 = compile_module("app.ts", MODULE_V1).unwrap().bytes;

    let app = app_create(&plan_v1, files_dir.clone(), cache_dir.clone()).unwrap();
    let keys = Keys::generate();
    let base_now = current_unix_secs() - 120;
    let cfg = make_config(
        &tmp.path().join("embedded"),
        &keys,
        base_now,
        &plan_v1,
        &ibc_v1,
    );

    // Stage & activate a signed OTA v3 carrying app.plan WITHOUT app.ibc.
    {
        let host = app.open_delivery(&cfg).expect("open embedded delivery");
        let v3_missing_ibc =
            build_signed_bundle(&keys, 3, base_now + 30, &[("app.plan", &plan_v3)]);
        host.apply_update_json(&serde_json::to_vec(&v3_missing_ibc).unwrap(), base_now + 30)
            .expect("activate signed OTA v3 without app.ibc");
        host.mark_clean_exit().unwrap();
    }

    // Boot v3: generation-atomic opens must fail closed instead of pairing v3 plan with v1 ibc.
    let host = app.open_delivery(&cfg).expect("open delivery v3");
    assert!(matches!(host.active_release(), ActiveRelease::Staged(id) if id.sequence == 3));

    let err_assets = host
        .open_assets(&["app.plan", "app.ibc"])
        .expect_err("open_assets must fail closed when active OTA omits app.ibc");
    assert!(
        err_assets.contains("app.ibc"),
        "expected missing app.ibc error, got: {err_assets}"
    );

    let err_pair = host
        .open_app_and_ibc("app.plan", "app.ibc", files_dir, cache_dir)
        .err()
        .expect("open_app_and_ibc must fail closed when active OTA omits app.ibc");
    assert!(
        err_pair.contains("app.ibc"),
        "expected missing app.ibc error, got: {err_pair}"
    );

    let err_worker = host
        .open_ibex_worker("app.plan", "app.ibc", EngineConfig::default())
        .err()
        .expect("open_ibex_worker must fail closed when active OTA omits app.ibc");
    assert!(
        err_worker.contains("app.ibc"),
        "expected missing app.ibc error, got: {err_worker}"
    );
}
