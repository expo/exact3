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
    pub leading_said: bool,
}
impl ComputedStyle {
    pub(super) fn font_start(&mut self, column: FontColumn, id: u16, shorthand: bool) {
        let row = &STYLES[usize::from(id)];
        self.font_size = row.size;
        self.text.precise_size = 0;
        self.text.font = true;
        self.inherits &= !2;
        let index = usize::from(column.0);
        if shorthand {
            self.inherits &= !(32 | 64);
        }
        if !self.text.own_weight && (shorthand || !self.text.start.weight_said) {
            self.text.start.weight = row.weights[index];
            self.text.start.weight_said = shorthand;
            if self.text.weight != 0 {
                self.text.weight = row.weights[index];
            }
        }
        if shorthand || !self.text.start.leading_said {
            self.text.start.leading = row.leading[index];
            self.text.start.leading_said = shorthand;
        }
    }
}
