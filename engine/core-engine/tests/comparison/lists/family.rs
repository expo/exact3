//! Admission and hosting of the same declaration on the port, row and row content.
use super::*;
use exact_kernel::{PropId, PropKind, StyleCodec, StyleId};
use exact_plan::{builder::PlanBuilder, BindingKind, Value};

const WINDOW: &str = r#"component App
  view
    list listStyle="none" virtualized=true estimated-item-height=32 height=96 width=120 testId="port"
      for i in range(32) key=i
        view height=24 testId="row"
          view height=8 testId="child"
"#;

fn exercise(plan: &Plan) -> Result<(), String> {
    let (mut core, mut current) = list_hosts(plan)?;
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    if run.refused {
        return Err(format!("both engines refused at open: {:?}", run.boot));
    }
    if !core.scene.tables().roots.is_empty() && !current.scene.tables().roots.is_empty() {
        for motion in [ScrollMotion::End, ScrollMotion::Start] {
            let scroll = |node| Event::Scroll {
                node,
                motion,
                position: None,
            };
            let a = core.send(scroll(core.scene.tables().roots[0]));
            let b = current.send(scroll(current.scene.tables().roots[0]));
            run.compare("motion", "verdict", a, b);
            run.checkpoint("motion", &mut core, &mut current);
        }
    }
    if let Some(d) = run.other.or(run.summed) {
        Err(d)
    } else {
        Ok(())
    }
}

fn properties() -> Vec<(u16, String, Vec<Value>)> {
    let words = properties::authored();
    PropId::ALL
        .into_iter()
        .map(|prop| {
            let mut values = match prop.kind() {
                PropKind::Str if prop == PropId::ViewportFit => {
                    vec![Value::str("auto"), Value::str("cover")]
                }
                PropKind::Str => vec![Value::str("a"), Value::str("b")],
                PropKind::Bool => vec![Value::Bool(false), Value::Bool(true)],
                PropKind::Int | PropKind::Float => vec![Value::Number(2.), Value::Number(3.)],
            };
            if let Some(words) = words.get(&(prop as u16)) {
                values.extend(words.iter().take(2).map(|w| Value::str(w)));
            }
            if prop == PropId::ReachMargin {
                values.extend([Value::str("7%"), Value::str("24px")]);
            }
            (prop as u16, format!("prop.{}", prop.name()), values)
        })
        .collect()
}

#[test]
fn window_draws_each_admitted_property_at_each_depth() {
    draw(WINDOW);
}

#[test]
fn eager_list_draws_each_admitted_property_at_each_depth() {
    draw(&WINDOW.replace("virtualized=true estimated-item-height=32 ", ""));
}

fn bind(base: &Plan, place: &str, kind: BindingKind, id: u16, value: &Value) -> Plan {
    let node = properties::subject(base, place);
    let mut builder = PlanBuilder::from_plan(base.clone());
    let expr = builder.constant(value);
    properties::with_binding(builder.finish().unwrap(), node, kind, id, Some(expr))
}

fn missing_form(
    key: &str,
    forms: &[Value],
    percentage: bool,
    admission: impl Fn(&Value) -> exact_core_plan::Admission,
) -> Option<&'static str> {
    if !forms.iter().skip(1).any(|v| v != &forms[0])
        && !admission(&Value::Number(1.)).missing.contains_key(key)
    {
        return Some("two distinct values");
    }
    if percentage
        && !forms
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.ends_with('%')))
        && admission(&Value::str("7%")).missing.is_empty()
    {
        return Some("an admitted percentage");
    }
    None
}

#[test]
fn omission_of_an_admitted_declaration_or_percentage_fails_coverage() {
    let base = contract::compile(WINDOW).unwrap();
    for place in ["port", "row", "child"] {
        let width = |v: &Value| {
            exact_core_link::admit(&bind(
                &base,
                place,
                BindingKind::Style,
                StyleId::Width as u16,
                v,
            ))
            .unwrap()
        };
        let only_fixed = [Value::Number(2.), Value::Number(3.)];
        assert_eq!(
            missing_form("style.width", &[], true, width),
            Some("two distinct values")
        );
        assert_eq!(
            missing_form("style.width", &only_fixed, true, width),
            Some("an admitted percentage")
        );
        let property = |v: &Value| {
            exact_core_link::admit(&bind(
                &base,
                place,
                BindingKind::Prop,
                PropId::TestId as u16,
                v,
            ))
            .unwrap()
        };
        assert_eq!(
            missing_form("prop.testId", &[], false, property),
            Some("two distinct values")
        );
    }
}

