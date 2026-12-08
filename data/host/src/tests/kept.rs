use super::*;

/// `fs.forgetDocument` refuses a document the app does not keep as ENOENT,
/// and a kept set it cannot write as EIO with the operating system's error:
/// the document is still kept, and a later forget that writes forgets it.
/// A folder where the set's save stages its new file stops the write for
/// any user.
#[test]
#[cfg(unix)]
fn forgetting_a_document_whose_set_cannot_be_written_is_not_enoent() {
    use exact_data::documents::kept;
    let dir = std::env::temp_dir().join(format!("exact-doc-unforgotten-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("set")).unwrap();
    let dir = std::fs::canonicalize(dir).unwrap();
    let file = dir.join("drawing.json");
    std::fs::write(&file, "one").unwrap();
    kept::open(9030, "test.storage.unforgotten", &dir.join("set/kept.json"));
    let doc = kept::keep(9030, &file, "", "readwrite").unwrap();
    let run = |op: &str, args: serde_json::Value| {
        let grants = "fs.read doc:/\nfs.write doc:/\ndoc.keep";
        let payload =
            serde_json::to_vec(&serde_json::json!({"version":1,"op":op,"args":args})).unwrap();
        storage::response(super::native::run(
            None,
            grants,
            grants,
            &payload,
            9030,
            &Default::default(),
        ))
    };
    let missing = run(
        "fs.forgetDocument",
        serde_json::json!({"path": "doc:/99/x.md"}),
    );
    assert!(missing.unwrap_err().starts_with("document ENOENT: "));
    let staged = dir.join(format!("set/.kept-{}", std::process::id()));
    std::fs::create_dir(&staged).unwrap();
    let refused = run("fs.forgetDocument", serde_json::json!({"path": doc}));
    std::fs::remove_dir(&staged).unwrap();
    let refused = refused.unwrap_err();
    assert!(refused.starts_with("document EIO: "), "{refused}");
    // EISDIR, 21 on every unix this runs on.
    let in_the_way = std::io::Error::from_raw_os_error(21).to_string();
    assert!(
        refused.contains(&in_the_way),
        "the system's error: {refused}"
    );
    let listed = run("fs.recentDocuments", serde_json::json!({})).unwrap();
    assert_eq!(listed[0]["path"], doc.as_str(), "still kept");
    run("fs.forgetDocument", serde_json::json!({"path": doc})).unwrap();
    let again = run("fs.forgetDocument", serde_json::json!({"path": doc}));
    assert!(again.unwrap_err().starts_with("document ENOENT: "));
    kept::end(9030);
    exact_data::documents::forget(9030);
    let _ = std::fs::remove_dir_all(dir);
}
