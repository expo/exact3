//! The declared HTTP source link for format-6 plans.
#![forbid(unsafe_code)]

use exact_core_data::{Answer, Failure, FetchLink, HttpRequest};
use exact_js_value::{PlanShapes, Shape};

mod select;
use exact_plan::{FetchesRow, Plan, TypesId, Value};
pub use select::paged::{
    decode_bound_paged, decode_bound_paged_spelled, normalized_request_url, DecodedPage,
    PageFailure, PageReply,
};
pub use select::Counts;
use serde_json::Value as Json;
use std::fmt::Write;

pub const FETCHES: FetchLink = FetchLink {
    request,
    page: None,
    reply,
    failure: None,
};
pub const FAILURE_RECORDS: FetchLink = FetchLink {
    failure: Some(failure),
    ..FETCHES
};

fn failure(plan: &Plan, row: &FetchesRow, ty: TypesId, body: &[u8]) -> exact_core_data::Failure {
    use exact_core_data::Failure;
    use exact_js_value::declared::{project, Error};
    match project(plan, row, ty, body) {
        Err(Error::Shape(message)) => Failure::new("shape", &message, ""),
        Err(Error::Data(message, reason)) => Failure::new("error", &message, &reason),
        Err(Error::Unavailable(message)) => Failure::new("error", &message, ""),
        Ok(_) => Failure::unspecified(),
    }
}

fn request(
    plan: &Plan,
    row: &FetchesRow,
    args: &[Value],
    seal: Option<&str>,
) -> Result<HttpRequest, Failure> {
    let source = plan.str(plan.sources[row.source.0 as usize].name);
    if plan.str(row.origin) == Plan::SERVING_ORIGIN {
        return Err(Failure::new(
            "refused",
            &format!("{source}: {}", Plan::MISSING_SERVING_ORIGIN),
            "",
        ));
    }
    let fields: Vec<_> = plan.fetch_parts(row.params).map(|(n, _)| n).collect();
    let argument = |name: &str| {
        let value = args.get(fields.iter().position(|&field| field == name)?)?;
        match value {
            Value::Number(n) => Some(exact_num::js(*n)),
            Value::Bool(b) => Some(b.to_string()),
            _ => value.as_str().map(str::to_owned),
        }
    };
    let url =
        expand(plan.str(row.url), |name| argument(name).map(|s| encode(&s))).ok_or_else(|| {
            Failure::new(
                "error",
                &format!("{source}: an argument its URL names is not text"),
                "",
            )
        })?;
    let mut headers = Vec::new();
    for (name, expression) in plan.fetch_parts(row.headers) {
        let value = expand(expression, |part| match part.strip_prefix("secret:") {
            Some(secret_name) => seal.map(|seal| format!("\u{1}{seal}{secret_name}\u{1}")),
            None => argument(part),
        })
        .ok_or_else(|| Failure::new("refused", &format!("{source}: the kept secret `` its header `{name}` names is absent or not granted, so nothing was sent"), ""))?;
        if value.contains(['\r', '\n', '\0']) {
            return Err(Failure::new(
                "error",
                &format!("{source}: the header `{name}` would have a line break"),
                "",
            ));
        }
        headers.push((name.to_owned(), value));
    }
    fn default_header(headers: &mut Vec<(String, String)>, key: &str) {
        if !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(key))
        {
            headers.push((key.to_owned(), "application/json".into()));
        }
    }
    default_header(&mut headers, "Accept");
    let mut body = String::new();
    let encoding = plan.str(row.body);
    if !encoding.is_empty() {
        let signature = &plan.sources[row.source.0 as usize];
        let mut shapes = PlanShapes::new(plan);
        let mut variables = serde_json::Map::new();
        for ((name, arg), ty) in fields.into_iter().zip(args).zip(signature.params.iter()) {
            let shape = shapes
                .shape(plan.source_param(ty).ty)
                .map_err(|why| Failure::new("error", &why, ""))?;
            variables.insert(
                name.into(),
                exact_js_value::to_json(arg, &shape).map_err(|why| {
                    Failure::new("error", &format!("{source}: `{name}`: {why}"), "")
                })?,
            );
        }
        let json = if encoding == "graphql" {
            serde_json::json!({ "query": plan.str(row.document), "variables": variables })
        } else {
            Json::Object(variables)
        };
        encode_json(&json, &mut body);
        default_header(&mut headers, "Content-Type");
    }
    Ok(HttpRequest {
        method: plan.str(row.method).to_owned(),
        url,
        headers,
        body: body.into_bytes(),
    })
}

