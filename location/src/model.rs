use alloc::collections::{BTreeMap, BTreeSet};
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::fmt;

pub const MAX_DEPTH: usize = 8;
pub const MAX_NODES: usize = 64;
/// Largest unsigned integer represented losslessly by Contract/Plan binary64 numbers (2^53 - 1).
pub const SAFE_INT_MAX: u64 = (1u64 << 53) - 1;
/// Smallest signed integer represented losslessly by Contract/Plan binary64 numbers (-(2^53 - 1)).
pub const SAFE_INT_MIN: i64 = -(SAFE_INT_MAX as i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Reason {
    Table,
    Syntax,
    Escape,
    Utf8,
    UnknownRoute,
    UnknownParameter,
    Duplicate,
    Missing,
    Type,
    Placement,
    Limit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub reason: Reason,
    pub detail: String,
    pub fix: &'static str,
}

pub(crate) fn refuse(reason: Reason, detail: impl Into<String>, fix: &'static str) -> Refusal {
    Refusal {
        reason,
        detail: detail.into(),
        fix,
    }
}
impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}; fix: {}", self.reason, self.detail, self.fix)
    }
}
impl core::error::Error for Refusal {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Uint,
    SafeUint,
    SafeInt,
    Bool,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Parameter {
    Text(String),
    Uint(u64),
    SafeUint(u64),
    SafeInt(i64),
    Bool(bool),
}
impl Parameter {
    pub(crate) fn kind(&self) -> Kind {
        match self {
            Self::Text(_) => Kind::Text,
            Self::Uint(_) => Kind::Uint,
            Self::SafeUint(_) => Kind::SafeUint,
            Self::SafeInt(_) => Kind::SafeInt,
            Self::Bool(_) => Kind::Bool,
        }
    }
    pub(crate) fn spelling(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Uint(n) | Self::SafeUint(n) => n.to_string(),
            Self::SafeInt(n) => n.to_string(),
            Self::Bool(b) => b.to_string(),
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Param<'a> {
    pub name: &'a str,
    pub kind: Kind,
    pub required: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place<'a> {
    Main,
    Context,
    Outlet(&'a str),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presentation {
    Column,
    Modal,
    ModalOnPhone,
}
#[derive(Clone, Debug)]
pub struct Route<'a> {
    pub name: &'a str,
    pub pattern: &'a str,
    /// Path parameters are named by `:name` in the pattern; the remainder are query parameters.
    pub params: &'a [Param<'a>],
    pub places: &'a [Place<'a>],
    pub contexts: &'a [&'a str],
    pub default_context: Option<&'a str>,
    pub outlets: &'a [&'a str],
    pub parent: Option<&'a str>,
    pub presentation: Presentation,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Destination {
    pub(crate) route: String,
    pub(crate) params: BTreeMap<String, Parameter>,
}
impl Destination {
    pub fn route(&self) -> &str {
        &self.route
    }
    pub fn params(&self) -> &BTreeMap<String, Parameter> {
        &self.params
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub(crate) destination: Destination,
    pub(crate) context: Option<Destination>,
    pub(crate) outlets: BTreeMap<String, Location>,
    pub(crate) fragment: Option<String>,
}
impl Location {
    pub fn destination(&self) -> &Destination {
        &self.destination
    }
    pub fn context(&self) -> Option<&Destination> {
        self.context.as_ref()
    }
    pub fn outlets(&self) -> &BTreeMap<String, Location> {
        &self.outlets
    }
    /// Encoded fragment body without leading `#`, or `None` when absent.
    pub fn fragment(&self) -> Option<&str> {
        self.fragment.as_deref()
    }
    /// Attach or clear a fragment; empty strings normalize to `None`.
    pub fn with_fragment(mut self, fragment: Option<&str>) -> Self {
        self.fragment = fragment
            .map(crate::url::encode_fragment)
            .filter(|f| !f.is_empty());
        self
    }
    /// Destination identity compares destination, context, and outlets without fragment.
    pub fn same_identity(&self, other: &Location) -> bool {
        self.destination == other.destination
            && self.context == other.context
            && self.outlets.len() == other.outlets.len()
            && self
                .outlets
                .iter()
                .zip(&other.outlets)
                .all(|((ka, va), (kb, vb))| ka == kb && va.same_identity(vb))
    }
}

/// Session-owned visits are deliberately outside Location and its URL codec.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VisitHistory {
    pub visits: Vec<Location>,
}

