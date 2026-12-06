//! Diagnostics from the manifest schema shared with the web packager.

use crate::preflight::{segment, Issues};
use serde_json::Value;

pub(super) fn check(value: &Value, issues: &mut Issues<'_>) {
    let schema: Value =
        serde_json::from_str(include_str!("../../../../tools/browser/app.schema.json"))
            .expect("the app manifest schema is JSON");
    validate(value, &schema, &schema, "", issues);
}

fn validate(value: &Value, node: &Value, root: &Value, at: &str, issues: &mut Issues<'_>) {
    if let Some(reference) = node["$ref"].as_str() {
        let target = root
            .pointer(reference.strip_prefix('#').expect("local schema reference"))
            .expect("schema reference resolves");
        return validate(value, target, root, at, issues);
    }
    for (keyword, exactly_one) in [("oneOf", true), ("anyOf", false)] {
        if let Some(forms) = node[keyword].as_array() {
            let matching: Vec<_> = forms.iter().filter(|form| fits_type(value, form)).collect();
            let matching = if let Some(kind) = value.get("kind") {
                let by_kind: Vec<_> = matching
                    .iter()
                    .copied()
                    .filter(|form| {
                        form.pointer("/properties/kind/enum")
                            .and_then(Value::as_array)
                            .is_some_and(|choices| choices.contains(kind))
                            || form.pointer("/properties/kind/const") == Some(kind)
                    })
                    .collect();
                if by_kind.is_empty() {
                    matching
                } else {
                    by_kind
                }
            } else {
                matching
            };
            let alternatives = matching
                .iter()
                .map(|form| {
                    let mut diagnostics = Vec::new();
                    validate(
                        value,
                        form,
                        root,
                        at,
                        &mut Issues::new(issues.path, &mut diagnostics),
                    );
                    diagnostics
                })
                .collect::<Vec<_>>();
            if alternatives.iter().flatten().any(is_invalid_pattern) {
                issues.diagnostics.extend(
                    alternatives
                        .into_iter()
                        .flatten()
                        .filter(is_invalid_pattern),
                );
                return;
            }
            let accepted = alternatives
                .iter()
                .filter(|errors| errors.is_empty())
                .count();
            if accepted == 0 && alternatives.len() == 1 {
                issues
                    .diagnostics
                    .extend(alternatives.into_iter().flatten());
            } else if accepted == 0 || (exactly_one && accepted != 1) {
                issues.add(
                    "manifest-type",
                    at,
                    "Use a value allowed by the manifest schema.",
                );
            }
            return;
        }
    }
    if !fits_type(value, node) {
        let code = if node["x-manifest-value"] == true {
            "manifest-value"
        } else {
            "manifest-type"
        };
        issues.add(code, at, format!("Write a value of type {}.", node["type"]));
        return;
    }
    if let Some(allowed) = node.get("enum") {
        if !allowed
            .as_array()
            .is_some_and(|choices| choices.contains(value))
        {
            issues.add(
                "manifest-value",
                at,
                format!("Choose one of {allowed} instead of {value}."),
            );
        }
    }
    if let Some(required) = node.get("const") {
        if value != required {
            issues.add("manifest-value", at, format!("Use {required}."));
        }
    }
    if let Some(banned) = node.get("not") {
        let mut diagnostics = Vec::new();
        validate(
            value,
            banned,
            root,
            at,
            &mut Issues::new(issues.path, &mut diagnostics),
        );
        if diagnostics.is_empty() {
            issues.add(
                "manifest-value",
                at,
                "Use a value allowed by the manifest schema.",
            );
        } else {
            issues
                .diagnostics
                .extend(diagnostics.into_iter().filter(is_invalid_pattern));
        }
    }
    if let Some(text) = value.as_str() {
        let len = text.chars().count() as u64;
        if node["minLength"].as_u64().is_some_and(|min| len < min) {
            issues.add("manifest-value", at, "Write a longer string.");
        }
        if let Some(pattern) = node["pattern"].as_str() {
            match pattern_regex(pattern) {
                Ok(regex) if !regex.is_match(text) => {
                    let hint = node["x-hint"].as_str().unwrap_or("");
                    issues.add(
                        "manifest-value",
                        at,
                        format!("Write a string matching {pattern}. {hint}"),
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    issues.add(
                        "manifest-value",
                        at,
                        format!("{PATTERN_REMEDY} {pattern}: {error}"),
                    );
                }
            }
        }
    }
    if let Some(number) = value.as_f64() {
        if node["minimum"].as_f64().is_some_and(|min| number < min)
            || node["maximum"].as_f64().is_some_and(|max| number > max)
        {
            issues.add(
                "manifest-value",
                at,
                "Use a number within the manifest schema's range.",
            );
        }
    }
    if let Some(items) = value.as_array() {
        if node["minItems"]
            .as_u64()
            .is_some_and(|min| (items.len() as u64) < min)
        {
            issues.add("manifest-value", at, "Add the required array entries.");
        }
        for (index, item) in items.iter().enumerate() {
            let at = format!("{at}/{index}");
            if node["uniqueItems"] == true && items[..index].contains(item) {
                issues.add(
                    "manifest-duplicate",
                    &at,
                    format!("Remove duplicate {item}."),
                );
            }
            if let Some(schema) = node.get("items") {
                validate(item, schema, root, &at, issues);
            }
        }
    }
    if let Some(object) = value.as_object() {
        let known = node["properties"].as_object();
        if node["maxProperties"]
            .as_u64()
            .is_some_and(|max| object.len() as u64 > max)
        {
            issues.add("manifest-value", at, "Remove the excess object members.");
        }
        for key in node["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !object.contains_key(key) {
                issues.named(
                    "manifest-required",
                    format!("{at}/{}", segment(key)),
                    key,
                    format!("Add the required member `{key}`."),
                );
            }
        }
        for (key, member) in object {
            let pointer = format!("{at}/{}", segment(key));
            if let Some(names) = node.get("propertyNames") {
                validate(&Value::String(key.clone()), names, root, &pointer, issues);
            }
            if let Some(property) = known.and_then(|known| known.get(key)) {
                validate(member, property, root, &pointer, issues);
            } else if node["additionalProperties"] == false {
                issues.unknown(
                    key,
                    known.into_iter().flat_map(|m| m.keys()).map(String::as_str),
                    at,
                );
            } else if node["additionalProperties"].is_object() {
                validate(
                    member,
                    &node["additionalProperties"],
                    root,
                    &pointer,
                    issues,
                );
            }
        }
    }
}