fn expand(template: &str, fill: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some((text, argument)) = rest.split_once('{') {
        out.push_str(text);
        let (name, tail) = argument.split_once('}')?;
        out.push_str(&fill(name)?);
        rest = tail;
    }
    out.push_str(rest);
    Some(out)
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            write!(out, "%{b:02X}").expect("write into a string");
        }
    }
    out
}

fn encode_json(json: &Json, out: &mut String) {
    match json {
        Json::Number(n) => exact_num::push_js(n.as_f64().expect("JSON number"), out),
        Json::Array(values) => {
            out.push('[');
            for (i, value) in values.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                encode_json(value, out);
            }
            out.push(']');
        }
        Json::Object(fields) => {
            out.push('{');
            for (i, (key, value)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).expect("encode an object key"));
                out.push(':');
                encode_json(value, out);
            }
            out.push('}');
        }
        value => out.push_str(&value.to_string()),
    }
}

pub const fn with_pages(link: FetchLink) -> FetchLink {
    FetchLink {
        page: Some(if link.failure.is_some() {
            page::<true>
        } else {
            page::<false>
        }),
        ..link
    }
}

fn page<const REPORT: bool>(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    budget: (u64, usize),
) -> Answer {
    let left = std::cell::Cell::new(Ok(budget));
    let (value, _) = with_selection(plan, row, ty, None, |sel| {
        select::select_with(
            body,
            sel,
            select::Page {
                plan,
                ty,
                left: &left,
            },
        )
    });
    let source = || plan.str(plan.sources[row.source.0 as usize].name);
    let shape = |why: String| Failure::new("shape", &format!("{}: {why}", source()), "");
    match (left.get(), value) {
        (Err(select::Limit::Aggregate), _) => Err(Failure::page_limit()),
        (Ok(_), Some(v)) if v.conforms(plan, ty) => Ok(v),
        _ if !REPORT => Err(Failure::unspecified()),
        (Err(select::Limit::List(maximum)), _) => Err(shape(format!(
            "list exceeds the declared maximum {maximum}"
        ))),
        (Ok(_), Some(v)) => Err(shape(exact_plan::mismatch(plan, &v, ty))),
        (Ok(_), None) => {
            use exact_js_value::declared::{graphql_error, pointer};
            let json: Json = serde_json::from_slice(body).map_err(|e| {
                Failure::new(
                    "error",
                    &format!("{}: the reply is not JSON: {e}", source()),
                    "",
                )
            })?;
            if plan.str(row.body) == "graphql" {
                if let Some((message, code)) = graphql_error(&json) {
                    return Err(Failure::new(
                        "error",
                        &format!("{}: {message}", source()),
                        &code,
                    ));
                }
            }
            let path = plan.str(row.pointer);
            Err(shape(if pointer(&json, path).is_none() {
                format!("the reply has nothing at `{path}`")
            } else {
                format!("the reply does not match {}", plan.str(plan.type_(ty).name))
            }))
        }
    }
}