fn draw(source: &str) {
    let base = contract::compile(source).unwrap();
    let styles = StyleId::ALL
        .into_iter()
        .map(|s| {
            (
                s as u16,
                format!("style.{}", s.name()),
                matches!(s.codec(), StyleCodec::Dimension | StyleCodec::LineHeight),
            )
        })
        .collect::<Vec<_>>();
    let props = PropId::ALL
        .into_iter()
        .map(|p| {
            (
                p as u16,
                format!("prop.{}", p.name()),
                p == PropId::ReachMargin,
            )
        })
        .collect();
    let mut failures = Vec::new();
    for (kind, inventory, fields) in [
        (
            BindingKind::Style,
            styles,
            generated::matrix::window_styles(),
        ),
        (BindingKind::Prop, props, properties()),
    ] {
        for (id, key, percentage) in inventory {
            let forms = fields
                .iter()
                .find(|f| f.0 == id)
                .map_or(&[][..], |f| &f.2[..]);
            for place in ["port", "row", "child"] {
                let plan = |v: &Value| bind(&base, place, kind, id, v);
                if let Some(missing) = missing_form(&key, forms, percentage, |v| {
                    exact_core_link::admit(&plan(v)).unwrap()
                }) {
                    failures.push(format!("{place} {key} lacks {missing}"));
                }
                for v in forms {
                    let plan = plan(v);
                    if exact_core_link::admit(&plan).unwrap().missing.is_empty() {
                        if let Err(why) = exercise(&plan) {
                            failures.push(format!("{place} {key} {v:?}: {why}"));
                        }
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn fractional_vertical_insets_cannot_accumulate_in_the_window() {
    for edge in [
        "padding-top",
        "padding-bottom",
        "margin-top",
        "margin-bottom",
    ] {
        for depth in ["row", "child"] {
            let source = WINDOW.replace("range(32)", "range(1000)").replace(
                &format!("testId=\"{depth}\""),
                &format!("testId=\"{depth}\" {edge}=\"7%\""),
            );
            let plan = match contract::compile(&source) {
                Ok(plan) => plan,
                Err(e) if depth == "row" && edge.starts_with("margin-") => {
                    assert_eq!(e.id, "lower-collection-flow");
                    assert!(
                        e.message.contains(edge) && e.message.contains("fixed"),
                        "{e}"
                    );
                    continue;
                }
                Err(e) => panic!("{depth} {edge}: {e}"),
            };
            let admission = exact_core_link::admit(&plan).unwrap();
            if admission.missing.is_empty() {
                let (mut core, mut current) = list_hosts(&plan).unwrap();
                let mut run = Run::default();
                open(&mut run, &mut core, &mut current);
                fn move_port(
                    host: &mut Host<impl Engine + Deadlines>,
                    motion: ScrollMotion,
                ) -> ScrollPosition {
                    let node = generated::find(host, "port").unwrap();
                    assert_eq!(
                        host.send(Event::Scroll {
                            node,
                            motion,
                            position: None
                        })
                        .1,
                        Verdict::Accepted
                    );
                    let Cause::Event(Event::Scroll {
                        position: Some(p), ..
                    }) = host.engine.turns(0).pop().unwrap().cause
                    else {
                        panic!("end did not report its position")
                    };
                    p
                }
                let trace =
                    [ScrollMotion::End, ScrollMotion::By(-48.), ScrollMotion::End].map(|motion| {
                        let a = move_port(&mut core, motion);
                        let b = move_port(&mut current, motion);
                        (a, b, (a.maximum - b.maximum) * 64.)
                    });
                assert!(
                    trace.iter().all(|(a, b, _)| a == b),
                    "{depth} {edge} = 7%: (core, current, units) {trace:?}"
                );
            } else {
                let reason = match list_hosts(&plan) {
                    Err(e) => e,
                    Ok(_) => panic!("refused plan mounted"),
                };
                assert!(
                    reason.contains("list.row-percentage-inset") && reason.contains("fixed"),
                    "{reason}"
                );
            }
        }
    }
}

#[test]
fn percentage_spacing_on_eager_siblings_and_nested_rows_agrees_or_names_the_repair() {
    for style in [
        "padding-top=\"7%\"",
        "margin-bottom=\"7%\"",
        "height=\"7%\"",
    ] {
        let siblings = format!("      view {style}\n        view height=24\n").repeat(32);
        let nested = format!("      for i in range(32) key=i\n        view\n          if i == i\n            view {style}\n              view height=24\n");
        for (kind, content) in [("siblings", siblings), ("nested", nested)] {
            let source = format!("component App\n  view\n    list listStyle=\"none\" height=96 width=120 testId=\"port\"\n{content}");
            let plan = contract::compile(&source).unwrap();
            let missing = exact_core_link::admit(&plan).unwrap().missing;
            if missing.is_empty() {
                exercise(&plan).unwrap_or_else(|e| panic!("{kind} {style}: {e}"));
            } else {
                let key = if style.starts_with("height") {
                    "list.row-percentage-height"
                } else {
                    "list.row-percentage-inset"
                };
                assert!(missing.contains_key(key), "{kind} {style}: {missing:?}");
                let reason = list_hosts(&plan).err().expect("refusal at construction");
                assert!(reason.contains(key) && reason.contains("fixed"), "{reason}");
            }
        }
    }
}

/// A percentage height under a windowed row resolves against the nearest fixed height
/// below the port. Each row shape is drawn with a 50% height, min-height and max-height
/// child on both engines: a block, column, grid or fixed-height row agrees and is
/// compared. An automatic horizontal flex row, wrapping or not, before any fixed height
/// gives a 50% child 16 px (a 32 px maximum 32 px) on the core and 24 px on the current
/// engine, and is refused by name, through an automatic box as directly. A fixed height
/// between that row and the child decides it, as it does for a measured text.
#[test]
fn a_percentage_descendant_measures_against_an_automatic_window_row() {
    let refused = Some("list.window-flex-percentage-height");
    for (row, between, wants) in [
        ("view", None, None),
        ("row", None, refused),
        ("row height=48", None, None),
        ("row", Some("view height=48"), None),
        ("column", None, None),
        ("view display=\"grid\"", None, None),
        ("row flex-wrap=\"wrap\"", None, refused),
        ("row flex-wrap=\"wrap\"", Some("view height=48"), None),
        ("row", Some("view"), refused),
        ("column", Some("view"), None),
    ] {
        for bound in ["height", "min-height", "max-height"] {
            let other = if bound == "height" { "" } else { " height=32" };
            let child = format!("view {bound}=\"50%\"{other} testId=\"child\"");
            let child = match between {
                Some(fixed) => format!("{fixed}\n            {child}\n              view height=16\n          view height=48"),
                None => format!("{child}\n            view height=16\n          view height=48"),
            };
            let source = WINDOW
                .replace("view height=24 testId", &format!("{row} testId"))
                .replace("view height=8 testId=\"child\"", &child);
            let plan = contract::compile(&source).unwrap();
            let shape = format!("{row} {between:?} {bound}");
            match wants {
                Some(key) => {
                    let reason = list_hosts(&plan).err().expect(&shape);
                    assert!(
                        reason.contains(key) && reason.contains("fixed"),
                        "{shape}: {reason}"
                    );
                }
                None => exercise(&plan).unwrap_or_else(|d| panic!("{shape}: {d}")),
            }
        }
    }
}

#[test]
fn an_image_in_list_content_names_the_missing_row_support() {
    for source in [
        WINDOW.to_owned(),
        WINDOW.replace("virtualized=true estimated-item-height=32 ", ""),
    ] {
        let source = source.replace("view height=8", "image \"row.png\" width=8 height=8");
        let plan = contract::compile(&source).unwrap();
        let gaps = exact_core_link::admit(&plan).unwrap().missing;
        assert_eq!(gaps.get("list.row-image"), Some(&1));
    }
}
