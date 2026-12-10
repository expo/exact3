use std::{fmt::Write, fs, path::Path};

const FIELDS: &[(&str, &str)] = &[
    ("width", "number"),
    ("height", "number"),
    ("pointer", "string"),
    ("devicePosture", "string"),
    ("horizontalViewportSegments", "number"),
    ("verticalViewportSegments", "number"),
];

fn declaration(out: &mut String, name: &str, fields: &[usize]) {
    writeln!(out, "type {name} = {{").unwrap();
    for &field in fields {
        writeln!(out, "  {}: {},", FIELDS[field].0, FIELDS[field].1).unwrap();
    }
    writeln!(out, "}}").unwrap();
}

fn reads(out: &mut String, name: &str, fields: &[usize], key: &str, indent: &str) {
    for &field in fields {
        let field = FIELDS[field].0;
        writeln!(
            out,
            "{indent}text `${{viewport.{field}}}` testId=`fact:{name}:{field}:{key}`"
        )
        .unwrap();
    }
}

fn source(where_: &str, rows: &[usize], left: &[usize], right: &[usize], routed: bool) -> String {
    source_with_shape(where_, rows, left, right, routed, None)
}

fn source_with_shape(
    where_: &str,
    rows: &[usize],
    left: &[usize],
    right: &[usize],
    routed: bool,
    shape: Option<&[usize]>,
) -> String {
    let top = where_ == "top" || where_ == "both";
    let mounted = where_ != "top";
    let mut out = String::new();
    if routed {
        out.push_str(
            "routes nav:\n  start \"/\" render=request:\n    detail \"/detail\" render=request\n",
        );
    }
    if top {
        declaration(&mut out, "RootFacts", if mounted { right } else { left });
    }
    if mounted {
        declaration(&mut out, "LeftFacts", shape.unwrap_or(left));
        if !right.is_empty() {
            declaration(&mut out, "RightFacts", shape.unwrap_or(right));
        }
    }
    out.push_str("component App:\n");
    if top {
        out.push_str("  resource viewport = exactViewport() as shape RootFacts\n");
    }
    if where_ == "keyed" || where_ == "both" {
        writeln!(out, "  state rows: number[] = {rows:?}").unwrap();
        out.push_str(
            "  state nextKey = 99\n  action drop(id: number):\n    rows = rows.filter(row => row != id)\n  action clear:\n    rows = []\n  action add:\n    rows = rows.concat([nextKey])\n    nextKey = nextKey + 1\n",
        );
    }
    if routed {
        out.push_str("  action next:\n    nav = push(nav, path(\"detail\"))\n");
    }
    out.push_str(
        "  view:\n    column testId=\"copies\":\n      text \"platformFacts={\" testId=\"ready\"\n",
    );
    if top {
        reads(
            &mut out,
            "Root",
            if mounted { right } else { left },
            "0",
            "      ",
        );
    }
    if where_ == "once" {
        out.push_str("      Left(key=0)\n");
    }
    if where_ == "keyed" || where_ == "both" {
        out.push_str(
            "      button press=clear testId=\"clear\":\n        text \"Clear\"\n      button press=add testId=\"add\":\n        text \"Add\"\n      for row in rows key=row:\n        column:\n          Left(key=row)\n",
        );
        if !right.is_empty() {
            out.push_str("          Right(key=row)\n");
        }
        out.push_str("          button press=drop(row) testId=`drop:${row + 0}`:\n            text \"Drop\"\n");
    }
    if routed {
        out.push_str("      button press=next testId=\"next\":\n        text \"Next\"\n      if top(nav).name == \"detail\":\n        Left(key=100)\n");
    }
    if mounted {
        for (name, fields) in [("Left", left), ("Right", right)] {
            if fields.is_empty() {
                continue;
            }
            writeln!(
                out,
                "component {name}:\n  props:\n    key: number\n  resource viewport = exactViewport() as shape {name}Facts\n  view:\n    column:"
            )
            .unwrap();
            reads(&mut out, name, fields, "${key + 0}", "      ");
        }
    }
    out
}

fn gated(topology: bool, enabled: bool) -> String {
    let mut out = format!(
        "type Width = {{ width: number }}\ntype Facts = {{\n  width: number,\n{}}}\ncomponent App:\n  state opened = {enabled}\n  resource viewport = exactViewport() as shape Facts\n  resource measured = exactViewport() when opened as shape Width\n  action toggle:\n    opened = !opened\n  view:\n    column testId=\"copies\":\n      text \"Ready\" testId=\"ready\"\n      text `${{viewport.width}}` testId=\"window\"\n      text `${{measured.width}}` testId=\"measured\"\n      button press=toggle testId=\"toggle\":\n        text \"Toggle\"\n",
        if topology { "  devicePosture: string,\n" } else { "" },
    );
    if topology {
        reads(&mut out, "Root", &[3], "0", "      ");
    }
    out
}

