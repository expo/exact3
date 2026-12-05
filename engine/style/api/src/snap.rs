//! CSS Scroll Snap 1's `scroll-snap-type` (§5.1) and `scroll-snap-align` (§6.1).

use crate::schema::{ScrollSnapAlign, ScrollSnapType};
use alloc::{format, vec::Vec};

/// Where a snap area rests along one axis: its start, centre or end at the snapport's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapAlign {
    Start,
    Center,
    End,
}

impl ScrollSnapType {
    /// `none`, or an axis (`x`, `y` or `both`) and a strictness, `proximity` when unsaid.
    pub fn from_css(text: &str) -> Option<Self> {
        let lower = text.to_ascii_lowercase();
        match lower.split_ascii_whitespace().collect::<Vec<_>>()[..] {
            ["none"] => Some(Self::None),
            [axis] | [axis, "proximity"] if matches!(axis, "x" | "y" | "both") => {
                Self::from_name(axis)
            }
            [axis, "mandatory"] => Self::from_name(&format!("{axis} mandatory")),
            _ => None,
        }
    }

    /// Whether it snaps along x, and along y.
    pub fn axes(self) -> (bool, bool) {
        match self {
            Self::None => (false, false),
            Self::XMandatory | Self::X => (true, false),
            Self::YMandatory | Self::Y => (false, true),
            Self::BothMandatory | Self::Both => (true, true),
        }
    }

    /// Whether every rest is a snap position (`mandatory`).
    pub fn mandatory(self) -> bool {
        matches!(
            self,
            Self::XMandatory | Self::YMandatory | Self::BothMandatory
        )
    }
}

impl ScrollSnapAlign {
    /// One keyword for both axes, or the block axis's then the inline axis's.
    pub fn from_css(text: &str) -> Option<Self> {
        let lower = text.to_ascii_lowercase();
        match lower.split_ascii_whitespace().collect::<Vec<_>>()[..] {
            [one] => Self::from_name(one),
            [block, inline] if block == inline => Self::from_name(block),
            [block, inline] => Self::from_name(&format!("{block} {inline}")),
            _ => None,
        }
    }

    /// Its alignment along y (block) when `vertical`, else along x (inline).
    pub fn along(self, vertical: bool) -> Option<SnapAlign> {
        let name = self.name();
        let word = match name.split_once(' ') {
            Some((block, inline)) => {
                if vertical {
                    block
                } else {
                    inline
                }
            }
            None => name,
        };
        match word {
            "start" => Some(SnapAlign::Start),
            "center" => Some(SnapAlign::Center),
            "end" => Some(SnapAlign::End),
            _ => None,
        }
    }
}
