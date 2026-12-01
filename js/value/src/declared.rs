//! Projection and diagnostics of a declared HTTP source.
use crate::Shape;
use exact_plan::{FetchesRow, Plan, TypesId, Value};
use serde_json::Value as Json;

pub enum Error {
    Shape(String),
    Data(String, String),
    Unavailable(String),
}

pub fn project(plan: &Plan, row: &FetchesRow, ty: TypesId, body: &[u8]) -> Result<Value, Error> {
    let source = plan.str(plan.sources[row.source.0 as usize].name);
    let json: Json = serde_json::from_slice(body).map_err(|e| {
        Error::Data(
            format!("{source}: the reply is not JSON: {e}"),
            String::new(),
        )
    })?;
    if plan.str(row.body) == "graphql" {
        if let Some((message, code)) = graphql_error(&json) {
            return Err(Error::Data(format!("{source}: {message}"), code));
        }
    }
    let pointer = plan.str(row.pointer);
    let shaped = |why: String| Error::Shape(format!("{source}: {why}"));
    let at = self::pointer(&json, pointer)
        .ok_or_else(|| shaped(format!("the reply has nothing at `{pointer}`")))?;
    let shape = Shape::from_plan(plan, ty).map_err(Error::Unavailable)?;
    let value = crate::project_json(at, &shape).map_err(&shaped)?;
    if !value.conforms(plan, ty) {
        return Err(shaped(exact_plan::mismatch(plan, &value, ty)));
    }
    Ok(value)
}

/// The value at RFC 6901 JSON Pointer `pointer` in `json`.
pub fn pointer<'a>(json: &'a Json, pointer: &str) -> Option<&'a Json> {
    if pointer.is_empty() {
        return Some(json);
    }
    let mut at = json;
    for token in pointer.strip_prefix('/')?.split('/') {
        let token = token.replace("~1", "/").replace("~0", "~");
        at = match at {
            Json::Object(map) => map.get(&token)?,
            // An array index is digits without a leading zero (RFC 6901 §4).
            Json::Array(items) if token == "0" || !token.starts_with('0') => {
                items.get(token.parse::<usize>().ok()?)?
            }
            _ => return None,
        };
    }
    Some(at)
}

/// A GraphQL reply's first error (GraphQL §7.1.2), as `(message, code)`:
/// its `message`, and its `extensions.code` when that is a string.
pub fn graphql_error(json: &Json) -> Option<(String, String)> {
    let first = json.get("errors")?.as_array()?.first()?;
    let message = (first.get("message").and_then(Json::as_str))
        .unwrap_or("the GraphQL operation failed")
        .to_string();
    let code = (first.pointer("/extensions/code").and_then(Json::as_str))
        .unwrap_or("")
        .to_string();
    Some((message, code))
}