#[derive(Clone, Debug)]
pub struct Routes<'a> {
    rows: &'a [Route<'a>],
}
pub(crate) fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn contract_identifier(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_alphanumeric()
                || b == b'_'
                || b == b'-' && s.as_bytes().get(i + 1).is_some_and(u8::is_ascii_alphabetic)
        })
}
pub(crate) fn parts(pattern: &str) -> impl Iterator<Item = &str> {
    pattern[1..].split('/').filter(move |_| pattern != "/")
}
impl<'a> Routes<'a> {
    pub fn new(rows: &'a [Route<'a>]) -> Result<Self, Refusal> {
        let table = Self { rows };
        let bad = |s| {
            refuse(
                Reason::Table,
                s,
                "declare unique, disjoint routes with valid typed parents and placements",
            )
        };
        let mut names = BTreeSet::new();
        for row in rows {
            if !contract_identifier(row.name)
                || !names.insert(row.name)
                || !row.pattern.starts_with('/')
            {
                return Err(bad(row.name));
            }
            let mut params = BTreeSet::new();
            for p in row.params {
                if p.name.is_empty() || !params.insert(p.name) {
                    return Err(bad(row.name));
                }
            }
            let mut captures = BTreeSet::new();
            for segment in parts(row.pattern) {
                if let Some(name) = segment.strip_prefix(':') {
                    if !name
                        .starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '_' | '$'))
                        || !name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_$".contains(&b))
                        || !captures.insert(name)
                        || !row.params.iter().any(|p| p.name == name && p.required)
                    {
                        return Err(bad(row.name));
                    }
                } else if !identifier(segment) {
                    return Err(bad(row.name));
                }
            }
            if row
                .params
                .iter()
                .any(|p| p.name.starts_with('_') && !captures.contains(p.name))
            {
                return Err(bad(row.name));
            }
            if row.places.is_empty() {
                return Err(bad(row.name));
            }
            for (i, place) in row.places.iter().enumerate() {
                if row.places[..i].contains(place) {
                    return Err(bad(row.name));
                }
                if let Place::Outlet(name) = place {
                    if !identifier(name) {
                        return Err(bad(row.name));
                    }
                }
            }
            for (i, name) in row.outlets.iter().enumerate() {
                if !identifier(name) || row.outlets[..i].contains(name) {
                    return Err(bad(row.name));
                }
            }
            for context in row.contexts {
                if !table.row(context)?.places.contains(&Place::Context) {
                    return Err(bad(row.name));
                }
            }
            if let Some(context) = row.default_context {
                if !row.contexts.contains(&context)
                    || table.destination(context, BTreeMap::new()).is_err()
                {
                    return Err(bad(row.name));
                }
            }
            let mut ancestor = row;
            let mut seen = BTreeSet::from([row.name]);
            while let Some(parent) = ancestor.parent {
                ancestor = table.row(parent)?;
                if !seen.insert(parent) || !ancestor.places.contains(&Place::Main) {
                    return Err(bad(row.name));
                }
                for p in ancestor.params.iter().filter(|p| p.required) {
                    if !row
                        .params
                        .iter()
                        .any(|q| q.name == p.name && q.kind == p.kind && q.required)
                    {
                        return Err(bad(row.name));
                    }
                }
            }
        }
        for (i, a) in rows.iter().enumerate() {
            for b in &rows[..i] {
                let x: Vec<_> = parts(a.pattern).collect();
                let y: Vec<_> = parts(b.pattern).collect();
                if x.len() == y.len()
                    && x.iter()
                        .zip(y)
                        .all(|(x, y)| x == &y || x.starts_with(':') || y.starts_with(':'))
                {
                    return Err(bad(a.name));
                }
            }
        }
        Ok(table)
    }
    pub fn rows(&self) -> &'a [Route<'a>] {
        self.rows
    }
    pub fn row(&self, name: &str) -> Result<&'a Route<'a>, Refusal> {
        self.rows.iter().find(|r| r.name == name).ok_or_else(|| {
            refuse(
                Reason::UnknownRoute,
                name,
                "use a destination declared in the routes table",
            )
        })
    }
    pub fn destination(
        &self,
        route: &str,
        params: BTreeMap<String, Parameter>,
    ) -> Result<Destination, Refusal> {
        let row = self.row(route)?;
        for (name, value) in &params {
            let p = row.params.iter().find(|p| p.name == name).ok_or_else(|| {
                refuse(
                    Reason::UnknownParameter,
                    name,
                    "declare the parameter on this destination",
                )
            })?;
            if value.kind() != p.kind {
                return Err(refuse(
                    Reason::Type,
                    name,
                    "supply the declared parameter type",
                ));
            }
            if let Parameter::SafeUint(n) = value {
                if *n > SAFE_INT_MAX {
                    return Err(refuse(
                        Reason::Type,
                        name,
                        "use an exact binary64 unsigned integer (0..=9007199254740991)",
                    ));
                }
            }
            if let Parameter::SafeInt(n) = value {
                if !(*n >= SAFE_INT_MIN && *n <= SAFE_INT_MAX as i64) {
                    return Err(refuse(
                        Reason::Type,
                        name,
                        "use an exact binary64 signed integer (-9007199254740991..=9007199254740991)",
                    ));
                }
            }
            if let Parameter::Text(s) = value {
                if parts(row.pattern).any(|s| s.strip_prefix(':') == Some(name))
                    && (s.is_empty() || s == "." || s == ".." || s.contains(['/', '\\']))
                {
                    return Err(refuse(
                        Reason::Type,
                        name,
                        "use a non-empty, non-dot path segment without separators",
                    ));
                }
            }
        }
        for p in row.params.iter().filter(|p| p.required) {
            if !params.contains_key(p.name) {
                return Err(refuse(
                    Reason::Missing,
                    p.name,
                    "supply the required typed parameter",
                ));
            }
        }
        Ok(Destination {
            route: route.to_owned(),
            params,
        })
    }
    /// Construction canonicalizes an explicitly supplied, empty default context to None.
    pub fn location(
        &self,
        destination: Destination,
        mut context: Option<Destination>,
        outlets: BTreeMap<String, Location>,
    ) -> Result<Location, Refusal> {
        let row = self.row(destination.route())?;
        if context
            .as_ref()
            .is_some_and(|c| Some(c.route()) == row.default_context && c.params.is_empty())
        {
            context = None;
        }
        let value = Location {
            destination,
            context,
            outlets,
            fragment: None,
        };
        self.validate(&value)?;
        Ok(value)
    }
    pub fn validate(&self, value: &Location) -> Result<(), Refusal> {
        self.validate_at(value, 0, &mut 0, Place::Main)
    }
    pub(crate) fn validate_at(
        &self,
        v: &Location,
        depth: usize,
        count: &mut usize,
        place: Place,
    ) -> Result<(), Refusal> {
        *count += 1 + usize::from(v.context.is_some());
        if depth >= MAX_DEPTH || *count > MAX_NODES {
            return Err(refuse(
                Reason::Limit,
                "location tree",
                "reduce nesting below 8 levels and size to 64 destinations",
            ));
        }
        let row = self.row(v.destination.route())?;
        self.destination(v.destination.route(), v.destination.params.clone())?;
        // Inherited arguments must also satisfy every ancestor's path constraints.
        self.declared_chain(v)?;
        if !row.places.contains(&place) {
            return Err(refuse(
                Reason::Placement,
                row.name,
                "use a declared placement for this destination",
            ));
        }
        if let Some(c) = &v.context {
            self.destination(c.route(), c.params.clone())?;
            if !row.contexts.contains(&c.route())
                || !self.row(c.route())?.places.contains(&Place::Context)
            {
                return Err(refuse(
                    Reason::Placement,
                    c.route(),
                    "choose a context allowed by the destination",
                ));
            }
            if Some(c.route()) == row.default_context && c.params.is_empty() {
                return Err(refuse(
                    Reason::Syntax,
                    c.route(),
                    "omit the implied context",
                ));
            }
        }
        for (name, child) in &v.outlets {
            let declared = row.outlets.iter().find(|n| **n == name).ok_or_else(|| {
                refuse(
                    Reason::Placement,
                    name,
                    "declare this outlet on its owning destination",
                )
            })?;
            self.validate_at(child, depth + 1, count, Place::Outlet(declared))?;
        }
        Ok(())
    }
}
