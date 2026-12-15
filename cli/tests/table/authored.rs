use super::{run, Files};

#[test]
fn hostless_tests_run_actions_on_an_ios_card() {
    let files: Files = &[
        (
            "app.contract",
            br##"component App:
  state status = "Ready"
  state x = 0
  action drag(dx: number, dy: number):
    x = x + dx
  action cancel:
    x = 0
  action copy:
    copyText(status)
    status = "Copied"
  view:
    column -exact-layout-transition="300ms ease":
      box width=80 height=40 pan=drag pancancel=cancel rotate="10deg" background-image="linear-gradient(#112233, #445566)"
      text status user-select="text" testId="status"
      button "Copy" press=copy testId="copy"
"##,
        ),
        (
            "app.json",
            br#"{"app":{"id":"org.example.card","name":"Card"},"grants":["clipboard.write"]}"#,
        ),
        (
            "app.test.contract",
            br#"test "copy the label":
  expect text "status" == "Ready"
  tap "copy"
  expect text "status" == "Copied"
"#,
        ),
    ];
    let without_grant = [files[0], files[2]];
    let (ungranted, _) = run("exact test app.test.contract", &without_grant);
    assert_ne!(ungranted.exit_code, 0);
    assert!(
        ungranted
            .findings
            .iter()
            .any(|f| f.message.contains("clipboard.write")),
        "{ungranted:?}"
    );
    let (checked, _) = run("exact check ios app.contract", files);
    assert_eq!(checked.exit_code, 0, "{:?}", checked.findings);
    let (out, _) = run("exact test app.test.contract", files);
    assert_eq!(out.exit_code, 0, "{:?}", out.findings);
    assert!(out.result["tests"][0]["checkpoint"].is_string());
}

#[test]
fn hostless_test_refuses_an_unsupported_native_style() {
    let files: Files = &[
        (
            "app.contract",
            br#"component App:
  view:
    box filter="brightness(2)" width=40 height=40:
      text "Ready" testId="status"
"#,
        ),
        (
            "app.test.contract",
            br#"test "read the label":
  expect text "status" == "Ready"
"#,
        ),
    ];
    for line in [
        "exact check ios app.contract",
        "exact test app.test.contract",
    ] {
        let (out, _) = run(line, files);
        assert!(out.exit_code != 0, "{line}: {out:?}");
        assert!(
            out.findings.iter().any(|f| f.message.contains("filter")
                || f.actual.as_deref().is_some_and(|a| a.contains("filter"))),
            "{line}: {out:?}"
        );
    }
}

#[test]
fn standalone_copy_uses_the_compiled_apps_grant() {
    let card = br#"component Card:
  state status = "Ready"
  action copy:
    copyText(status)
    status = "Copied"
  view:
    column:
      button "Copy" press=copy testId="copy"
      text status testId="status"

test "copy the card":
  tap "copy"
  expect text "status" == "Copied"
"#;
    let granted =
        br#"{"app":{"id":"org.example.card","name":"Card"},"grants":["clipboard.write"]}"#;
    let plain = br#"{"app":{"id":"org.example.card","name":"Card"}}"#;
    for (root, nested, allowed) in [
        (granted.as_slice(), plain.as_slice(), true),
        (plain.as_slice(), granted.as_slice(), false),
    ] {
        let files: Files = &[
            (
                "app.contract",
                b"component App:\n  view:\n    text \"Home\"\n",
            ),
            ("app.json", root),
            ("screens/Card.contract", card),
            ("screens/app.json", nested),
        ];
        let (out, _) = run("exact test screens/Card.contract", files);
        assert_eq!(out.exit_code == 0, allowed, "{out:?}");
        if !allowed {
            assert!(
                out.findings
                    .iter()
                    .any(|f| f.message.contains("clipboard.write")),
                "{out:?}"
            );
        }
    }
}
