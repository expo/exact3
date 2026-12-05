//! Pure CSS style enums, `StyleId`, `StyleCodec`, `StyleMask`, `COLOR_ROLES`,
//! `Material`, and `ButtonStyle` generated from `kernel/tables/schema.json`.

#![allow(missing_docs, clippy::all)]

use alloc::{
    borrow::Cow,
    string::{String, ToString},
    vec::Vec,
};

include!(concat!(env!("OUT_DIR"), "/style_schema.rs"));
#[cfg(feature = "css")]
include!(concat!(env!("OUT_DIR"), "/scale_schema.rs"));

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
    /// Under `hyphens: none`, replace soft hyphens with U+034F COMBINING GRAPHEME JOINER.
    pub fn shown(self, text: Cow<'_, str>) -> Cow<'_, str> {
        if self != Hyphens::None || !text.contains('\u{ad}') {
            return text;
        }
        Cow::Owned(text.replace('\u{ad}', "\u{34f}"))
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
    Text = 0,
    Cap = 1,
    Ex = 2,
}

/// `text-box-edge`'s under edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnderEdge {
    Text = 0,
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
    /// CSS's `text-decoration-line`: one keyword, or `underline` and `line-through` in either order.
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

impl TouchAction {
    /// Whether the value leaves pinch zoom to the platform.
    pub fn pinch_zoom(self) -> bool {
        matches!(self, Self::Auto | Self::Manipulation) || self.name().ends_with("pinch-zoom")
    }

    /// The same value's pan axes alone (`pinch-zoom` dropped).
    pub fn pans(self) -> Self {
        match self.name().strip_suffix("pinch-zoom") {
            Some("") => Self::None,
            Some(rest) => Self::from_name(rest.trim_end()).unwrap_or(Self::None),
            None => self,
        }
    }
}