const PATTERN_REMEDY: &str = "Repair the manifest schema pattern";

fn is_invalid_pattern(issue: &crate::PreflightDiagnostic) -> bool {
    issue.remedy.starts_with(PATTERN_REMEDY)
}

struct Pattern {
    positive: regex::Regex,
    forbidden: Vec<regex::Regex>,
}

impl Pattern {
    fn is_match(&self, text: &str) -> bool {
        self.positive.is_match(text) && !self.forbidden.iter().any(|re| re.is_match(text))
    }
}

fn split_leading_negative_lookahead(rest: &str) -> Option<(&str, &str)> {
    let body = rest.strip_prefix("(?!")?;
    let mut depth = 1usize;
    let mut escaped = false;
    let mut in_class = false;
    for (index, byte) in body.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if byte == b'\\' {
            escaped = true;
            continue;
        }
        if in_class {
            if byte == b']' {
                in_class = false;
            }
            continue;
        }
        match byte {
            b'[' => in_class = true,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&body[..index], &body[index + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

fn pattern_regex(pattern: &str) -> Result<Pattern, regex::Error> {
    let mut translated = String::new();
    let mut rest = pattern;
    while let Some((literal, escape)) = rest.split_once('\\') {
        translated.push_str(literal);
        translated.push('\\');
        if let Some(hex) = escape.strip_prefix('u').and_then(|tail| tail.get(..4)) {
            if hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                translated.push_str("u{");
                translated.push_str(hex);
                translated.push('}');
                rest = &escape[5..];
                continue;
            }
        }
        let Some(next) = escape.chars().next() else {
            rest = "";
            break;
        };
        translated.push(next);
        rest = &escape[next.len_utf8()..];
    }
    translated.push_str(rest);
    let translated = translated.replace(r"(?![\s\S])", r"\z");
    if let Some(mut anchored) = translated.strip_prefix('^') {
        let mut forbidden = Vec::new();
        while let Some((inner, tail)) = split_leading_negative_lookahead(anchored) {
            forbidden.push(regex::Regex::new(&format!("^(?:{inner})"))?);
            anchored = tail;
        }
        if !forbidden.is_empty() {
            return Ok(Pattern {
                positive: regex::Regex::new(&format!("^{anchored}"))?,
                forbidden,
            });
        }
    }
    Ok(Pattern {
        positive: regex::Regex::new(&translated)?,
        forbidden: Vec::new(),
    })
}

#[cfg(test)]
#[test]
fn an_invalid_negated_pattern_refuses_without_panicking() {
    let schema = serde_json::json!({"not":{"pattern":"["}});
    let mut errors = Vec::new();
    validate(
        &Value::String("value".into()),
        &schema,
        &schema,
        "/label",
        &mut Issues::new(std::path::Path::new("app.json"), &mut errors),
    );
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, "manifest-value");
    assert_eq!(errors[0].pointer, "/label");
    assert!(is_invalid_pattern(&errors[0]));
    assert!(pattern_regex(r"^\\u0041$").unwrap().is_match(r"\u0041"));
}

#[cfg(test)]
#[test]
fn every_app_schema_pattern_compiles_including_auth_secret_lookaheads() {
    fn visit(node: &Value) {
        if let Some(pattern) = node["pattern"].as_str() {
            pattern_regex(pattern).unwrap_or_else(|e| panic!("pattern {pattern} failed: {e}"));
        }
        if let Some(obj) = node.as_object() {
            for value in obj.values() {
                visit(value);
            }
        } else if let Some(arr) = node.as_array() {
            for value in arr {
                visit(value);
            }
        }
    }
    let schema: Value =
        serde_json::from_str(include_str!("../../../../tools/browser/app.schema.json")).unwrap();
    visit(&schema);
    let secret =
        pattern_regex(r"^(?!exact\.presence\.)(?!\.+(?![\s\S]))[a-z0-9._-]{1,64}(?![\s\S])")
            .unwrap();
    assert!(secret.is_match("oauth-token"));
    assert!(secret.is_match("my.secret_1"));
    assert!(!secret.is_match("exact.presence.foo"));
    assert!(!secret.is_match("."));
    assert!(!secret.is_match(".."));
    assert!(!secret.is_match("oauth-token\n"));
}

#[cfg(test)]
#[test]
fn one_of_narrows_by_kind_for_field_level_auth_diagnostics() {
    let manifest = serde_json::json!({
        "name": "Account",
        "app": { "id": "test.account", "name": "Account" },
        "auth": {
            "kind": "oauth2-pkce",
            "issuer": "http://example.com",
            "authorizationEndpoint": "https://example.com/authorize",
            "tokenEndpoint": "https://example.com/token",
            "clientId": "client",
            "scopes": ["openid"],
            "callback": "com.example.app:/oauth",
            "secret": "auth.access_token",
            "extra": true
        }
    });
    let mut errors = Vec::new();
    check(
        &manifest,
        &mut Issues::new(std::path::Path::new("app.json"), &mut errors),
    );
    assert!(
        errors.iter().any(|e| e.pointer == "/auth/issuer"),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.pointer == "/auth/extra" || e.code == "manifest-unknown"),
        "{errors:?}"
    );
    assert!(
        !errors
            .iter()
            .any(|e| e.pointer == "/auth" && e.code == "manifest-type"),
        "{errors:?}"
    );
}

fn fits_type(value: &Value, node: &Value) -> bool {
    let fits = |expected: &str| match expected {
        "array" => value.is_array(),
        "object" => value.is_object(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "integer" => value.as_f64().is_some_and(|n| n.fract() == 0.0),
        "number" => value.is_number(),
        "null" => value.is_null(),
        _ => unreachable!("unknown manifest schema type"),
    };
    match &node["type"] {
        Value::String(expected) => fits(expected),
        Value::Array(types) => types.iter().filter_map(Value::as_str).any(fits),
        _ => true,
    }
}
