//! The pages rendered at build, and a type's zero: what the compiled module
//! tells the renderers and the runtime about a route before any answer.
use exact_plan::Plan;

/// Build routes: their locations or enumeration calls, as JSON (LLP 1048.003 D5, LLP 1235 D2).
pub(super) fn build_pages(plan: &Plan) -> String {
    let mut rows = Vec::new();
    for r in plan
        .routes
        .iter()
        .filter(|r| r.render == exact_plan::RenderPolicy::Build)
    {
        if let Some(values) = plan.route_static_pages(r) {
            let pattern = plan.str(r.pattern);
            for value in values {
                if !matches!(value.as_str(), "" | "." | "..") {
                    let encoded = encode_uri_component(&value);
                    let location: String = pattern
                        .split('/')
                        .map(|seg| {
                            if seg.starts_with(':') {
                                encoded.as_str()
                            } else {
                                seg
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("/");
                    rows.push(format!(
                        "{{\"location\":{},\"notfound\":false}}",
                        serde_json::to_string(&location).unwrap(),
                    ));
                }
            }
            continue;
        }
        if !plan.str(r.pages).is_empty() {
            let args = exact_plan::Value::from_bytes(plan.bytes(r.pages_args)).unwrap();
            let mut json = String::new();
            exact_data_seam::encoding::value_json(&args, &mut json);
            rows.push(format!(
                "{{\"name\":{},\"pattern\":{},\"source\":{},\"args\":{json}}}",
                serde_json::to_string(plan.str(r.name)).unwrap(),
                serde_json::to_string(plan.str(r.pattern)).unwrap(),
                serde_json::to_string(plan.str(r.pages)).unwrap(),
            ));
            continue;
        }
        let location = if r.notfound {
            "/404"
        } else {
            plan.str(r.pattern)
        };
        rows.push(format!(
            "{{\"location\":{},\"notfound\":{}}}",
            serde_json::to_string(location).unwrap(),
            r.notfound
        ));
    }
    format!("[{}]", rows.join(","))
}

/// The type's zero, as the runner's `zero` makes it.
pub(super) fn zero(plan: &Plan, ty: exact_plan::TypesId) -> String {
    let t = &plan.types[ty.0 as usize];
    match t.kind {
        exact_plan::TypeKind::Number => "0".into(),
        exact_plan::TypeKind::Bool => "!1".into(),
        exact_plan::TypeKind::String => serde_json::to_string(
            t.fields
                .iter()
                .next()
                .map_or("", |f| plan.str(plan.field(f).name)),
        )
        .unwrap(),
        exact_plan::TypeKind::Unit | exact_plan::TypeKind::Option => "null".into(),
        exact_plan::TypeKind::List => "[]".into(),
        exact_plan::TypeKind::Record => format!(
            "[{}]",
            t.fields
                .iter()
                .map(|f| zero(plan, plan.fields[f.0 as usize].ty))
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

fn encode_uri_component(value: &str) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 15) as usize] as char);
        }
    }
    out
}
