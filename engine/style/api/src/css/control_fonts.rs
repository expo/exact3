//! Platform control font structs extracted from `kernel/src/control_measurement.rs` (LLP 1210.000 D1).

use crate::{ControlSize, FontStyle};

#[derive(Debug, Clone, PartialEq)]
pub struct ControlFont {
    pub family: String,
    pub family_id: u16,
    pub size: f32,
    pub weight: u16,
    pub style: FontStyle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControlTextStyles {
    pub field: ControlFont,
    pub textarea: ControlFont,
    pub button: ControlFont,
}

impl ControlTextStyles {
    pub fn is_valid(&self) -> bool {
        [&self.field, &self.textarea, &self.button]
            .into_iter()
            .all(|f| f.size.is_finite() && f.size > 0.0)
    }

    pub fn button_font<'a>(
        &'a self,
        size: ControlSize,
        fonts: Option<&'a ButtonFonts>,
    ) -> &'a ControlFont {
        fonts.and_then(|f| f.get(size)).unwrap_or(&self.button)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ButtonFonts {
    pub mini: Option<ControlFont>,
    pub small: Option<ControlFont>,
    pub medium: Option<ControlFont>,
    pub large: Option<ControlFont>,
}

impl ButtonFonts {
    pub fn get(&self, size: ControlSize) -> Option<&ControlFont> {
        match size {
            ControlSize::Mini => &self.mini,
            ControlSize::Small => &self.small,
            ControlSize::Medium => &self.medium,
            ControlSize::Large => &self.large,
        }
        .as_ref()
    }

    pub fn is_valid(&self) -> bool {
        [&self.mini, &self.small, &self.medium, &self.large]
            .into_iter()
            .flatten()
            .all(|f| f.size.is_finite() && f.size > 0.0)
    }
}
