use super::load_readonly_trust_anchor;
use std::fs;

#[test]
fn seeded_enrolled_catalog_preserves_saved_trust_floors() {
    let app = tempfile::tempdir().unwrap();
    let at = app.path();
    let exact = at.join(".exact");
    let load = || load_readonly_trust_anchor(at, 100);

    assert_eq!(load().unwrap_err().code, "toolchain.trust-refused");
    assert!(!exact.exists());
    fs::create_dir(&exact).unwrap();
    let path = exact.join("trust-state.json");
    let mut row = serde_json::json!({
        "domain": "example.test", "channel": "beta", "root_version": 2,
        "root_text": "stored root", "timestamp_seq_floor": 9,
        "timestamp_sha256": "22".repeat(32), "timestamp_floor_keys": ["33".repeat(32)],
        "targets_seq_floor": 7, "targets_sha256": "44".repeat(32), "time_floor": 120
    });
    let bytes = serde_json::to_vec(&row).unwrap();
    fs::write(&path, &bytes).unwrap();
    let state = load().unwrap();
    assert_eq!(state.domain, "example.test");
    assert_eq!(state.channel, "beta");
    assert_eq!(state.root_bytes, b"stored root");
    assert_eq!(
        (
            state.root_version,
            state.timestamp_seq_floor,
            state.targets_seq_floor,
            state.time_floor
        ),
        (2, 9, 7, 120)
    );
    assert_eq!(state.timestamp_sha256, Some([0x22; 32]));
    assert_eq!(state.timestamp_floor_keys, Some(vec!["33".repeat(32)]));
    assert_eq!(state.targets_sha256, [0x44; 32]);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    row.as_object_mut().unwrap().remove("timestamp_floor_keys");
    fs::write(&path, row.to_string()).unwrap();
    assert_eq!(load().unwrap().timestamp_floor_keys, None);
    row["targets_sha256"] = "incomplete".into();
    fs::write(&path, row.to_string()).unwrap();
    assert_eq!(load().unwrap_err().code, "toolchain.trust-state-invalid");
}
