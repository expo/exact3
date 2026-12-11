//! Structural equality for a request body. Preserve each JSON number as a decimal.
use serde::de::{Error as _, MapAccess, Visitor};
use serde::Deserializer;
use serde_json::{value::RawValue, Value};
use std::{collections::BTreeMap, fmt};

#[derive(Debug)]
pub enum Error {
    Invalid(serde_json::Error),
    Unsupported(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(e) => e.fmt(f),
            Self::Unsupported(message) => f.write_str(message),
        }
    }
}

struct Fields;

impl<'de> Visitor<'de> for Fields {
    type Value = BTreeMap<String, &'de RawValue>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object with distinct member names")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut fields = BTreeMap::new();
        while let Some((key, value)) = map.next_entry::<String, &RawValue>()? {
            if fields.contains_key(&key) {
                return Err(M::Error::custom(format!("duplicate JSON member {key:?}")));
            }
            fields.insert(key, value);
        }
        Ok(fields)
    }
}

#[derive(Debug, PartialEq)]
pub enum Body {
    Scalar(Value),
    Number(String, i64),
    Array(Vec<Body>),
    Object(BTreeMap<String, Body>),
}

impl Body {
    pub fn read(raw: &RawValue, depth: u32) -> Result<Self, Error> {
        if depth > 128 {
            return Err(Error::Unsupported(
                "the request check supports JSON nested up to 128 levels",
            ));
        }
        let s = raw.get();
        let next = |v| Self::read(v, depth + 1);
        match s.as_bytes()[0] {
            b'{' => {
                let fields = serde_json::Deserializer::from_str(s)
                    .deserialize_map(Fields)
                    .map_err(Error::Invalid)?;
                fields
                    .into_iter()
                    .map(|(k, v)| Ok((k, next(v)?)))
                    .collect::<Result<_, _>>()
                    .map(Self::Object)
            }
            b'[' => {
                let items: Vec<&RawValue> = serde_json::from_str(s).map_err(Error::Invalid)?;
                items
                    .into_iter()
                    .map(next)
                    .collect::<Result<_, _>>()
                    .map(Self::Array)
            }
            b'-' | b'0'..=b'9' => decimal(s),
            _ => serde_json::from_str(s)
                .map(Self::Scalar)
                .map_err(Error::Invalid),
        }
    }
}

/// Parse an optional expected JSON body string (`None` expects an empty HTTP body).
pub fn parse_expected(body: Option<&str>) -> Result<Option<Body>, String> {
    body.map(|text| {
        Body::read(
            serde_json::from_str(text).map_err(|e| format!("expected JSON body: {e}"))?,
            0,
        )
        .map_err(|e| format!("expected JSON body: {e}"))
    })
    .transpose()
}

/// Compare an expected HTTP method, URL, and optional JSON body against released work.
pub fn matches_request(
    expected_method: &str,
    expected_url: &str,
    expected_body: Option<&Body>,
    issued: &[(String, String, Vec<u8>)],
) -> Result<bool, String> {
    let [(method, url, body)] = issued else {
        return Ok(false);
    };
    if method != expected_method || url != expected_url {
        return Ok(false);
    }
    match expected_body {
        None => Ok(body.is_empty()),
        Some(expected) => {
            if body.is_empty() {
                return Ok(matches!(expected, Body::Scalar(Value::Null)));
            }
            let Ok(raw) = serde_json::from_slice::<&RawValue>(body) else {
                return Ok(false);
            };
            match Body::read(raw, 0) {
                Ok(value) => Ok(&value == expected),
                Err(Error::Invalid(_)) => Ok(false),
                Err(other) => Err(other.to_string()),
            }
        }
    }
}

// A nonzero decimal is its signed coefficient without leading or trailing zeros, times 10^scale.
fn decimal(s: &str) -> Result<Body, Error> {
    let (mantissa, exponent) = s.split_once(['e', 'E']).unwrap_or((s, "0"));
    let magnitude = mantissa.strip_prefix('-').unwrap_or(mantissa);
    let (whole, fraction) = magnitude.split_once('.').unwrap_or((magnitude, ""));
    let digits = format!("{whole}{fraction}");
    let significant = digits.trim_start_matches('0');
    let coefficient = significant.trim_end_matches('0');
    if coefficient.is_empty() {
        return Ok(Body::Number("0".into(), 0));
    }
    let zeros = (significant.len() - coefficient.len()) as i64;
    let shift = zeros - fraction.len() as i64;
    let scale = exponent
        .parse::<i64>()
        .ok()
        .and_then(|e| e.checked_add(shift))
        .ok_or(Error::Unsupported(
            "the request check cannot represent this JSON exponent",
        ))?;
    let sign = if s.starts_with('-') { "-" } else { "" };
    Ok(Body::Number(format!("{sign}{coefficient}"), scale))
}