fn reply(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> Option<Value> {
    decode(plan, row, ty, body, held).0
}

/// The reply projected against the destination type, with the work it took. What it
/// leaves equal to `held` is `held`'s own allocation; a value shared with `held` already
/// conforms.
pub fn decode(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> (Option<Value>, select::Counts) {
    let (value, counts) = selected::<select::Converted>(plan, row, ty, body, held);
    (value.filter(|v| conforms(plan, ty, v, held)), counts)
}

/// The reply projected against the destination type for a reply bound to a collection,
/// with the work it took: [`decode`] with each selected `number` handed over as a string
/// holding its lexeme exactly as the body spells it (`1e3`, `-0`, `12.50`,
/// `9007199254740993`), for the store's converter to apply the number rules. The lexeme
/// has passed the JSON number grammar and nothing more, so one no `f64` holds (`1e400`)
/// is handed over, not refused; a number the type does not select is validated as
/// [`decode`] validates it, so a document `decode` refuses is refused here too. A bound
/// reply is compared in the store, so nothing here reads a held value. Where a member is
/// duplicated and its first list fails on a type error, that list's remaining elements
/// are validated as ignored, so their order decides the reply: `[false,1e400]` is
/// refused and `[1e400,false]` is not.
pub fn decode_bound(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
) -> (Option<Value>, select::Counts) {
    let (value, _, counts) = decode_bound_flat(plan, row, ty, body);
    (value, counts)
}

/// As [`decode_bound`], with the first shape refusal in the selected flat list.
pub fn decode_bound_flat(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
) -> (Option<Value>, Option<MappedFieldFailure>, select::Counts) {
    let mut failure = None;
    let (value, counts) = with_selection(plan, row, ty, None, |sel| {
        select::select_spelled(body, sel, &mut failure)
    });
    let value = value.filter(|v| select::conforms_spelled(plan, ty, v));
    (value, failure, counts)
}

/// The kind mismatch found at a declared field's path.
/// Its row and field places are zero-based.
pub use select::MappedFieldFailure;

/// Project a list with one RFC 6901 pointer per field. An empty entry uses the field name.
pub fn decode_bound_mapped(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    field_pointers: &[String],
    body: &[u8],
) -> (Option<Result<Value, MappedFieldFailure>>, select::Counts) {
    let (value, counts) = with_selection(plan, row, ty, None, |sel| {
        select::select_mapped(body, sel, field_pointers)
    });
    (
        value.filter(|v| {
            v.as_ref()
                .map_or(true, |v| select::conforms_spelled(plan, ty, v))
        }),
        counts,
    )
}

/// The reply at the row's pointer as the type selects it, each number as `P` reads it.
#[inline(always)]
fn selected<P: select::Numbers + Default>(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> (Option<Value>, select::Counts) {
    with_selection(plan, row, ty, held, |sel| select::select::<P>(body, sel))
}

#[inline(always)]
fn selected_listed<P: select::Numbers + Default>(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> (Option<Value>, bool) {
    let mut shifted = false;
    let (value, _) = with_selection(plan, row, ty, held, |sel| {
        let (v, s) = select::select_listed::<P>(body, sel);
        shifted = s;
        (v, select::Counts::default())
    });
    (value, shifted)
}

#[inline(always)]
fn with_selection<T>(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    held: Option<&Value>,
    f: impl FnOnce(&select::Selection<'_>) -> (Option<T>, select::Counts),
) -> (Option<T>, select::Counts) {
    let refused = (None, select::Counts::default());
    let Ok(shape) = Shape::from_plan(plan, ty) else {
        return refused;
    };
    let path = plan.str(row.pointer);
    let pointer: Vec<String> = if path.is_empty() {
        Vec::new()
    } else {
        let Some(tokens) = path.strip_prefix('/') else {
            return refused;
        };
        tokens
            .split('/')
            .map(|token| token.replace("~1", "/").replace("~0", "~"))
            .collect()
    };
    let selection = select::Selection {
        pointer: &pointer,
        shape: &shape,
        errors: plan.str(row.body) == "graphql",
        held,
        #[cfg(test)]
        repeat: false,
    };
    f(&selection)
}

/// Whether `v` conforms to `ty`; what it shares with `held`, which conforms, is not read.
fn conforms(plan: &Plan, ty: TypesId, v: &Value, held: Option<&Value>) -> bool {
    if held.is_some_and(|h| select::identical(v, h)) {
        return true;
    }
    let row = plan.type_(ty);
    match (row.kind, v, held) {
        (exact_plan::TypeKind::List, Value::List(items), Some(Value::List(kept))) => {
            let Some(elem) = row.elem else { return false };
            plan.list_length_violation(ty, items.len()).is_none()
                && (items.iter().enumerate()).all(|(i, x)| conforms(plan, elem, x, kept.get(i)))
        }
        _ => v.conforms(plan, ty),
    }
}

mod listed;
pub use listed::{listed, listing};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_without_a_serving_origin_explains_the_missing_grant() {
        let source = r#"source load() -> string:
  url "/api/text"
  origin serving
component App:
  resource answer = load() as shape string
  view:
    text answer
"#;
        let plan = contract::compile(source).unwrap();
        let error = request(&plan, &plan.fetches[0], &[], None).err().unwrap();
        assert_eq!(
            error.message(),
            Some(format!("load: {}", Plan::MISSING_SERVING_ORIGIN).as_str())
        );
    }
}
