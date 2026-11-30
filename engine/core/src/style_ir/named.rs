//! Per-session font starts at the admitted 16-point root size.
use super::*;

struct Named {
    name: &'static str,
    alias: &'static str,
    size: i32,
    weights: [u16; 4],
    leading: [u32; 4],
}
include!(concat!(env!("OUT_DIR"), "/fonts.rs"));

pub(super) fn id(text: &str) -> Option<u16> {
    let name = text.trim();
    STYLES
        .iter()
        .position(|s| {
            name.get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case("-exact-"))
                && name[7..].eq_ignore_ascii_case(s.name)
                || !s.alias.is_empty() && name.eq_ignore_ascii_case(s.alias)
        })
        .map(|i| i as u16)
}
pub(super) fn valid(id: u16) -> bool {
    usize::from(id) < STYLES.len()
}

/// Columns occur in the kernel text-style table's declared order.
#[derive(Clone, Copy, Default)]
pub struct FontColumn(u8);
impl FontColumn {
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
    pub fn from_index(column: usize) -> Option<Self> {
        (column < HEADING.len()).then_some(Self(column as u8))
    }
    pub(super) fn heading(self) -> u16 {
        HEADING[usize::from(self.0)]
    }
}

/// The nearest named style and whether a shorthand supplies its leading or weight.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct FontStart {
    pub weight: u16,
    pub leading: u32,
    pub weight_said: bool,
    pub leading_kind: LeadingKind,
}
/// Named typography supplies a multiplier, unless a nearer declaration supplies
/// its own multiplier, absolute points, or the normal metrics of the face.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum LeadingKind {
    #[default]
    Fallback,
    Shorthand,
    Number,
    Points,
    Normal,
}
const _: () = assert!(core::mem::size_of::<FontStart>() == 8);
impl FontStart {
    pub fn line_height(self, font: f32) -> Option<f32> {
        let value = f32::from_bits(self.leading);
        match self.leading_kind {
            LeadingKind::Number => Some(value * font),
            LeadingKind::Points => Some(value),
            LeadingKind::Normal => None,
            _ => (self.leading != 0).then_some(value * font),
        }
    }
    pub(crate) fn leading_flags(self) -> u8 {
        match self.leading_kind {
            LeadingKind::Fallback => 0,
            LeadingKind::Shorthand => 2,
            LeadingKind::Number => 2 | 4,
            LeadingKind::Points => 2 | 8,
            LeadingKind::Normal => 2 | 16,
        }
    }
    pub(super) fn set_leading(&mut self, v: StyleValue) -> Result<(), CoreFault> {
        (self.leading_kind, self.leading) = match v {
            StyleValue::Length(n) => (LeadingKind::Points, (n as f32 / 64.).to_bits()),
            StyleValue::Factor(n) => (LeadingKind::Number, n),
            StyleValue::Auto => (LeadingKind::Normal, 0),
            _ => return Err(MalformedStyle),
        };
        Ok(())
    }
}
impl ComputedStyle {
    pub(super) fn font_start(
        &mut self,
        column: FontColumn,
        id: u16,
        shorthand: bool,
        own_leading: bool,
    ) {
        let row = &STYLES[usize::from(id)];
        self.font_size = row.size;
        self.text.precise_size = 0;
        self.text.presence |= 1;
        self.inherits &= !2;
        let index = usize::from(column.0);
        if shorthand {
            self.inherits &= !(32 | 64);
        }
        if !self.text.own_weight() && (shorthand || !self.text.start.weight_said) {
            self.text.start.weight = row.weights[index];
            self.text.start.weight_said = shorthand;
            if self.text.weight != 0 {
                self.text.weight = row.weights[index];
            }
        }
        if !own_leading && (shorthand || self.text.start.leading_kind == LeadingKind::Fallback) {
            self.text.start.leading = row.leading[index];
            self.text.start.leading_kind = if shorthand {
                LeadingKind::Shorthand
            } else {
                LeadingKind::Fallback
            };
        }
    }
}
