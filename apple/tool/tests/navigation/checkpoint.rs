use super::{json, paint_capture, rgb, Value};

#[derive(Debug)]
pub(super) struct Finding {
    pub(super) state: usize,
    pub(super) assertion: &'static str,
    detail: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            formatter,
            "state {} {} {}",
            self.state, self.assertion, self.detail
        )
    }
}

pub(super) fn compare(row: &Value, expected: &[Value]) -> Vec<Finding> {
    let mut failures = vec![];
    let rows = row["walk"].as_array().expect("walk records");
    if rows.len() != expected.len() {
        failures.push(Finding {
            state: rows.len(),
            assertion: "state-count",
            detail: format!("{} states instead of {}", rows.len(), expected.len()),
        });
    }
    for (i, (actual, expected)) in rows.iter().zip(expected).enumerate() {
        let mut fail = |assertion, detail| {
            failures.push(Finding {
                state: i,
                assertion,
                detail,
            })
        };
        if actual["url"] != expected["url"] {
            fail(
                "route",
                format!("{} expected {}", actual["url"], expected["url"]),
            );
        }
        if let Some(handoff) = actual.get("handoff") {
            if handoff["url"] != expected["url"] {
                fail(
                    "handoff-route",
                    format!("{} expected {}", handoff["url"], expected["url"]),
                );
            }
            if handoff["recognized"] != true {
                fail(
                    "handoff-paint",
                    format!("unrecognized frame {}", handoff["screenshot"]),
                );
            }
        }
        let labels = actual["labels"].as_array().unwrap();
        let mut texts: Vec<_> = labels
            .iter()
            .filter(|l| {
                ["first", "second", "detail"].contains(&l["text"].as_str().unwrap_or(""))
                    && l["shown"] == true
                    && l["ink"].as_u64().unwrap() > 0
            })
            .map(|l| l["text"].clone())
            .collect();
        texts.sort_by_key(Value::to_string);
        if json!(texts) != expected["texts"] {
            fail(
                "content",
                format!("{texts:?} expected {}", expected["texts"]),
            );
        }
        let selected: Vec<_> = labels
            .iter()
            .filter(|l| l["selected"] == true)
            .map(|l| l["text"].clone())
            .collect();
        if selected != vec![expected["selected"].clone()] {
            fail(
                "selected",
                format!("{selected:?} expected {}", expected["selected"]),
            );
        }
        if let Some(queries) = actual["queries"].as_object() {
            let mut texts: Vec<_> = queries
                .values()
                .flat_map(|v| v.as_array().unwrap().iter().cloned())
                .collect();
            texts.sort_by_key(Value::to_string);
            if json!(texts) != expected["texts"] {
                fail(
                    "observed-texts",
                    format!("{texts:?} expected {}", expected["texts"]),
                );
            }
        }
        for name in expected["texts"].as_array().unwrap() {
            let label = labels
                .iter()
                .find(|l| l["text"] == *name && l["shown"] == true);
            if label.is_none() {
                fail(
                    "destination-geometry",
                    format!("{name} is missing or outside the viewport"),
                );
            }
            if let Some(label) = label {
                if let (Some(wanted), Some(actual)) =
                    (expected.get("paint"), label.get("presentedRGB"))
                {
                    let (actual, wanted) = (rgb(actual), rgb(wanted));
                    if !paint_capture::near(actual, wanted) {
                        fail("root-paint", format!("{actual:?} expected {wanted:?}"));
                    }
                }
            }
        }
        if actual["refusal"] != "" {
            fail("refusal", actual["refusal"].to_string());
        }
    }
    failures
}

const FIRST: [u8; 3] = [30, 100, 70];
const SECOND: [u8; 3] = [60, 40, 160];

pub(super) fn capture_handoff(
    device: &super::Simulator,
    documents: &super::Path,
    name: &str,
    pid: i32,
) -> super::Result<Value> {
    let mut state = device.tree_in(documents, &format!("{name}.handoff"), pid)?;
    let path = device.screenshot(&format!("{name}.handoff.png"))?;
    let pixel = super::Screenshot::open(&path).center();
    state["recognized"] = json!([FIRST, SECOND]
        .iter()
        .any(|color| paint_capture::near(pixel, *color)));
    state["screenshot"] = json!(path);
    super::fs::write(documents.join(format!("{name}.resume")), []).map_err(|e| e.to_string())?;
    Ok(state)
}

#[test]
#[ignore = "samples held and arrived tab surfaces on an owned iOS simulator"]
fn sampled_tab_handoff_keeps_covered_frames() -> super::Result<()> {
    use super::*;
    prepare_native()?;
    let template = include_str!("tabbed.contract").replace(
        "navigationBar=\"none\"",
        "navigationBar=\"none\" background-color=(e.name == \"first\" ? \"#1e6446\" : \"#3c28a0\")",
    );
    let source = source_with(&template, "sampled-handoff", "", false, false);
    let product = build::build_app_from(
        Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "phase-sampled-handoff",
        &source,
    )?;
    let mut device = Simulator::named(&format!("tab-handoff-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for marker in ["visible", "covered"] {
            let steps = [json!({"press":"Second", "sample-handoff":marker})];
            let mut expected = oracle(&source, "/", &steps);
            expected[0]["paint"] = json!(FIRST);
            expected[1]["paint"] = json!(SECOND);
            let row = paint_capture::walk(
                &mut device,
                &product,
                &steps,
                None,
                |state, index, scale, shot| {
                    paint_capture::root_paint_is_ready(state, &expected[index], scale, shot)
                },
            )?;
            let findings = compare(&row, &expected);
            let reasons: Vec<_> = findings.iter().map(|f| f.assertion).collect();
            let want: &[&str] = if marker == "covered" {
                &["handoff-paint"]
            } else {
                &[]
            };
            if reasons != want {
                return Err(format!("{marker}: {findings:?}").into());
            }
        }
        Ok(())
    })();
    device.delete()?;
    result
}

#[test]
fn route_geometry_and_handoff_fail_independently() {
    let expected = [json!({"url":"/second","selected":"Second","texts":["second"],"paint":SECOND})];
    let state = json!({"url":"/second","refusal":"","labels":[
        {"text":"second","shown":true,"ink":24,"presentedRGB":SECOND},
        {"text":"Second","shown":true,"selected":true,"ink":16}
    ],"handoff":{"url":"/second","recognized":true,"screenshot":"handoff.png"}});
    let findings = |state: Value| {
        compare(&json!({"walk":[state]}), &expected)
            .into_iter()
            .map(|f| f.assertion)
            .collect::<Vec<_>>()
    };
    assert!(findings(state.clone()).is_empty());
    let mut wrong = state.clone();
    wrong["url"] = json!("/");
    assert_eq!(findings(wrong), ["route"]);
    let mut hidden = state.clone();
    hidden["labels"][0]["shown"] = json!(false);
    assert_eq!(findings(hidden), ["content", "destination-geometry"]);
    let mut covered = state;
    covered["handoff"]["recognized"] = json!(false);
    assert_eq!(findings(covered), ["handoff-paint"]);
}
