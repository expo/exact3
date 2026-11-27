use super::*;

#[test]
fn seeded_partial_manifest_write_leaves_a_previous_manifest_unchanged() {
    let dir = std::env::temp_dir().join(format!("metal-manifest-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let destination = dir.join("shaders.exm");
    let recording = RewrittenRecording {
        frames: vec![],
        sources: vec![],
        metal_variants: vec![],
    };
    recording.write_metal_manifest(&destination).unwrap();
    let original = fs::read(&destination).unwrap();

    let error = write_manifest(&destination, |file| {
        file.write_all(b"interrupted manifest")?;
        Err(io::Error::other("seeded write failure after a prefix"))
    })
    .unwrap_err();
    let after_failure = fs::read(&destination).unwrap();
    let files = fs::read_dir(&dir).unwrap().count();

    fs::write(&destination, b"old placeholder").unwrap();
    recording.write_metal_manifest(&destination).unwrap();
    let after_success = fs::read(&destination).unwrap();
    fs::remove_dir_all(&dir).unwrap();

    assert_eq!(error.to_string(), "seeded write failure after a prefix");
    assert_eq!(
        after_failure, original,
        "the previous manifest was overwritten"
    );
    assert!(decode_metal_manifest(&after_failure).unwrap().is_empty());
    assert_eq!(files, 1, "partial output was not removed");
    assert_eq!(after_success, original);
}
