//! Declared fetch request construction and reply projection (LLP 1091).
use super::failure::FailureCode;
use super::request::{Outcome, Request, Response};
use super::source::DataError;
use exact_js_value::Shape;
use exact_plan::fetch_template::{self as template, Part};
use exact_plan::{FetchesRow, Plan, TypesId, Value};
use serde_json::Value as Json;

fn failed(code: FailureCode, message: String) -> DataError {
    DataError::Failed(code, message, String::new())
}

/// Decode a declared source using its pointer, projection and failure vocabulary.
pub fn decode_source_reply(
    plan: &Plan,
    ty: TypesId,
    source: &str,
    outcome: Outcome,
) -> Result<Value, DataError> {
    let row = plan.fetch_named(source).expect("a declared source");
    decode_reply_of(plan, row, ty, source, outcome)
}

/// [`decode_source_reply`] by the source's fetch row `row`, named `source`.
pub fn decode_reply_of(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    source: &str,
    outcome: Outcome,
) -> Result<Value, DataError> {
    let body = match outcome {
        Outcome::Response(Response { status, body, .. }) if (200..300).contains(&status) => body,
        Outcome::Response(Response { status, .. }) => {
            return Err(failed(
                FailureCode::Error,
                format!("{source}: HTTP {status} from {}", plan.str(row.origin)),
            ))
        }
        Outcome::Failed { kind, message } => {
            return Err(failed(FailureCode::of_kind(kind), message))
        }
        _ => return Err(failed(FailureCode::Error, format!("{source}: no response"))),
    };
    exact_js_value::declared::project(plan, row, ty, &body).map_err(|why| match why {
        exact_js_value::declared::Error::Shape(message) => failed(FailureCode::Shape, message),
        exact_js_value::declared::Error::Data(message, reason) => {
            DataError::Failed(FailureCode::Error, message, reason)
        }
        exact_js_value::declared::Error::Unavailable(message) => DataError::Unavailable(message),
    })
}

/// Form a declared request; unavailable secrets refuse admission before any work leaves.
pub fn declared_request(
    plan: &Plan,
    source: &str,
    args: &[Value],
    read_secret: impl Fn(&str) -> Option<String>,
) -> Result<Request, DataError> {
    let row = plan.fetch_named(source).expect("a declared source");
    request_of(plan, row, source, args, read_secret)
}

/// [`declared_request`] by the source's fetch row `row`, named `source`.
pub fn request_of(
    plan: &Plan,
    row: &FetchesRow,
    source: &str,
    args: &[Value],
    read_secret: impl Fn(&str) -> Option<String>,
) -> Result<Request, DataError> {
    let names: Vec<&str> = plan.fetch_parts(row.params).map(|(n, _)| n).collect();
    let url = template::expand(plan.str(row.url), |part| match part {
        Part::Param(name) => template::argument(&names, args, name).map(|t| template::encode(&t)),
        Part::Secret(_) => None,
    })
    .ok_or_else(|| {
        DataError::BadArguments(format!("{source}: an argument its URL names is not text"))
    })?;
    let mut request = Request::get(&url);
    request.method = plan.str(row.method).to_string();
    // Its own origin is its scope: a redirect elsewhere is refused as
    // for any request (D3).
    request.grants = Some(format!("net.fetch {}", plan.str(row.origin)));
    for (name, value) in plan.fetch_parts(row.headers) {
        let mut absent = None;
        let filled = template::expand(value, |part| match part {
            Part::Param(n) => template::argument(&names, args, n),
            Part::Secret(secret) => match read_secret(secret) {
                Some(v) => Some(v),
                _ => {
                    absent = Some(secret.to_string());
                    None
                }
            },
        });
        match filled {
            Some(v) if !v.contains(['\r', '\n', '\0']) => {
                request.headers.push((name.to_string(), v))
            }
            Some(_) => {
                return Err(failed(
                    FailureCode::Error,
                    format!("{source}: the header `{name}` would have a line break"),
                ))
            }
            None => {
                let secret = absent.unwrap_or_default();
                return Err(failed(
                        FailureCode::Refused,
                        format!("{source}: the kept secret `{secret}` its header `{name}` names is absent or not granted, so nothing was sent"),
                    ));
            }
        }
    }
    let has = |request: &Request, header: &str| {
        (request.headers.iter()).any(|(n, _)| n.eq_ignore_ascii_case(header))
    };
    if !has(&request, "accept") {
        request
            .headers
            .push(("Accept".into(), "application/json".into()));
    }
    let body = plan.str(row.body);
    if !body.is_empty() {
        let signature = &plan.sources[row.source.0 as usize];
        let mut variables = serde_json::Map::new();
        for (i, name) in names.iter().enumerate() {
            let ty = plan.source_params[(signature.params.start as usize) + i].ty;
            let shape = Shape::from_plan(plan, ty).map_err(DataError::Unavailable)?;
            let value = args.get(i).ok_or_else(|| {
                DataError::BadArguments(format!("{source}: argument {} is missing", i + 1))
            })?;
            let json = exact_js_value::to_json(value, &shape)
                .map_err(|e| DataError::BadArguments(format!("{source}: `{name}`: {e}")))?;
            variables.insert(name.to_string(), json);
        }
        let json = match body {
            "graphql" => serde_json::json!({
                "query": plan.str(row.document),
                "variables": variables,
            }),
            _ => Json::Object(variables),
        };
        let mut text = String::new();
        request_json(&json, &mut text);
        request.body = text.into_bytes();
        if !has(&request, "content-type") {
            request
                .headers
                .push(("Content-Type".into(), "application/json".into()));
        }
    }
    Ok(request)
}

/// Compact JSON serialization for declared fetch request bodies.
pub fn request_json(json: &Json, out: &mut String) {
    match json {
        Json::Number(n) => super::stdlib::push_number(n.as_f64().expect("a JSON number"), out),
        Json::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                request_json(item, out);
            }
            out.push(']');
        }
        Json::Object(fields) => {
            out.push('{');
            for (i, (key, value)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                super::json_fmt::quote(key, out);
                out.push(':');
                request_json(value, out);
            }
            out.push('}');
        }
        Json::String(s) => super::json_fmt::quote(s, out),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Null => out.push_str("null"),
    }
}