#[test]
fn viewport_copy_publications() {
    let temp = tempfile::tempdir().unwrap();
    let out = std::env::var_os("EXACT_VIEWPORT_COPIES_OUTPUT");
    let out = out.as_deref().map(Path::new).unwrap_or_else(|| temp.path());
    let app = temp.path().join("app");
    fs::create_dir(&app).unwrap();
    fs::write(
        app.join("app.json"),
        include_str!("fixtures/viewport/app.json"),
    )
    .unwrap();
    let mut accepted = 0;
    let mut failures = Vec::new();
    let mut publish = |name: &str, source: String| {
        fs::write(app.join("app.contract"), &source).unwrap();
        for (mode, development) in [("release", false), ("dev", true)] {
            let dest = out.join(format!("{name}-{mode}"));
            let result = exact_static_web::build(&exact_static_web::Build {
                app: app.clone(),
                out: dest,
                development,
                fragment: None,
            });
            if result.exit_code == 0 {
                accepted += 1;
            } else {
                failures.push(format!(
                    "{name}-{mode}: {:?}",
                    result
                        .findings
                        .iter()
                        .map(|f| &f.message)
                        .collect::<Vec<_>>()
                ));
            }
        }
    };
    for field in 0..FIELDS.len() {
        for placement in ["top", "once"] {
            publish(
                &format!("{placement}-{field}"),
                source(placement, &[], &[field], &[], false),
            );
        }
        for size in [1, 8, 64] {
            let rows: Vec<_> = (0..size).collect();
            for (placement, right) in [
                ("keyed", vec![]),
                ("both", vec![(field + 1) % FIELDS.len()]),
            ] {
                publish(
                    &format!("{placement}-{field}-{size}"),
                    source(placement, &rows, &[field], &right, false),
                );
            }
        }
    }
    for size in [1, 8, 64] {
        let mut unchanged =
            String::from("type Facts = { width: number, devicePosture: string }\ncomponent App:\n");
        for i in 0..size {
            writeln!(
                unchanged,
                "  resource viewport{i} = exactViewport() as shape Facts"
            )
            .unwrap();
        }
        unchanged.push_str(
            "  view:\n    column testId=\"copies\":\n      text \"Ready\" testId=\"ready\"\n",
        );
        for i in 0..size {
            writeln!(unchanged, "      text `${{viewport{i}.width}}:${{viewport{i}.devicePosture}}` testId=\"sample:{i}\"").unwrap();
        }
        publish(&format!("unchanged-{size}"), unchanged);
        let rows: Vec<_> = (0..size).collect();
        publish(
            &format!("disjoint-{size}"),
            source("keyed", &rows, &[0], &[3], false),
        );
        publish(
            &format!("overlap-{size}"),
            source("both", &rows, &[0, 3, 4], &[0, 3, 5], false),
        );
        let mut surviving = rows.clone();
        for (step, id) in [0, size / 2, size - 1].into_iter().enumerate() {
            surviving.retain(|key| *key != id);
            publish(
                &format!("cold-{size}-drop-{step}"),
                source("keyed", &surviving, &[0], &[3], false),
            );
        }
    }
    for size in [8, 64] {
        let rows: Vec<_> = (0..size).collect();
        for field in [0, 1, 2] {
            publish(
                &format!("identical-{field}-{size}"),
                source_with_shape("keyed", &rows, &[field], &[4], false, Some(&[0, 1, 2, 4])),
            );
        }
        publish(
            &format!("one-route-{size}"),
            "routes nav:\n  start \"/\" render=request\n".to_owned()
                + &source("keyed", &rows, &[0], &[3], false),
        );
        let tabbed = source("keyed", &rows, &[0], &[3], true)
            .replacen("  start ", "  tab start ", 1)
            .replacen(
                "    detail \"/detail\" render=request\n",
                "    detail \"/detail\" render=request\n  tab away \"/away\" render=request\n",
                1,
            )
            .replacen(
                "    column testId=\"copies\":",
                "    scroll testId=\"copies\" height=160:",
                1,
            );
        publish(&format!("tabs-scroll-{size}"), tabbed);
    }
    let rows: Vec<_> = (0..8).collect();
    publish("routed", source("both", &rows, &[0, 3, 4], &[5], true));
    publish("pointer-width", source("both", &rows, &[0], &[2], false));
    publish("cold-empty", source("keyed", &[], &[0], &[3], false));
    publish("cold-single", source("keyed", &[99], &[0], &[3], false));
    publish("cold-pair", source("keyed", &[99, 100], &[0], &[3], false));
    publish(
        "paint-membership",
        source("keyed", &[], &[0], &[3], false)
            .replace(
                "for row in rows key=row:",
                "for row in (viewport.devicePosture == \"folded\" ? [99] : rows) key=row:",
            )
            .replace(
                "component App:\n",
                "component App:\n  resource viewport = exactViewport() as shape RightFacts\n",
            ),
    );
    let nested = r#"type Facts = {
  devicePosture: string,
}
component App:
  state enabled = true
  resource viewport = exactViewport() as shape Facts
  view:
    column testId="copies":
      text "Ready" testId="ready"
      if enabled:
        if viewport.devicePosture == "folded":
          text "Folded" testId="folded"
