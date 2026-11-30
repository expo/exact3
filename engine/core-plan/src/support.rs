//! A positive row means this format-6 construct has a lowering at boot.
//! Value, shape and ownership restrictions are checked per occurrence.
use exact_core::{layout_seam::LayoutKind, style_ir::StylePropId as P};

#[derive(Clone, Copy)]
pub(crate) enum Lower {
    Metadata,
    Literal,
    Property(Field),
    ControlType,
    PlaceholderColour,
    Paint(u16),
    Node(LayoutKind),
    Style(P),
    /// A property the node carries as a column: its ordinal in the kernel schema and
    /// the schema's kind for it.
    Column(u16, K),
}
impl Lower {
    pub(super) fn style(self) -> Option<P> {
        match self {
            Self::Style(p) => Some(p),
            _ => None,
        }
    }
    pub(super) fn column(self) -> bool {
        matches!(self, Self::Column(..))
    }
    pub(super) fn field(self, written: bool) -> Option<Field> {
        match self {
            Self::Style(p) => Some(Field::Style(p, written)),
            Self::Paint(id) => Some(Field::HostStyle(id)),
            Self::Property(f) => Some(f),
            Self::Column(id, kind) => Some(Field::Column(id, kind)),
            _ => None,
        }
    }
}
use exact_core::scene_delta::columns::Kind as K;
pub(super) use exact_core::scene_delta::Field;
use exact_core::scene_delta::StringProperty as S;
use Field::{Heading, Role, String as StrField};
use Lower::*;

include!(concat!(env!("OUT_DIR"), "/admission.rs"));

/// The kind a property of this ordinal is carried as: each property of the kernel schema
/// without a row of its own. Reached through the columns' link alone.
pub(crate) fn carried(prop: u16) -> Option<K> {
    let at = CARRIED.binary_search_by_key(&prop, |row| row.0).ok()?;
    Some(match CARRIED[at].1 {
        0 => K::Str,
        1 => K::Bool,
        2 => K::Int,
        _ => K::Float,
    })
}

/// The name of the property a field of a node's own is lowered from.
pub(crate) fn named(field: Field) -> Option<&'static str> {
    let own = |row: &&(&str, Lower)| matches!(row.1, Lower::Property(f) if f == field);
    SUPPORT.iter().find(own)?.0.strip_prefix("prop.")
}

pub(crate) fn lookup(key: &str) -> Option<Lower> {
    if let Some(name) = key.strip_prefix("stdlib.") {
        return exact_plan::Stdlib::from_name(name)
            .filter(|f| exact_core_eval::calls::supports(*f))
            .map(|_| Literal);
    }
    if let Some(name) = key.strip_prefix("opcode.") {
        return exact_core_eval::supports(name).then_some(Literal);
    }
    if key == "slots.init"
        || key
            .strip_prefix("types.kind.")
            .is_some_and(|name| exact_plan::TypeKind::from_name(name).is_some())
    {
        return Some(Metadata);
    }
    SUPPORT.iter().find(|(name, _)| *name == key).map(|r| r.1)
}
