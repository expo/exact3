use exact_diag::{Range, Severity};
use exact_static_web::{build, Build};

const APP: &str = r#"fn snapStop(projected: number) -> number = projected < 300 ? 200 : 320

component App:
  state sheetPx = 320
  state timing = "height 120ms ease"
  state targetId = "sheet"
  action snap(height: number, velocity: number):
    sheetPx = snapStop(0)
  action change:
    timing = "height 500ms ease"
  view:
    column:
      button press=change:
        text "Change"
      column id="sheet" height=sheetPx transition="height 120ms ease":
        column heightDragFor="sheet" heightrelease=snap
"#;

const SHEET: &str = r#"      column id="sheet" height=sheetPx transition="height 120ms ease""#;
const HANDLE: &str = r#"        column heightDragFor="sheet" heightrelease=snap"#;

#[test]
fn height_drag_admission_names_the_refused_node() {
    let cases = [
        (
            APP.to_string() + &format!("{SHEET}\n{HANDLE}\n").replace("\"sheet\"", "\"other\""),
            SHEET.replace("\"sheet\"", "\"other\""),
            "Height drag needs one target per document. Keep a single sheet with a heightDragFor handle.",
        ),
        (
            APP.replace(SHEET, &format!("      for item in [1,2] key=item\n  {SHEET}"))
                .replace(HANDLE, &format!("  {HANDLE}")),
            format!("  {SHEET}"),
            "Height drag needs one target per document. Keep a single sheet with a heightDragFor handle.",
        ),
        (
            APP.replace("    timing = \"height 500ms ease\"", "    sheetPx = 240")
                .replace(r#"transition="height 120ms ease""#, "transition=timing"),
            SHEET.replace(r#"transition="height 120ms ease""#, "transition=timing"),
            "Height drag target transition must be constant. Write the transition as a quoted literal on the target.",
        ),
        (
            APP.replace(r#"transition="height 120ms ease""#, "transition=timing"),
            SHEET.replace(r#"transition="height 120ms ease""#, "transition=timing"),
            "Height drag target transition must be constant. Write the transition as a quoted literal on the target.",
        ),
        (
            APP.replace("height=sheetPx", "height=320"),
            SHEET.replace("height=sheetPx", "height=320"),
            "Height drag target height must be an inline number bound to state. Write height=sheetPx using numeric state on the target.",
        ),
        (
            APP.replace(
                "component App:",
                "type Viewport = { pointer: string }\ncomponent App:\n  resource viewport = exactViewport() as shape Viewport",
            ).replace("height=sheetPx", "height=(viewport.pointer == \"coarse\" ? 200 : 400)"),
            SHEET.replace("height=sheetPx", "height=(viewport.pointer == \"coarse\" ? 200 : 400)"),
            "Height drag target height must be an inline number bound to state. Write height=sheetPx using numeric state on the target.",
        ),
        (
            APP.replace(HANDLE, HANDLE.trim_start()).replace("\ncolumn heightDragFor", "\n      column heightDragFor"),
            HANDLE[2..].to_string(),
            "heightDragFor must name a strict ancestor with a literal id. Move the handle inside its target and write the same quoted id on both nodes.",
        ),
        (
            APP.replace(r#"id="sheet""#, "id=targetId"),
            HANDLE.to_string(),
            "heightDragFor must name a strict ancestor with a literal id. Move the handle inside its target and write the same quoted id on both nodes.",
        ),
        (
            APP.replace("heightDragFor=\"sheet\"", "heightDragFor=targetId"),
            HANDLE.replace("heightDragFor=\"sheet\"", "heightDragFor=targetId"),
            "heightDragFor must be a literal. Write the target's quoted id on the handle.",
        ),
        (
            APP.replace("transition=\"height 120ms ease\"", "transition=\"all 120ms ease\""),
            SHEET.replace("transition=\"height 120ms ease\"", "transition=\"all 120ms ease\""),
            "Height drag transition property \"all\" needs a single projected animatable CSS property. Use a property the web publisher prints, such as height.",
        ),
        (
            APP.replace("transition=\"height 120ms ease\"", "transition=\"height -exact-spring(1000000, 1, 1)\""),
            SHEET.replace("transition=\"height 120ms ease\"", "transition=\"height -exact-spring(1000000, 1, 1)\""),
            "Height drag transition spring on height exceeds 8192 CSS segments. Use a slower spring.",
        ),
    ];
    let mut failures = Vec::new();
    for (source, node, message) in cases {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("app");
        std::fs::create_dir(&app).unwrap();
        std::fs::write(
            app.join("app.json"),
            include_str!("../../apps/web-fixture/events/app.json"),
        )
        .unwrap();
        std::fs::write(app.join("app.contract"), &source).unwrap();
        let start = source.find(&node).unwrap() + node.len() - node.trim_start().len();
        let end = if node.trim_start().starts_with("column id=") {
            source[start..]
                .split_inclusive('\n')
                .take(2)
                .map(str::len)
                .sum::<usize>()
                + start
                - 1
        } else {
            start + node.trim_start().len()
        };
        let range = Range::in_text("app/app.contract", &source, start, end);
        for development in [false, true] {
            let out = temp
                .path()
                .join(if development { "dev" } else { "release" });
            let result = build(&Build {
                app: app.clone(),
                out: out.clone(),
                development,
                fragment: None,
            });
            let actual: Vec<_> = result
                .findings
                .iter()
                .flat_map(exact_op::every)
                .filter(|finding| finding.severity == Severity::Error)
                .map(|finding| {
                    (
                        finding.id.as_str(),
                        finding.message.as_str(),
                        finding.range.as_ref(),
                    )
                })
                .collect();
            if result.exit_code == 0
                || out.exists()
                || actual != [("web.static-required", message, Some(&range))]
            {
                failures.push(format!(
                    "development={development}, wanted {message:?} at {range:?}, got {actual:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn overdamped_height_samples_agree_with_motion() {
    #[derive(serde::Deserialize)]
    struct Oracle {
        config: [f64; 3],
        displacement: f64,
        velocities: [f64; 3],
        rows: Vec<(f64, [f64; 3])>,
    }

    let oracle: Oracle =
        serde_json::from_str(include_str!("fixtures/height-drag-overdamped.json")).unwrap();
    assert_eq!(oracle.config, [100.0, 40.0, 1.0]);
    assert_eq!(oracle.velocities, [0.0, -1000.0, 1000.0]);
    let [stiffness, damping, mass] = oracle.config;
    let spring = exact_motion::SpringConfig {
        stiffness,
        damping,
        mass,
    };
    assert_eq!(oracle.rows.len(), 8);
    for (time, displacements) in oracle.rows {
        for (velocity, expected) in oracle.velocities.into_iter().zip(displacements) {
            let observed = spring
                .sample(oracle.displacement, velocity, time)
                .displacement;
            assert!(
                (observed - expected).abs() < 1e-9,
                "time={time}, velocity={velocity}: {observed} vs {expected}"
            );
        }
    }
}
