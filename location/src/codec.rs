use crate::model::{parts, refuse};
use crate::*;
use alloc::{borrow::ToOwned, collections::BTreeMap, format, string::String, vec::Vec};

/// Transport hooks keep alternative spellings in test-only modules.
pub trait Spelling {
    fn name(&self) -> &'static str;
    fn extra_forms(&self) -> usize;
    #[doc(hidden)]
    fn write(&self, table: &Routes, wire: Wire) -> Result<String, Refusal>;
    #[doc(hidden)]
    fn read(&self, table: &Routes, url: &str) -> Result<Wire, Refusal>;

    fn encode(&self, table: &Routes, value: &Location) -> Result<String, Refusal> {
        table.validate(value)?;
        encode_at(self, table, value)
    }
    fn parse(&self, table: &Routes, url: &str) -> Result<Location, Refusal> {
        let value = parse_at(self, table, url, 0, &mut 0)?;
        table.validate(&value)?;
        Ok(value)
    }
}

#[doc(hidden)]
#[derive(Default)]
pub struct Wire {
    pub path: String,
    pub query: BTreeMap<String, String>,
    pub context: Option<String>,
    pub outlets: BTreeMap<String, String>,
}

/// The chosen spelling: ordinary path plus typed query parameters.
pub struct Query;
impl Spelling for Query {
    fn name(&self) -> &'static str {
        "query"
    }
    fn extra_forms(&self) -> usize {
        0
    }
    fn write(&self, _table: &Routes, mut w: Wire) -> Result<String, Refusal> {
        if let Some(context) = w.context {
            w.query.insert("_context".into(), context);
        }
        for (name, location) in w.outlets {
            w.query.insert(format!("_outlet.{name}"), location);
        }
        Ok(join_query(&w.path, w.query))
    }
    fn read(&self, _table: &Routes, url: &str) -> Result<Wire, Refusal> {
        let (path, mut query) = split_query(url)?;
        let context = query.remove("_context");
        let mut outlets = BTreeMap::new();
        for (key, value) in query.extract_if(.., |k, _| k.starts_with("_outlet.")) {
            let name = &key[8..];
            if !crate::model::identifier(name) {
                return Err(refuse(Reason::Syntax, key, "use a declared outlet name"));
            }
            outlets.insert(name.to_owned(), value);
        }
        Ok(Wire {
            path,
            query,
            context,
            outlets,
        })
    }
}

fn encode_at<S: Spelling + ?Sized>(
    codec: &S,
    table: &Routes,
    value: &Location,
) -> Result<String, Refusal> {
    let (path, query) = encode_destination(table, &value.destination)?;
    let context = value
        .context
        .as_ref()
        .map(|c| encode_destination(table, c).map(|(p, q)| join_query(&p, q)))
        .transpose()?;
    let outlets = value
        .outlets
        .iter()
        .map(|(name, child)| Ok((name.clone(), encode_at(codec, table, child)?)))
        .collect::<Result<_, Refusal>>()?;
    codec.write(
        table,
        Wire {
            path,
            query,
            context,
            outlets,
        },
    )
}
fn parse_at<S: Spelling + ?Sized>(
    codec: &S,
    table: &Routes,
    url: &str,
    depth: usize,
    count: &mut usize,
) -> Result<Location, Refusal> {
    *count += 1;
    if depth >= MAX_DEPTH || *count > MAX_NODES {
        return Err(refuse(
            Reason::Limit,
            "location tree",
            "reduce nesting below 8 levels and size to 64 destinations",
        ));
    }
    let w = codec.read(table, url)?;
    let destination = decode_destination(table, &w.path, w.query)?;
    let mut context = w
        .context
        .map(|c| {
            *count += 1;
            let (path, query) = split_query(&c)?;
            decode_destination(table, &path, query)
        })
        .transpose()?;
    let row = table.row(destination.route())?;
    if context
        .as_ref()
        .is_some_and(|c| Some(c.route()) == row.default_context && c.params.is_empty())
    {
        context = None;
    }
    let outlets = w
        .outlets
        .into_iter()
        .map(|(name, child)| Ok((name, parse_at(codec, table, &child, depth + 1, count)?)))
        .collect::<Result<_, Refusal>>()?;
    Ok(Location {
        destination,
        context,
        outlets,
        fragment: None,
    })
}