"#;
    publish("paint-nested", nested.into());
    publish(
        "paint-dormant",
        nested.replace("enabled = true", "enabled = false"),
    );
    let initializer = r#"type Facts = {
  pointer: string,
}
component App:
  resource viewport = exactViewport() as shape Facts
  view:
    column testId="copies":
      text "Ready" testId="ready"
      Snapshot(pointer=viewport.pointer)
component Snapshot:
  props:
    pointer: string
  state initial = pointer
  state snapshot = initial
  view:
    text snapshot testId="snapshot"
"#;
    publish("paint-initial", initializer.into());
    publish(
        "paint-initial-keyed",
        initializer.replace(
            "      Snapshot(pointer=viewport.pointer)",
            "      for i in [0, 1] key=i:\n        Snapshot(pointer=viewport.pointer)",
        ),
    );
    let refresh = r#"type Facts = {
  width: number,
  devicePosture: string,
}
component App:
  resource viewport = exactViewport() as shape Facts
  action update:
    refresh viewport
  view:
    column testId="copies":
      text "Ready" testId="ready"
      text `${viewport.width}` testId="window"
      text viewport.devicePosture testId="posture"
      button press=update testId="refresh":
        text "Refresh"
"#;
    publish("explicit-refresh", refresh.into());
    let refresh_copies = refresh
        .replace(
            "  action update:\n",
            "  resource other = exactViewport() as shape Facts\n  action update:\n",
        )
        .replace(
            "      button press=update",
            "      text \x60${other.width}\x60 testId=\"other\"\n      button press=update",
        );
    publish("explicit-refresh-copies", refresh_copies.clone());
    publish(
        "explicit-refresh-refused",
        refresh_copies
            .replace("  view:\n", "  state invalid = false\n  derive witness = 100 / (invalid ? 0 : 1)\n  action refuse:\n    refresh viewport\n    invalid = true\n  view:\n")
            + "      text \x60${witness}\x60 testId=\"witness\"\n      button press=refuse testId=\"refuse\":\n        text \"Refuse\"\n",
    );
    publish(
        "width-with-height",
        source_with_shape("keyed", &[0], &[0], &[], false, Some(&[0, 1])),
    );
    publish("unchanged-width", source("once", &[], &[0], &[], false));
    for topology in [false, true] {
        for enabled in [false, true] {
            publish(
                &format!("gate-{topology}-{enabled}"),
                gated(topology, enabled),
            );
        }
    }
    publish(
        "gate-transaction",
        gated(true, false)
            .replace("  state opened", "  state bad = false\n  state opened")
            .replace("  view:\n", "  action refuse:\n    opened = true\n    bad = true\n  derive proof = 100 / (bad ? 0 : 1)\n  view:\n")
            .replace("      button press=toggle", "      text `${proof}` testId=\"proof\"\n      button press=refuse testId=\"refuse\":\n        text \"Refuse\"\n      button press=toggle"),
    );
    let refusal = source("keyed", &rows, &[0], &[3], false)
        .replacen("  action drop(", "  state invalid = false\n  action refuse:\n    rows = []\n    invalid = true\n  derive ratio = 16 / (invalid ? 0 : 2)\n  action drop(", 1)
        .replacen("      button press=clear", "      text `${ratio}` testId=\"ratio\"\n      button press=refuse testId=\"refuse\":\n        text \"Refuse\"\n      button press=clear", 1);
    publish("refusal", refusal);
    assert!(
        failures.is_empty(),
        "{} accepted\n{}",
        accepted,
        failures.join("\n")
    );
    assert_eq!(accepted, 194, "generated publication floor");
    println!("{accepted} viewport copy publications accepted");
}
