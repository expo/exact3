use super::*;
use exact_op::{Envelope, Receipt};

fn exit(failure: Failure) -> (i32, String) {
    let envelope = Envelope::new(
        Some("test"),
        failure.outcome(),
        Receipt {
            tool: "test".into(),
            version: "0".into(),
            argv: Vec::new(),
            input: serde_json::Value::Null,
            elapsed_ms: 0,
        },
        false,
    );
    (envelope.exit_code, envelope.findings[0].id.clone())
}

#[test]
fn each_class_reaches_the_envelope_with_its_exit_code() {
    assert_eq!(
        exit(Failure::finding("label has no ink", &["cargo", "test"])),
        (1, "apple.check-failed".into())
    );
    assert_eq!(
        exit(Failure::usage(ids::CLI_UNKNOWN_FLAG, "unknown option")),
        (2, "cli.unknown-flag".into())
    );
    assert_eq!(
        exit(Failure::environment("no iOS runtime")),
        (3, "apple.environment".into())
    );
    assert_eq!(
        exit(Failure::from("unreadable product")),
        (4, "cli.internal".into())
    );
}

#[test]
fn resident_plain_refusals_keep_their_failure_classes_and_text() {
    use crate::build::resident::Resident;
    use std::fs;

    let app = crate::root().join(format!(
        "target/resident-plain-refusals-{}",
        std::process::id()
    ));
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("app.json"),
        fs::read_to_string(crate::root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    fs::write(
        app.join("app.contract"),
        "component App\n  view\n    text \"Text\" font-family=\"serif\"\n",
    )
    .unwrap();

    let actual = ["wrong/name", "valid"].map(|session| {
        let error = Resident::preflight(session, &app).unwrap_err();
        let text = error.to_string();
        (exit(error), text)
    });
    fs::remove_dir_all(app).unwrap();
    let internal = (4, "cli.internal".to_owned());
    assert_eq!(
        actual,
        [
            (
                internal.clone(),
                "session id needs 1..40 ASCII letters, digits or hyphens".into()
            ),
            (
                internal,
                "UIKit cannot present [(0, \"font_family\")]; remove those styles or add their scene and applier translation".into()
            )
        ]
    );

    let separate_check = Failure::Findings(vec![
        check_failed("first", &["cargo", "test"]),
        check_failed("second", &["cargo", "test"]),
    ]);
    assert_eq!(separate_check.to_string(), "first; second");
}