pub(crate) fn encode_destination(
    table: &Routes,
    d: &Destination,
) -> Result<(String, BTreeMap<String, String>), Refusal> {
    let row = table.row(d.route())?;
    let mut query: BTreeMap<_, _> = d
        .params
        .iter()
        .map(|(k, v)| (k.clone(), v.spelling()))
        .collect();
    let mut path = String::new();
    for part in parts(row.pattern) {
        path.push('/');
        if let Some(name) = part.strip_prefix(':') {
            let value = query
                .remove(name)
                .ok_or_else(|| refuse(Reason::Missing, name, "supply the path parameter"))?;
            path.push_str(&escape(&value));
        } else {
            path.push_str(part);
        }
    }
    if path.is_empty() {
        path.push('/');
    }
    Ok((path, query))
}
fn path_segments(path: &str) -> Result<Vec<String>, Refusal> {
    if !path.starts_with('/') || path.starts_with("//") || path.contains(['?', '#', '\\']) {
        return Err(refuse(
            Reason::Syntax,
            "path",
            "use an origin-relative path without a fragment or backslash",
        ));
    }
    parts(path).map(unescape).collect()
}
pub(crate) fn decode_destination(
    table: &Routes,
    path: &str,
    mut query: BTreeMap<String, String>,
) -> Result<Destination, Refusal> {
    let segments = path_segments(path)?;
    let row = table
        .path_row(&segments)
        .ok_or_else(|| refuse(Reason::UnknownRoute, path, "open a URL the app declares"))?;
    for (part, segment) in parts(row.pattern).zip(&segments) {
        if let Some(name) = part.strip_prefix(':') {
            if query.insert(name.to_owned(), segment.clone()).is_some() {
                return Err(refuse(
                    Reason::Duplicate,
                    name,
                    "put a path parameter only in the path",
                ));
            }
        }
    }
    let params = query
        .into_iter()
        .map(|(name, text)| {
            let p = row.params.iter().find(|p| p.name == name).ok_or_else(|| {
                refuse(
                    Reason::UnknownParameter,
                    &name,
                    "use a parameter declared on this destination",
                )
            })?;
            let value = match p.kind {
                Kind::Text => Parameter::Text(text),
                Kind::Uint => Parameter::Uint(
                    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
                        text.parse().ok()
                    } else {
                        None
                    }
                    .ok_or_else(|| {
                        refuse(
                            Reason::Type,
                            &name,
                            "use an unsigned 64-bit decimal integer",
                        )
                    })?,
                ),
                Kind::SafeUint => {
                    let canonical_uint = text == "0"
                        || (!text.is_empty()
                            && !text.starts_with('0')
                            && text.bytes().all(|b| b.is_ascii_digit()));
                    let parsed = if canonical_uint {
                        text.parse::<u64>().ok().filter(|n| *n <= SAFE_INT_MAX)
                    } else {
                        None
                    };
                    Parameter::SafeUint(parsed.ok_or_else(|| {
                        refuse(
                            Reason::Type,
                            &name,
                            "use an exact binary64 unsigned integer (0..=9007199254740991)",
                        )
                    })?)
                }
                Kind::SafeInt => {
                    let digits = text.strip_prefix('-').unwrap_or(&text);
                    let canonical_int = if text == "0" {
                        true
                    } else if text == "-0" {
                        false
                    } else {
                        !digits.is_empty()
                            && !digits.starts_with('0')
                            && digits.bytes().all(|b| b.is_ascii_digit())
                    };
                    let parsed = if canonical_int {
                        text.parse::<i64>()
                            .ok()
                            .filter(|n| *n >= SAFE_INT_MIN && *n <= SAFE_INT_MAX as i64)
                    } else {
                        None
                    };
                    Parameter::SafeInt(parsed.ok_or_else(|| {
                        refuse(
                            Reason::Type,
                            &name,
                            "use an exact binary64 signed integer (-9007199254740991..=9007199254740991)",
                        )
                    })?)
                }
                Kind::Bool => Parameter::Bool(match text.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => return Err(refuse(Reason::Type, &name, "use true or false")),
                }),
                Kind::Enum(variants) => {
                    if variants.contains(&text.as_str()) {
                        Parameter::Enum(text)
                    } else {
                        return Err(refuse(
                            Reason::Type,
                            &name,
                            "use one of the declared enum values",
                        ));
                    }
                }
            };
            Ok((name, value))
        })
        .collect::<Result<_, Refusal>>()?;
    table.destination(row.name, params)
}

