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

#[test]
fn check_pairs_unsupported_bindings_with_their_own_repairs() {
    let source = r#"component App:
  view:
    column wakelock="screen" orientationlock="current":
      textarea aria-label="Message" field-sizing="content" resize="vertical"
      button "Save" -exact-control-size="small"
      list virtualized=true height=100 scroll-start="end":
        for i in range(80) key=i:
          text i
"#;
    for host in ["ios", "macos", "android"] {
        let (report, _) = run(
            &format!("exact check {host}"),
            &[("app.contract", source.as_bytes())],
        );
        let field = if matches!(host, "ios" | "macos") {
            (
                "value.style.field_sizing",
                "field-sizing",
                "`input` handler",
                true,
            )
        } else {
            ("style.field_sizing", "field-sizing", "rows", true)
        };
        for (key, spelling, hint, refused) in [
            (
                "style.control_size",
                "-exact-control-size",
                "default size",
                host != "ios",
            ),
            (
                "list.window-policy",
                "scroll-start",
                "scroll-start=\"start\"",
                host != "ios",
            ),
            ("prop.wakelock", "wakelock", "awake", host == "macos"),
            (
                "prop.orientationlock",
                "orientationlock",
                "orientation",
                true,
            ),
            field,
        ]
        .into_iter()
        .chain((host == "macos").then_some((
            "value.style.resize",
            "resize",
            "textarea",
            true,
        ))) {
            let finding = report.findings.iter().find(|d| {
                d.actual.as_deref().is_some_and(|actual| {
                    actual == key || actual.strip_prefix("value.") == Some(key)
                })
            });
            assert_eq!(finding.is_some(), refused, "{host} {key} {report:?}");
            let Some(diagnostic) = finding else { continue };
            assert_eq!(diagnostic.actual.as_deref(), Some(key));
            let range = diagnostic.range.as_ref().unwrap();
            assert_eq!(&source[range.start..range.end], spelling, "{host} {key}");
            let repair = diagnostic.expected.as_deref().unwrap_or_default();
            assert!(
                repair.contains(hint) && diagnostic.message.contains(repair),
                "{host} {key} {diagnostic:?}"
            );
        }
    }
}

#[test]
fn native_clipboard_package_write_uses_the_app_grant() {
    let source = br#"use writeText from "@exact/clipboard"
component App:
  action copy:
    writeText(text="hi")
  view:
    button "Copy" press=copy
"#;
    for host in ["ios", "macos", "android"] {
        let manifest = br#"{"app":{"id":"org.example.notes","name":"Notes"},"packages":["@exact/clipboard"],"grants":["clipboard.write"]}"#;
        let (out, _) = run(
            &format!("exact check {host} app.contract"),
            &[("app.contract", source), ("app.json", manifest)],
        );
        assert_eq!(out.exit_code, 0, "{host}: {:?}", out.findings);
        let ungranted =
            br#"{"app":{"id":"org.example.notes","name":"Notes"},"packages":["@exact/clipboard"]}"#;
        let (denied, _) = run(
            &format!("exact check {host} app.contract"),
            &[("app.contract", source), ("app.json", ungranted)],
        );
        assert_ne!(denied.exit_code, 0);
        assert!(
            denied
                .findings
                .iter()
                .any(|f| f.message.contains("clipboard.write")),
            "{host}: {:?}",
            denied.findings
        );
    }
}

#[test]
fn ios_vector_refusals_locate_each_dynamic_operand() {
    let source = r#"component App:
  state d = "M0 0 L100 100"
  state w = 7
  state on = true
  view:
    svg width=40 height=40 viewBox="0 0 100 100":
      path fill="gray" d=d stroke-width=w stroke-opacity=(on ? 0.4 : 1) stroke-miterlimit=w
      circle cx=w cy=50 r=w fill=(on ? "red" : "blue")
"#;
    let (report, _) = run("exact check ios", &[("app.contract", source.as_bytes())]);
    let mut operands = Vec::new();
    for diagnostic in &report.findings {
        if diagnostic.actual.as_deref() != Some("host.ios.vector") {
            continue;
        }
        let range = diagnostic.range.as_ref().unwrap();
        let attr = &source[range.start..range.end];
        assert!(
            diagnostic.message.contains(&format!("dynamic {attr}")),
            "{diagnostic:?}"
        );
        assert!(diagnostic.expected.as_ref().unwrap().contains("literal"));
        operands.push(attr);
    }
    operands.sort_unstable();
    assert_eq!(operands, ["cx", "stroke-miterlimit"], "{report:?}");
}

#[test]
fn conditional_root_drawing_names_a_parent_that_admits_the_same_shapes() {
    let source = r#"component App:
  state on = true
  view:
    svg width=40 height=40 viewBox="0 0 100 100":
      if on:
        circle cx=50 cy=50 r=8 fill="gray"
"#;
    let check = |src: &str| run("exact check ios", &[("app.contract", src.as_bytes())]).0;
    let refused = check(source);
    let issue = refused
        .findings
        .iter()
        .find(|f| f.actual.as_deref() == Some("regions.container"))
        .unwrap();
    let span = issue.range.as_ref().unwrap();
    assert_eq!(&source[span.start..span.end], "svg");
    assert!(issue.message.contains("column"), "{issue:?}");
    let (view, drawing) = source.split_once("    svg").unwrap();
    let inside = drawing.trim_end().replace('\n', "\n  ");
    let fixed = format!("{view}    column:\n      svg{inside}\n");
    let accepted = check(&fixed);
    assert_eq!(accepted.exit_code, 0, "{accepted:?}");
    // An unrelated region failure must not blame the already-parented drawing.
    let sibling = format!("{fixed}      svg width=20 height=20:\n        g:\n          if on:\n            circle cx=5 cy=5 r=4\n");
    let nested = check(&sibling);
    assert_ne!(nested.exit_code, 0);
    assert!(
        nested
            .findings
            .iter()
            .all(|f| !f.message.contains("Wrap the root")),
        "{nested:?}"
    );
}

#[test]
fn preview_locates_only_the_refused_literal_link_properties() {
    let source = b"component App:\n  view:\n    column:\n      link href=\"/\":\n        text \"Home\"\n      link href=\"settings\":\n        text \"Settings\"\n      link href=\"details\":\n        text \"Details\"\n";
    let (check, _) = run("exact check --strict", &[("app.contract", source)]);
    let [finding] = check.findings.as_slice() else {
        panic!("{:?}", check.findings)
    };
    assert_eq!(finding.actual.as_deref(), Some("value.prop.href"));
    let ranges: Vec<_> = finding
        .range
        .iter()
        .chain(finding.related.iter().map(|r| &r.range))
        .map(|r| {
            assert_eq!(&source[r.start as usize..r.end as usize], b"href");
            (r.line, r.column)
        })
        .collect();
    assert_eq!(ranges, [(6, 12), (8, 12)]);
}
