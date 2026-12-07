//! Terminal colour palettes and `SPT1` Forma style preset mapping (`LLP 1219.000` D1, `LLP 1211`).
//!
//! Maps the closed 6-nibble `StylePreset` (`surface`, `tone`, `emphasis`, `padding`, `gap`,
//! `align`) deterministically to `exact_terminal::{Rgb, Style}` for dark and light terminals.

use exact_sdui_wire::StylePreset;
use exact_terminal::{Rgb, Style};

/// Semantic terminal colour palette for SDUI surfaces (dark and light variants).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TuiSduiTheme {
    pub dark: bool,
    pub fg: Rgb,
    pub fg_muted: Rgb,
    pub fg_accent: Rgb,
    pub fg_success: Rgb,
    pub fg_warning: Rgb,
    pub fg_danger: Rgb,
    pub fg_inverse: Rgb,
    pub bg_canvas: Rgb,
    pub bg_card: Rgb,
    pub bg_subtle: Rgb,
    pub bg_accent_soft: Rgb,
    pub bg_danger_soft: Rgb,
    pub bg_success_soft: Rgb,
    pub bg_elevated: Rgb,
    pub border: Rgb,
    pub border_focus: Rgb,
    pub chart_primary: Rgb,
    pub chart_axis: Rgb,
    pub chart_reticle: Rgb,
    pub slider_fill: Rgb,
    pub slider_track: Rgb,
}

impl TuiSduiTheme {
    /// Crisp high-contrast dark terminal theme.
    pub const fn dark() -> Self {
        Self {
            dark: true,
            fg: Rgb(236, 240, 248),
            fg_muted: Rgb(148, 163, 184),
            fg_accent: Rgb(96, 165, 250),
            fg_success: Rgb(74, 222, 128),
            fg_warning: Rgb(251, 191, 36),
            fg_danger: Rgb(248, 113, 113),
            fg_inverse: Rgb(15, 23, 42),
            bg_canvas: Rgb(15, 23, 42),
            bg_card: Rgb(24, 34, 54),
            bg_subtle: Rgb(30, 41, 59),
            bg_accent_soft: Rgb(23, 37, 84),
            bg_danger_soft: Rgb(69, 10, 10),
            bg_success_soft: Rgb(20, 48, 34),
            bg_elevated: Rgb(36, 48, 70),
            border: Rgb(71, 85, 105),
            border_focus: Rgb(96, 165, 250),
            chart_primary: Rgb(56, 189, 248),
            chart_axis: Rgb(100, 116, 139),
            chart_reticle: Rgb(251, 191, 36),
            slider_fill: Rgb(96, 165, 250),
            slider_track: Rgb(71, 85, 105),
        }
    }

    /// Clean light terminal theme.
    pub const fn light() -> Self {
        Self {
            dark: false,
            fg: Rgb(15, 23, 42),
            fg_muted: Rgb(100, 116, 139),
            fg_accent: Rgb(37, 99, 235),
            fg_success: Rgb(22, 163, 74),
            fg_warning: Rgb(202, 138, 4),
            fg_danger: Rgb(220, 38, 38),
            fg_inverse: Rgb(248, 250, 252),
            bg_canvas: Rgb(248, 250, 252),
            bg_card: Rgb(255, 255, 255),
            bg_subtle: Rgb(241, 245, 249),
            bg_accent_soft: Rgb(219, 234, 254),
            bg_danger_soft: Rgb(254, 226, 226),
            bg_success_soft: Rgb(220, 252, 231),
            bg_elevated: Rgb(226, 232, 240),
            border: Rgb(148, 163, 184),
            border_focus: Rgb(37, 99, 235),
            chart_primary: Rgb(2, 132, 199),
            chart_axis: Rgb(148, 163, 184),
            chart_reticle: Rgb(217, 119, 6),
            slider_fill: Rgb(37, 99, 235),
            slider_track: Rgb(203, 213, 225),
        }
    }

    /// Select dark or light theme from a boolean flag.
    pub const fn for_scheme(dark: bool) -> Self {
        if dark {
            Self::dark()
        } else {
            Self::light()
        }
    }

    /// Decode a packed `SPT1` style word (returning `StylePreset::default()` on `0` or invalid).
    pub fn unpack_preset(style_word: u32) -> StylePreset {
        StylePreset::unpack(style_word).unwrap_or_default()
    }

    /// Optional background fill for a `StylePreset::surface` nibble.
    pub const fn surface_bg(&self, surface: u8) -> Option<Rgb> {
        match surface {
            1 => Some(self.bg_card),
            2 => Some(self.bg_subtle),
            3 => Some(self.bg_accent_soft),
            4 => Some(self.bg_danger_soft),
            5 => Some(self.bg_success_soft),
            6 => Some(self.bg_card),
            7 => Some(self.bg_elevated),
            _ => None,
        }
    }

    /// Whether a `StylePreset::surface` nibble draws a box border around the container.
    pub const fn surface_has_border(surface: u8) -> bool {
        matches!(surface, 1 | 6 | 7)
    }

    /// Foreground colour for a `StylePreset::tone` nibble.
    pub const fn tone_fg(&self, tone: u8) -> Rgb {
        match tone {
            1 => self.fg_muted,
            2 => self.fg_accent,
            3 => self.fg_success,
            4 => self.fg_warning,
            5 => self.fg_danger,
            6 => self.fg_inverse,
            _ => self.fg,
        }
    }

    /// Resolve a terminal text [`Style`] from a packed `SPT1` style word.
    pub fn text_style(&self, style_word: u32) -> Style {
        let p = Self::unpack_preset(style_word);
        let fg = Some(self.tone_fg(p.tone));
        let bg = self.surface_bg(p.surface);
        let mut s = Style {
            fg,
            bg,
            ..Style::default()
        };
        match p.emphasis {
            1 => s.bold = true,   // title
            2 => s.bold = true,   // subtitle
            3 => s.faint = true,  // caption
            4 => s.bold = true,   // metric
            5 => s.italic = true, // mono
            6 => s.bold = true,   // strong
            _ => {}
        }
        if p.tone == 1 {
            s.faint = true;
        }
        s
    }

    /// Horizontal cell padding for a `StylePreset::padding` nibble.
    pub const fn pad_x(padding: u8) -> i32 {
        match padding {
            0 => 0,
            1 | 2 => 1,
            3..=5 => 2,
            _ => 0,
        }
    }

    /// Vertical cell gap for a `StylePreset::gap` nibble.
    pub const fn gap_y(gap: u8) -> i32 {
        match gap {
            0 | 1 => 0,
            2..=5 => 1,
            _ => 0,
        }
    }
}
