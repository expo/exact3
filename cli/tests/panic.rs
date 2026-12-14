//! A panic's record, made from a real panic by the function exact's panic
//! hook calls. Its own process, because a panic hook is global.

use std::sync::Mutex;

static RECORD: Mutex<Option<exact_diag::Diagnostic>> = Mutex::new(None);

#[test]
fn a_panic_is_recorded_with_where_it_happened_and_no_absolute_path() {
    std::panic::set_hook(Box::new(|info| {
        *RECORD.lock().unwrap() = Some(exact_cli::panic_record(info));
    }));
    let line = line!() + 1;
    let caught = std::panic::catch_unwind(|| panic!("boom {}", 7));
    let _ = std::panic::take_hook();
    assert!(caught.is_err());
    let record = RECORD.lock().unwrap().take().unwrap();
    assert_eq!(record.id, "cli.internal");
    assert_eq!(record.message, "exact panicked: boom 7");
    let actual = record.actual.unwrap();
    assert!(
        actual.starts_with(&format!("a panic at cli/tests/panic.rs:{line}:")),
        "{actual}"
    );
}

#[test]
fn a_location_outside_the_workspace_keeps_only_its_crate_path() {
    let cases = [
        ("cli/src/parse.rs", "cli/src/parse.rs"),
        (
            "/opt/cargo/registry/src/index.crates.io-1/serde_json-1.0.1/src/de.rs",
            "serde_json-1.0.1/src/de.rs",
        ),
        (
            "/rustc/0123abcd/library/core/src/slice/index.rs",
            "core/src/slice/index.rs",
        ),
        ("/somewhere/generated.rs", "generated.rs"),
        #[cfg(windows)]
        (r"C:\build\cli\src\parse.rs", "cli/src/parse.rs"),
        #[cfg(windows)]
        (r"\\builder\share\generated.rs", "generated.rs"),
    ];
    for (file, shown) in cases {
        assert_eq!(exact_cli::public_location(file), shown);
    }
}
