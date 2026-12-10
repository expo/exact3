#[path = "support/core_runner.rs"]
pub(crate) mod exact_runner;
use exact_kernel::{Kernel, NodeType, PropId, StyleId};
use exact_runner::{DataError, DataSource, Event, Runner, Value};

struct NoData;
impl DataSource for NoData {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
}

#[test]
fn retired_press_paints_name_the_active_property() {
    for (retired, property, sample) in [
        (
            "-exact-press-background-color",
            "background-color",
            "\"#ff0000\"",
        ),
        ("-exact-press-color", "color", "\"#ff0000\""),
        ("-exact-press-scale", "scale", "0.94"),
    ] {
        for source in [
            format!("component App\n  view\n    button {retired}={sample}\n      text \"Go\"\n"),
            format!("style Feedback\n  {retired}={sample}\ncomponent App\n  view\n    button class=Feedback\n      text \"Go\"\n"),
        ] {
            let error = contract::compile(&source).unwrap_err();
            assert_eq!(error.id, "lower-unknown-attr", "{source}: {error}");
            assert!(error.message.contains(":active"), "{error}");
            assert!(error.message.contains(property), "{error}");
            assert!(error.message.contains("contract migrate"), "{error}");
            // A style's press factor is refused: a node in another file may
            // name the style over a `scale` of its own, which this file does
            // not show. Every other retired row migrates and compiles.
            let styled_scale = retired == "-exact-press-scale" && source.starts_with("style ");
            match contract_syntax::migrate::migrate(&source) {
                Err(errors) if styled_scale => {
                    let messages: Vec<_> = errors.iter().map(|e| e.message.as_str()).collect();
                    assert!(
                        messages.iter().any(|m| m.contains("may name the style `Feedback`")),
                        "{messages:?}"
                    );
                }
                Ok(migrated) if !styled_scale => {
                    contract::compile(&migrated)
                        .unwrap_or_else(|error| panic!("{migrated}: {error}"));
                }
                other => panic!("{source}: {other:?}"),
            }
        }
    }
}

#[test]
fn active_properties_keep_native_buttons_and_leave_their_base_face_native() {
    let mut failures = Vec::new();
    for appearance in ["", "appearance=\"auto\""] {
        for (name, target, id) in [
            (
                "background-color",
                "\"#1265df\"",
                StyleId::PressBackgroundColor,
            ),
            ("color", "\"#ffffff\"", StyleId::PressColor),
            ("opacity", "0.4", StyleId::PressOpacityTo),
            ("scale", "0.94", StyleId::PressScale),
        ] {
            let source = format!(
                "component App\n  state on = false\n  action toggle\n    on = not on\n  view\n    button {appearance} press=toggle testId=\"button\"\n      :active\n        {name} = (on ? {target} : none)\n      text \"Go\"\n"
            );
            let plan = match contract::compile(&source) {
                Ok(plan) => plan,
                Err(e) => {
                    failures.push(format!("{appearance} {name}: {e}"));
                    continue;
                }
            };
            let mut r = Runner::boot(
                plan,
                NoData,
                Kernel::with_monospace(),
                Default::default(),
                "/",
            )
            .unwrap();
            let key = r.kernel().find_by_test_id("button")[0];
            let node = r.kernel().node_by_key(key).unwrap();
            if node.node_type != NodeType::Control || node.props.str(PropId::Type) != Some("button")
            {
                failures.push(format!(
                    "{appearance} {name}: active styling replaced the native button"
                ));
                continue;
            }
            let view = node.id;
            let face = r.kernel().press_face(view).unwrap();
            assert!(
                !node.style.mask.has(id),
                "the conditional override starts absent"
            );
            r.dispatch(view, Event::Press).unwrap();
            let node = r.kernel().node_by_key(key).unwrap();
            assert_eq!(node.node_type, NodeType::Control);
            assert!(
                node.style.mask.has(id),
                "{name}: the target updates while the control stays native"
            );
            assert_eq!(
                r.kernel().press_face(view).unwrap(),
                face,
                "active styling leaves the native base face intact"
            );
            r.dispatch(view, Event::Press).unwrap();
            assert!(!r.kernel().node_by_key(key).unwrap().style.mask.has(id));
            assert_eq!(r.kernel().press_face(view).unwrap(), face);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
