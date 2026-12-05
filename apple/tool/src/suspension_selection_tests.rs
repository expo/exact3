// The registry, not construction-time plan inspection, roots the receiver.
use super::{clock, native, swift};
use crate::plan_uses::{app_sources, RequiredLinks};

#[test]
#[ignore = "awaits a generated link row for the selected session receiver"]
fn suspension_receiver_follows_in_flight_work() {
    let cases = [
        (
            "Hello",
            include_str!("../../../apps/hello/app.contract"),
            [false, false, false, false],
        ),
        (
            "static two-screen",
            r#"routes nav
  home "/"
  other "/other"
component App
  view
    text top(nav).name
"#,
            [false, false, false, false],
        ),
        (
            "clock",
            "component App\n  state n = 0\n  action tick\n    n = n + 1\n  task first mount\n    after(5, tick)\n  view\n    text `${n}`\n",
            [true, false, false, false],
        ),
        (
            "request",
            "source read() as shape number\n  url \"https://fixture.example/value\"\ncomponent App\n  resource n = read() as shape number else empty()\n  view\n    text `${n}`\n",
            [false, true, false, false],
        ),
        (
            "app call",
            "component App\n  resource n = read() as shape number\n  view\n    text `${n}`\n",
            [true, true, true, false],
        ),
        (
            "image",
            "component App\n  view\n    image \"picture.png\" width=20 height=20\n",
            [false, false, false, true],
        ),
    ];
    let mut mismatches = Vec::new();
    for (name, source, work) in cases {
        let plan = contract::compile(source).unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let bytes = plan.encode();
        let links = RequiredLinks::for_bytes(&bytes).unwrap();
        assert_eq!(
            [
                clock(&plan),
                links.requests.is_some() || links.transport.is_some(),
                !app_sources(&bytes).unwrap().is_empty(),
                native(&plan, "Image"),
            ],
            work,
            "{name}: fixture reachability"
        );
        let (header, source) = swift(&bytes).unwrap();
        let selected = (
            header.contains("void exact_links_suspension("),
            source
                .lines()
                .any(|line| line.trim() == "exact_links_suspension(links)"),
        );
        let expected = work.into_iter().any(|present| present);
        if selected != (expected, expected) {
            mismatches.push((name, expected, selected));
        }
    }
    assert!(
        mismatches.is_empty(),
        "suspension registry (expected, header and Swift): {mismatches:?}"
    );
}
