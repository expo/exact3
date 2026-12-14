use crate::{
    Direction, Hyphens, Overflow, ScrollSnapAlign, ScrollSnapType, TextAlign, TextBoxEdge,
    TextBoxTrim, TextDecorationLine, TouchAction, WhiteSpace,
};
use alloc::borrow::Cow;
use alloc::format;
use alloc::vec::Vec;

/// Small integer-key hasher shared by `exact-kernel` and `exact-scene`.
/// Not a cryptographic hash; only for internal integer node/layout identities.
#[derive(Debug, Default)]
pub struct IdHasher(u64);

impl core::hash::Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }
    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }
    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

/// What a button does to a dialog or popover target (`LLP 1172.023.000` §9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogAction {
    /// `show-popover`, or `popovertargetaction="show"`.
    Show,
    /// `hide-popover`, or `popovertargetaction="hide"`.
    Hide,
    /// `toggle-popover`, or a `popovertarget` with any other action.
    Toggle,
    /// `show-modal` on a `dialog`.
    ShowModal,
    /// `close` on a `dialog`.
    Close,
}

impl Overflow {
    /// CSS Overflow 3 §3.1: visible/clip compute to auto/hidden beside
    /// a scrolling axis; together they remain non-scrolling.
    pub fn computed(self, other: Self) -> Self {
        match self {
            Self::Visible if !matches!(other, Self::Visible | Self::Clip) => Self::Auto,
            Self::Clip if !matches!(other, Self::Visible | Self::Clip) => Self::Hidden,
            value => value,
        }
    }
}

impl Direction {
    /// LLP 1263.001 D2. Resolve the image's logical edges in its own direction.
    pub fn image_edges(self, value: &str) -> Option<u32> {
        if value.trim() == "none" {
            return Some(0);
        }
        let mut edges = 0;
        for word in value.split_ascii_whitespace() {
            let bit = match (word, self) {
                ("top", _) => 1,
                ("end", Self::Ltr) | ("start", Self::Rtl) => 2,
                ("bottom", _) => 4,
                ("start", Self::Ltr) | ("end", Self::Rtl) => 8,
                _ => return None,
            };
            if edges & bit != 0 {
                return None;
            }
            edges |= bit;
        }
        (edges != 0).then_some(edges)
    }
}

impl TextAlign {
    /// CSS's `start` and `end` as `left` or `right` for a paragraph whose
    /// base direction is `direction`; every other value is already physical.
    pub fn physical(self, direction: Direction) -> TextAlign {
        match (self, direction) {
            (TextAlign::Start, Direction::Ltr) | (TextAlign::End, Direction::Rtl) => {
                TextAlign::Left
            }
            (TextAlign::Start, Direction::Rtl) | (TextAlign::End, Direction::Ltr) => {
                TextAlign::Right
            }
            (other, _) => other,
        }
    }
}

impl Hyphens {
    /// `text` as this paragraph's runs carry it: under `hyphens: none` a
    /// soft hyphen is no break, so it becomes U+034F COMBINING GRAPHEME
    /// JOINER, as invisible, no break opportunity (UAX #14 CM), and the
    /// same length in UTF-8 and UTF-16, so no offset moves.
    pub fn shown(self, text: Cow<'_, str>) -> Cow<'_, str> {
        if self != Hyphens::None || !text.contains('\u{ad}') {
            return text;
        }
        Cow::Owned(text.replace('\u{ad}', "\u{34f}"))
    }
}

impl WhiteSpace {
    /// Whether consecutive spaces and spaces at line edges are preserved
    /// (`pre` and `pre-wrap`, matching `exact_textflow::WhiteSpace::preserves`).
    pub const fn preserves(self) -> bool {
        matches!(self, Self::Pre | Self::PreWrap)
    }
}

impl TextBoxTrim {
    /// Whether the first line's over edge is cut.
    pub fn start(self) -> bool {
        matches!(self, TextBoxTrim::TrimStart | TextBoxTrim::TrimBoth)
    }

