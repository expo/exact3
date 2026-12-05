//! Typed node properties extracted from `kernel/src/props.rs` (LLP 1210.000 D1).

use crate::{PropId, PropKind};
use smol_str::SmolStr;

/// A typed prop value.
#[derive(Debug, Clone, PartialEq)]
pub enum PropValue {
    /// Immutable UTF-8 text: short strings inline, longer strings shared.
    Str(SmolStr),
    /// A boolean.
    Bool(bool),
    /// A signed integer.
    Int(i64),
    /// A double.
    Float(f64),
}

impl PropValue {
    pub fn kind(&self) -> PropKind {
        match self {
            PropValue::Str(_) => PropKind::Str,
            PropValue::Bool(_) => PropKind::Bool,
            PropValue::Int(_) => PropKind::Int,
            PropValue::Float(_) => PropKind::Float,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            PropValue::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            PropValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            PropValue::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_float(&self) -> Option<f64> {
        match self {
            PropValue::Float(f) => Some(*f),
            _ => None,
        }
    }
}

impl From<&str> for PropValue {
    fn from(s: &str) -> Self {
        PropValue::Str(s.into())
    }
}

impl From<String> for PropValue {
    fn from(s: String) -> Self {
        PropValue::Str(s.into())
    }
}

impl From<bool> for PropValue {
    fn from(b: bool) -> Self {
        PropValue::Bool(b)
    }
}

impl From<i64> for PropValue {
    fn from(i: i64) -> Self {
        PropValue::Int(i)
    }
}

impl From<f64> for PropValue {
    fn from(f: f64) -> Self {
        PropValue::Float(f)
    }
}

/// One node's props, sorted by [`PropId`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PropList {
    entries: Vec<(PropId, PropValue)>,
}

impl PropList {
    pub const fn new() -> Self {
        PropList { entries: Vec::new() }
    }

    fn position(&self, id: PropId) -> Result<usize, usize> {
        self.entries.binary_search_by_key(&id, |(k, _)| *k)
    }

    pub fn get(&self, id: PropId) -> Option<&PropValue> {
        self.position(id).ok().map(|i| &self.entries[i].1)
    }

    pub fn str(&self, id: PropId) -> Option<&str> {
        self.get(id).and_then(PropValue::as_str)
    }

    pub fn bool(&self, id: PropId) -> Option<bool> {
        self.get(id).and_then(PropValue::as_bool)
    }

    pub fn link(&self) -> Option<&str> {
        self.str(PropId::Href).filter(|href| !href.is_empty())
    }

    pub fn heading(&self) -> Option<i64> {
        (self.str(PropId::AccessibilityRole) == Some("heading")).then(|| {
            match self.get(PropId::AccessibilityHeadingLevel) {
                Some(PropValue::Int(level)) if *level >= 1 => *level,
                _ => 2,
            }
        })
    }

    pub fn contains(&self, id: PropId) -> bool {
        self.position(id).is_ok()
    }

    pub fn set(&mut self, id: PropId, value: PropValue) -> Option<PropValue> {
        match self.position(id) {
            Ok(i) => Some(std::mem::replace(&mut self.entries[i].1, value)),
            Err(i) => {
                self.entries.reserve_exact(1);
                self.entries.insert(i, (id, value));
                None
            }
        }
    }

    pub fn remove(&mut self, id: PropId) -> Option<PropValue> {
        match self.position(id) {
            Ok(i) => Some(self.entries.remove(i).1),
            Err(_) => None,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (PropId, &PropValue)> {
        self.entries.iter().map(|(k, v)| (*k, v))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}
