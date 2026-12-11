//! Structural equality for a request body. Preserve each JSON number as a decimal.
use serde_json::Value;
use std::{collections::BTreeMap, fmt};

#[derive(Debug)]
pub enum Error {
    Invalid(String),
    Unsupported(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(e) => f.write_str(e),
            Self::Unsupported(message) => f.write_str(message),
        }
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
    pub fn parse(input: &str) -> Result<Self, Error> {
        let mut p = Parser {
            bytes: input.as_bytes(),
            pos: 0,
        };
        let value = p.value(0)?;
        p.ws();
        if p.pos != p.bytes.len() {
            return Err(Error::Invalid(
                "trailing characters after JSON value".into(),
            ));
        }
        Ok(value)
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn value(&mut self, depth: u32) -> Result<Body, Error> {
        if depth > 128 {
            return Err(Error::Unsupported(
                "the request check supports JSON nested up to 128 levels",
            ));
        }
        self.ws();
        let &b = self
            .bytes
            .get(self.pos)
            .ok_or_else(|| Error::Invalid("EOF while parsing a JSON value".into()))?;
        match b {
            b'{' => self.object(depth),
            b'[' => self.array(depth),
            b'"' => self.string().map(|s| Body::Scalar(Value::String(s))),
            b'-' | b'0'..=b'9' => self.number(),
            b't' => self.literal(b"true", Value::Bool(true)),
            b'f' => self.literal(b"false", Value::Bool(false)),
            b'n' => self.literal(b"null", Value::Null),
            _ => Err(Error::Invalid(format!(
                "unexpected byte {:?} in JSON",
                b as char
            ))),
        }
    }

    fn literal(&mut self, word: &[u8], val: Value) -> Result<Body, Error> {
        if self.bytes.get(self.pos..self.pos + word.len()) == Some(word) {
            self.pos += word.len();
            Ok(Body::Scalar(val))
        } else {
            Err(Error::Invalid("invalid JSON literal".into()))
        }
    }

    fn string(&mut self) -> Result<String, Error> {
        let start = self.pos;
        self.pos += 1;
        let mut escaped = false;
        while let Some(&b) = self.bytes.get(self.pos) {
            self.pos += 1;
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                let raw = std::str::from_utf8(&self.bytes[start..self.pos])
                    .map_err(|e| Error::Invalid(e.to_string()))?;
                return serde_json::from_str::<String>(raw)
                    .map_err(|e| Error::Invalid(e.to_string()));
            }
        }
        Err(Error::Invalid("unterminated JSON string".into()))
    }

    fn number(&mut self) -> Result<Body, Error> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        match self.bytes.get(self.pos) {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(Error::Invalid("invalid JSON number".into())),
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                return Err(Error::Invalid("invalid JSON fraction".into()));
            }
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                return Err(Error::Invalid("invalid JSON exponent".into()));
            }
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|e| Error::Invalid(e.to_string()))?;
        decimal(raw)
    }

    fn array(&mut self, depth: u32) -> Result<Body, Error> {
        self.pos += 1;
        self.ws();
        let mut items = Vec::new();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(Body::Array(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Body::Array(items));
                }
                _ => return Err(Error::Invalid("expected ',' or ']' in JSON array".into())),
            }
        }
    }

    fn object(&mut self, depth: u32) -> Result<Body, Error> {
        self.pos += 1;
        self.ws();
        let mut fields = BTreeMap::new();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(Body::Object(fields));
        }
        loop {
            self.ws();
            if self.bytes.get(self.pos) != Some(&b'"') {
                return Err(Error::Invalid("expected string key in JSON object".into()));
            }
            let key = self.string()?;
            if fields.contains_key(&key) {
                return Err(Error::Invalid(format!("duplicate JSON member {key:?}")));
            }
            self.ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(Error::Invalid("expected ':' after JSON object key".into()));
            }
            self.pos += 1;
            let val = self.value(depth + 1)?;
            fields.insert(key, val);
            self.ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Body::Object(fields));
                }
                _ => return Err(Error::Invalid("expected ',' or '}' in JSON object".into())),
            }
        }
    }
}

/// Parse an optional expected JSON body string (`None` expects an empty HTTP body).
pub fn parse_expected(body: Option<&str>) -> Result<Option<Body>, String> {
    body.map(|text| Body::parse(text).map_err(|e| format!("expected JSON body: {e}")))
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
            let Ok(text) = std::str::from_utf8(body) else {
                return Ok(false);
            };
            match Body::parse(text) {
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
