//! Closed packed binary `StylePresetTable` (`SPT1`) for `X3WD` and `X3RS` (`LLP 1219.000` D1).
//!
//! Format: `[magic "SPT1" (4 B)][count: u8 <= 64][count * u32_le]`.
//! Each `u32` packs six 4-bit Forma nibbles (high byte strictly `0`, fail-closed):
//! - bits  0..4:  `surface`  (0..=7)
//! - bits  4..8:  `tone`     (0..=6)
//! - bits  8..12: `emphasis` (0..=6)
//! - bits 12..16: `padding`  (0..=5)
//! - bits 16..20: `gap`      (0..=5)
//! - bits 20..24: `align`    (0..=4)
//! - bits 24..32: reserved `0`

use crate::codec::WireError;
use alloc::vec::Vec;

pub const SPT1_MAGIC: [u8; 4] = *b"SPT1";
pub const MAX_STYLE_PRESETS: usize = 64;

pub const SURFACE_NAMES: &[&str] = &[
    "none",
    "card",
    "subtle",
    "accent-soft",
    "danger-soft",
    "success-soft",
    "bordered",
    "elevated",
];

pub const TONE_NAMES: &[&str] = &[
    "default", "muted", "accent", "success", "warning", "danger", "inverse",
];

pub const EMPHASIS_NAMES: &[&str] = &[
    "body", "title", "subtitle", "caption", "metric", "mono", "strong",
];

pub const SPACING_NAMES: &[&str] = &["none", "xs", "sm", "md", "lg", "xl"];

pub const ALIGN_NAMES: &[&str] = &["stretch", "start", "center", "end", "between"];

pub const STYLE_FIELD_NAMES: &[&str] = &["surface", "tone", "emphasis", "padding", "gap", "align"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StylePreset {
    pub surface: u8,
    pub tone: u8,
    pub emphasis: u8,
    pub padding: u8,
    pub gap: u8,
    pub align: u8,
}

impl StylePreset {
    pub const fn is_empty(self) -> bool {
        self.surface == 0
            && self.tone == 0
            && self.emphasis == 0
            && self.padding == 0
            && self.gap == 0
            && self.align == 0
    }

    pub const fn validate(self) -> Result<(), WireError> {
        if (self.surface as usize) >= SURFACE_NAMES.len()
            || (self.tone as usize) >= TONE_NAMES.len()
            || (self.emphasis as usize) >= EMPHASIS_NAMES.len()
            || (self.padding as usize) >= SPACING_NAMES.len()
            || (self.gap as usize) >= SPACING_NAMES.len()
            || (self.align as usize) >= ALIGN_NAMES.len()
        {
            return Err(WireError::InvalidTag);
        }
        Ok(())
    }

    pub const fn pack(self) -> Result<u32, WireError> {
        if let Err(e) = self.validate() {
            return Err(e);
        }
        Ok((self.surface as u32)
            | ((self.tone as u32) << 4)
            | ((self.emphasis as u32) << 8)
            | ((self.padding as u32) << 12)
            | ((self.gap as u32) << 16)
            | ((self.align as u32) << 20))
    }

    pub const fn unpack(word: u32) -> Result<Self, WireError> {
        if (word >> 24) != 0 {
            return Err(WireError::InvalidTag);
        }
        let preset = Self {
            surface: (word & 0xF) as u8,
            tone: ((word >> 4) & 0xF) as u8,
            emphasis: ((word >> 8) & 0xF) as u8,
            padding: ((word >> 12) & 0xF) as u8,
            gap: ((word >> 16) & 0xF) as u8,
            align: ((word >> 20) & 0xF) as u8,
        };
        if let Err(e) = preset.validate() {
            return Err(e);
        }
        Ok(preset)
    }

    pub fn surface_from_name(name: &str) -> Option<u8> {
        SURFACE_NAMES
            .iter()
            .position(|&n| n == name)
            .map(|i| i as u8)
    }

    pub fn tone_from_name(name: &str) -> Option<u8> {
        TONE_NAMES.iter().position(|&n| n == name).map(|i| i as u8)
    }

    pub fn emphasis_from_name(name: &str) -> Option<u8> {
        EMPHASIS_NAMES
            .iter()
            .position(|&n| n == name)
            .map(|i| i as u8)
    }

    pub fn spacing_from_name(name: &str) -> Option<u8> {
        SPACING_NAMES
            .iter()
            .position(|&n| n == name)
            .map(|i| i as u8)
    }

    pub fn align_from_name(name: &str) -> Option<u8> {
        ALIGN_NAMES.iter().position(|&n| n == name).map(|i| i as u8)
    }

    pub const fn with_surface(mut self, v: u8) -> Self {
        self.surface = v;
        self
    }

    pub const fn with_tone(mut self, v: u8) -> Self {
        self.tone = v;
        self
    }

    pub const fn with_emphasis(mut self, v: u8) -> Self {
        self.emphasis = v;
        self
    }

    pub const fn with_padding(mut self, v: u8) -> Self {
        self.padding = v;
        self
    }

    pub const fn with_gap(mut self, v: u8) -> Self {
        self.gap = v;
        self
    }

    pub const fn with_align(mut self, v: u8) -> Self {
        self.align = v;
        self
    }
}

/// Closed table of up to 64 packed Forma style presets (`SPT1`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StylePresetTable {
    entries: Vec<u32>,
}

impl StylePresetTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Intern `preset`, returning `0` for the empty default preset or a 1-based rule index.
    pub fn intern(&mut self, preset: StylePreset) -> Result<u16, WireError> {
        if preset.is_empty() {
            return Ok(0);
        }
        let word = preset.pack()?;
        if let Some(idx) = self.entries.iter().position(|&w| w == word) {
            return Ok((idx + 1) as u16);
        }
        if self.entries.len() >= MAX_STYLE_PRESETS {
            return Err(WireError::BudgetExceeded);
        }
        self.entries.push(word);
        Ok(self.entries.len() as u16)
    }

    /// Look up the packed `u32` word for 1-based `style_rule` (`0` returns `0`).
    pub fn get_word(&self, style_rule: u16) -> u32 {
        if style_rule == 0 {
            return 0;
        }
        self.entries
            .get(usize::from(style_rule - 1))
            .copied()
            .unwrap_or(0)
    }

    pub fn entries(&self) -> &[u32] {
        &self.entries
    }

    /// Encode to canonical `SPT1` bytes (`Vec::new()` when empty).
    pub fn encode(&self) -> Vec<u8> {
        if self.entries.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(5 + self.entries.len() * 4);
        out.extend_from_slice(&SPT1_MAGIC);
        out.push(self.entries.len() as u8);
        for &w in &self.entries {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out
    }

    /// Decode and strictly validate `SPT1` bytes. Empty slice decodes to an empty table.
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        if bytes.len() < 5 {
            return Err(WireError::Truncated);
        }
        if bytes[..4] != SPT1_MAGIC {
            return Err(WireError::InvalidStyleIr);
        }
        let count = usize::from(bytes[4]);
        if count > MAX_STYLE_PRESETS {
            return Err(WireError::BudgetExceeded);
        }
        let expected = 5 + count * 4;
        if bytes.len() < expected {
            return Err(WireError::Truncated);
        }
        if bytes.len() != expected {
            return Err(WireError::InvalidTag);
        }
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let off = 5 + i * 4;
            let word =
                u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
            StylePreset::unpack(word)?;
            entries.push(word);
        }
        Ok(Self { entries })
    }
}
