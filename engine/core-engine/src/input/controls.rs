use exact_plan::Value;
use exact_scene::Kind;

pub(super) fn payload(
    node_kind: Option<Kind>,
    value: &str,
    properties: impl FnOnce() -> Option<exact_core::scene_delta::Properties>,
) -> Option<(Value, String)> {
    Some(match node_kind {
        Some(Kind::Checkbox | Kind::Switch) => {
            let b = matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "true" | "1" | "on"
            );
            (
                Value::Bool(b),
                if b {
                    "true".to_owned()
                } else {
                    "false".to_owned()
                },
            )
        }
        #[cfg(any(not(exact_core_product), exact_file_input))]
        Some(Kind::File) => {
            let multiple = properties().is_some_and(|props| {
                props.flag(exact_core_plan::vocab::PropId::Multiple as u16) == Some(true)
            });
            let files = picked_files(value, multiple)?;
            (files, String::new())
        }
        Some(Kind::Range) => {
            let Ok(parsed) = value.trim().parse::<f64>() else {
                return None;
            };
            if !parsed.is_finite() {
                return None;
            }
            let sanitized = properties()
                .map(|row| {
                    let (min, max, step) = crate::carried::range_bounds_from_props(&row);
                    crate::carried::sanitize_range_value(min, max, step, parsed)
                })
                .unwrap_or(parsed);
            (Value::Number(sanitized), format!("{sanitized}"))
        }
        _ => (Value::str(value), value.to_owned()),
    })
}

// Import URLs stay on the device. Each selected file contributes four UTF-8
// fields. A filename can include newlines but never a NUL. Picked fields
// follow contract/types/src/selection.rs, including absent media metrics.
#[cfg(any(not(exact_core_product), exact_file_input))]
fn picked_files(wire: &str, multiple: bool) -> Option<exact_plan::Value> {
    let mut fields = wire.split('\0');
    let mut files = Vec::new();
    while let Some(path) = fields.next() {
        let name = fields.next()?;
        let mime = fields.next()?;
        let size = fields.next()?.parse::<u64>().ok()?;
        let relative = path.strip_prefix("app:/tmp/picked/")?;
        if relative
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
            || name.is_empty()
            || name.contains('/')
            || mime.is_empty()
            || size > (1 << 53) - 1
            || (!multiple && !files.is_empty())
        {
            return None;
        }
        files.push(Value::record(vec![
            Value::str(path),
            Value::str(name),
            Value::str(mime),
            Value::Number(size as f64),
            Value::Option(None),
            Value::Option(None),
            Value::Option(None),
        ]));
    }
    Some(Value::list(files))
}

#[cfg(all(test, any(not(exact_core_product), exact_file_input)))]
#[test]
fn file_picker_rejects_incomplete_or_unexpected_selections() {
    let file = "app:/tmp/picked/key/0\0fruit.png\0image/png\x0012";
    assert!(picked_files(file, false).is_some());
    for wire in [
        "",
        "tmp\0a\0b",
        "app:/tmp/picked/../0\0n\0m\x000",
        "file:///tmp/a\0n\0m\x000",
    ] {
        assert!(picked_files(wire, true).is_none());
    }
    assert!(picked_files(&format!("{file}\0{file}"), false).is_none());
}
