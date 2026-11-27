//! A positive row means this format-6 construct has a lowering at boot.
//! Value, shape and ownership restrictions are checked per occurrence.
use exact_core::{layout_seam::LayoutKind, style_ir::StylePropId as P};

#[derive(Clone, Copy)]
pub(crate) enum Lower {
    Metadata,
    Literal,
    Property(Field),
    ControlType,
    Node(LayoutKind),
    Style(P),
    Edge(P, usize),
}
impl Lower {
    pub(super) fn style(self) -> Option<P> {
        match self {
            Self::Style(p) | Self::Edge(p, _) => Some(p),
            _ => None,
        }
    }
    pub(super) fn edge(self) -> Option<(P, usize)> {
        match self {
            Self::Edge(p, s) => Some((p, s)),
            _ => None,
        }
    }
    pub(super) fn field(self, written: bool) -> Option<Field> {
        match self {
            Self::Style(p) | Self::Edge(p, _) => Some(Field::Style(p, written)),
            Self::Property(f) => Some(f),
            _ => None,
        }
    }
}
pub(super) use exact_core::scene_delta::Field;
use exact_core::scene_delta::StringProperty as S;
use Field::{Heading, Role, String as StrField};
use Lower::*;

include!(concat!(env!("OUT_DIR"), "/admission.rs"));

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