pub(crate) fn join_query(path: &str, query: BTreeMap<String, String>) -> String {
    let mut result = path.to_owned();
    for (i, (k, v)) in query.into_iter().enumerate() {
        result.push(if i == 0 { '?' } else { '&' });
        result.push_str(&escape(&k));
        result.push('=');
        result.push_str(&escape(&v));
    }
    result
}
pub(crate) fn split_query(url: &str) -> Result<(String, BTreeMap<String, String>), Refusal> {
    split_query_kept(url, |_| true)
}
/// Filter external web parameters before decoding their values; reserved names stay strict.
pub fn web_entry_query(url: &str, declared: impl Fn(&str) -> bool) -> Result<String, Refusal> {
    let (path, query) = split_query_kept(url, |k| {
        k.is_some_and(|k| !k.is_empty() && (k.starts_with('_') || declared(k)))
    })?;
    Ok(join_query(&path, query))
}
fn split_query_kept(
    url: &str,
    keep: impl Fn(Option<&str>) -> bool,
) -> Result<(String, BTreeMap<String, String>), Refusal> {
    if url.contains('#') {
        return Err(refuse(
            Reason::Syntax,
            "fragment",
            "this trial accepts path and typed query only",
        ));
    }
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let mut values = BTreeMap::new();
    if !query.is_empty() {
        for pair in query.split('&') {
            let key = unescape(pair.split_once('=').map_or(pair, |(key, _)| key));
            if !keep(key.as_deref().ok()) {
                continue;
            }
            let (_, value) = pair.split_once('=').ok_or_else(|| {
                refuse(
                    Reason::Syntax,
                    pair,
                    "write each query parameter as name=value",
                )
            })?;
            let key = key?;
            let value = unescape(value)?;
            if values.insert(key.clone(), value).is_some() {
                return Err(refuse(
                    Reason::Duplicate,
                    key,
                    "supply each parameter exactly once",
                ));
            }
        }
    }
    Ok((path.to_owned(), values))
}
pub(crate) fn escape(value: &str) -> String {
    let mut result = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            result.push(char::from(b));
        } else {
            result.push_str(&format!("%{b:02X}"));
        }
    }
    result
}
pub(crate) fn unescape(value: &str) -> Result<String, Refusal> {
    let bytes = value.as_bytes();
    let mut result = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes
                .get(i + 1..i + 3)
                .filter(|s| s.iter().all(u8::is_ascii_hexdigit))
                .and_then(|s| core::str::from_utf8(s).ok())
                .and_then(|s| u8::from_str_radix(s, 16).ok())
                .ok_or_else(|| {
                    refuse(
                        Reason::Escape,
                        "percent escape",
                        "write two hexadecimal digits after every percent sign",
                    )
                })?;
            result.push(hex);
            i += 3;
        } else {
            if !(0x21..=0x7e).contains(&bytes[i]) {
                return Err(refuse(
                    Reason::Syntax,
                    "raw URL byte",
                    "percent-encode spaces, controls and non-ASCII text",
                ));
            }
            result.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(result)
        .map_err(|_| refuse(Reason::Utf8, "escaped bytes", "encode valid UTF-8 text"))
}

impl Routes<'_> {
    /// Canonicalize an unmatched path using a root row's query declarations.
    pub fn unmatched_url(&self, url: &str) -> Result<String, Refusal> {
        let (path, query) = split_query(url)?;
        let segments = path_segments(&path)?;
        let canonical = format!(
            "/{}",
            segments
                .iter()
                .map(|s| escape(s))
                .collect::<Vec<_>>()
                .join("/")
        );
        let canonical = crate::url::canonical(&canonical);
        // The spelling is one this table opens again: a path whose dot segments leave it
        // starting `//` is refused, not answered.
        if canonical.starts_with("//") {
            return Err(refuse(
                Reason::Syntax,
                "path",
                "use an origin-relative path without a fragment or backslash",
            ));
        }
        let destination = decode_destination(self, "/", query)?;
        let (_, query) = encode_destination(self, &destination)?;
        Ok(join_query(&canonical, query))
    }
    /// Open with the chosen spelling, using only the table and URL.
    pub fn open(&self, url: &str) -> Result<Location, Refusal> {
        Query.parse(self, url)
    }
    /// Open a URL that may carry an optional `#fragment`, keeping fragment off route identity.
    pub fn open_with_fragment(&self, url: &str) -> Result<Location, Refusal> {
        let (base, frag) = match url.split_once('#') {
            Some((b, f)) => (b, Some(f)),
            None => (url, None),
        };
        let mut loc = Query.parse(self, base)?;
        if let Some(f) = frag {
            loc = loc.with_fragment(Some(f));
        }
        Ok(loc)
    }
    /// Share the complete location, retaining any visible context and outlets.
    pub fn url(&self, value: &Location) -> Result<String, Refusal> {
        Query.encode(self, value)
    }
    /// Share the complete location including its normalized `#fragment` when present.
    pub fn url_with_fragment(&self, value: &Location) -> Result<String, Refusal> {
        let mut out = Query.encode(self, value)?;
        if let Some(frag) = value.fragment() {
            out.push('#');
            out.push_str(frag);
        }
        Ok(out)
    }
}