    /// Whether the last line's under edge is cut.
    pub fn end(self) -> bool {
        matches!(self, TextBoxTrim::TrimEnd | TextBoxTrim::TrimBoth)
    }
}

/// `text-box-edge`'s over edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverEdge {
    /// The font's ascent.
    Text = 0,
    /// The cap height.
    Cap = 1,
    /// The x-height.
    Ex = 2,
}

/// `text-box-edge`'s under edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnderEdge {
    /// The font's descent.
    Text = 0,
    /// The alphabetic baseline.
    Alphabetic = 1,
}

impl TextBoxEdge {
    /// The over edge: `auto` is `text`.
    pub fn over(self) -> OverEdge {
        use TextBoxEdge::*;
        match self {
            Cap | CapAlphabetic => OverEdge::Cap,
            Ex | ExAlphabetic => OverEdge::Ex,
            Auto | Text | TextAlphabetic => OverEdge::Text,
        }
    }

    /// The under edge: one keyword leaves it `text`.
    pub fn under(self) -> UnderEdge {
        use TextBoxEdge::*;
        match self {
            TextAlphabetic | CapAlphabetic | ExAlphabetic => UnderEdge::Alphabetic,
            Auto | Text | Cap | Ex => UnderEdge::Text,
        }
    }
}

impl TextDecorationLine {
    /// CSS's `text-decoration-line`: one keyword, or `underline` and
    /// `line-through` in either order. The pair's name is CSS's two
    /// keywords, which the web writes as it is (LLP 1081 D2).
    pub fn from_css(text: &str) -> Option<Self> {
        let lower = text.to_ascii_lowercase();
        let mut words: Vec<&str> = lower.split_ascii_whitespace().collect();
        words.sort_unstable();
        match words[..] {
            ["line-through", "underline"] => Some(Self::UnderlineLineThrough),
            [one] => Self::from_name(one),
            _ => None,
        }
    }
}

/// Where a snap area rests along one axis: its start, centre or end at the
/// snapport's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapAlign {
    /// `start`.
    Start,
    /// `center`.
    Center,
    /// `end`.
    End,
}

impl ScrollSnapType {
    /// `none`, or an axis (`x`, `y` or `both`) and a strictness, `proximity`
    /// when unsaid. `x proximity` is the row's `x`.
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

    /// Whether every rest is a snap position (`mandatory`), rather than only
    /// one near a snap position (`proximity`).
    pub fn mandatory(self) -> bool {
        matches!(
            self,
            Self::XMandatory | Self::YMandatory | Self::BothMandatory
        )
    }
}

impl ScrollSnapAlign {
    /// One keyword for both axes, or the block axis's then the inline
    /// axis's. Two equal keywords are the one.
    pub fn from_css(text: &str) -> Option<Self> {
        let lower = text.to_ascii_lowercase();
        match lower.split_ascii_whitespace().collect::<Vec<_>>()[..] {
            [one] => Self::from_name(one),
            [block, inline] if block == inline => Self::from_name(block),
            [block, inline] => Self::from_name(&format!("{block} {inline}")),
            _ => None,
        }
    }

    /// Its alignment along y (the block axis) when `vertical`, else along x
    /// (the inline axis); `None` for `none`.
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

impl TouchAction {
    /// Whether the value leaves pinch zoom to the platform: `auto`,
    /// `manipulation` or any value naming `pinch-zoom` (LLP 1057.001 §2).
    pub fn pinch_zoom(self) -> bool {
        matches!(self, Self::Auto | Self::Manipulation) || self.name().ends_with("pinch-zoom")
    }

    /// The same value's pan axes alone: `pinch-zoom` dropped, which leaves
    /// `none` when it named nothing else. What a pan decides by.
    pub fn pans(self) -> Self {
        match self.name().strip_suffix("pinch-zoom") {
            Some("") => Self::None,
            Some(rest) => Self::from_name(rest.trim_end()).unwrap_or(Self::None),
            None => self,
        }
    }
}
