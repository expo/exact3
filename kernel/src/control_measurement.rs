//! Native control measurements and platform fonts. @ref LLP 1104 D4–D5.
//! Field chrome and native button faces share TextMeasurer's defaulted hooks.

use crate::{PropId, PropList};
pub use exact_schema::{ButtonFonts, ControlFont, ControlTextStyles};

/// The native text control whose chrome the host measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    /// Ordinary single-line field (typed keyboards included).
    Field,
    /// Password field.
    SecureField,
    /// Search field.
    SearchField,
    /// Multi-line field.
    Textarea,
}

impl FieldKind {
    /// Kind from the text control's props, without deciding its appearance.
    pub fn from_props(props: &PropList) -> Self {
        if props.str(PropId::SemanticTag) == Some("textarea") {
            return Self::Textarea;
        }
        match props.str(PropId::Type) {
            Some("password") => Self::SecureField,
            Some("search") => Self::SearchField,
            _ => Self::Field,
        }
    }
}

/// The resolved font and kind; a control-size axis can be added beside them
/// when that row lands. The host includes its current traits in its own cache.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldChromeRequest {
    /// Secure and search controls have distinct chrome/cache entries.
    pub kind: FieldKind,
    /// Computed font. An authored family id resolves through the host's
    /// existing catalog; `family` is empty when the kernel has no name for it.
    pub font: ControlFont,
    /// The field is a grouped list row's content (`NodeRef::is_cell_field`,
    /// LLP 1116.005 D2): the field the platform draws in a list's cell. On
    /// iOS the cell is the field, so it has no border of its own; a host
    /// whose field is the same anywhere answers as for any other.
    pub cell: bool,
    /// The field has a `placeholder`. Where a platform floats it above the
    /// text as the field's label (Android's filled field, LLP 1115.001.000
    /// D6), the text sits lower; a host that does not answers as for any other.
    pub labelled: bool,
}

/// Chrome in logical pixels, outside authored content, padding and borders.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FieldChrome {
    /// Top inset.
    pub top: f32,
    /// Right inset.
    pub right: f32,
    /// Bottom inset.
    pub bottom: f32,
    /// Left inset.
    pub left: f32,
    /// Minimum frame height, including chrome; used only for single-line fields.
    pub minimum_height: f32,
    /// A stand-in answer; the host must measure and request relayout before paint.
    pub provisional: bool,
}

impl FieldChrome {
    /// All geometry is finite and nonnegative.
    pub fn is_valid(self) -> bool {
        [
            self.top,
            self.right,
            self.bottom,
            self.left,
            self.minimum_height,
        ]
        .into_iter()
        .all(|v| v.is_finite() && v >= 0.0)
    }
}

/// Image side resolved from the face axis and child order (D3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ButtonImagePlacement {
    /// Before the title in a row.
    #[default]
    Leading,
    /// After the title in a row.
    Trailing,
    /// Before the title in a column.
    Top,
    /// After the title in a column.
    Bottom,
}

/// Resolved values, with each StyleProps mask marking only rows authored on
/// the button or that semantic child (D1–D2). Values are computed, including
/// em resolution and the web's inheritance; an unmarked row is the platform's
/// own answer on Apple, not an instruction to write the computed initial.
#[derive(Debug, Clone, PartialEq)]
pub struct ButtonFaceStyle {
    /// Root font size for the neutral control size's rem typography. Host-only
    /// context shared by measurement and paint, not an authored style row.
    pub root_font_size: f32,
    /// The neutral bar's body and symbol sizes: the image overhangs its body-sized place.
    pub neutral_bar_symbol: Option<(f32, f32)>,
    /// Root font size for an admitted Neutral narrow tab. Host-only geometry
    /// context shared by measurement and paint, not an authored style row.
    pub neutral_tab_root: Option<f32>,
    /// A menu or chooser row, which keeps its own symbol size and spacing.
    pub neutral_menu_row: bool,
    /// Keep tab, segment and menu-row minimums when padding is authored.
    pub neutral_role_floor: bool,
    /// Title typography; its own rows win over the button's.
    pub title: crate::StyleProps,
    /// Subtitle typography, resolved independently in the same way.
    pub subtitle: Option<crate::StyleProps>,
    /// Symbol tint/font; only rows on the image are marked authored (D14).
    pub symbol: crate::StyleProps,
    /// Button padding, radii and platform size/corners, per-side masks included.
    pub button: crate::StyleProps,
    /// Image-to-text gap on the face axis. None asks the host's system spacing.
    pub image_gap: Option<f32>,
    /// Where a radio drawn as a segment sits in its group
    /// ([`crate::segmented`]); None for any other button.
    pub segment: Option<crate::SegmentPlace>,
}

impl ButtonFaceStyle {
    pub(crate) fn resolve_geometry(
        &mut self,
        env: &crate::Env,
        containing_width: Option<f32>,
        frame: crate::Frame,
    ) {
        // With no basis a percentage resolves against 0
        let length = |d: crate::Dimension, basis: Option<f32>| {
            crate::Dimension::Points(d.at_basis(env, basis.unwrap_or(0.0)).max(0.0))
        };
        let s = &mut *self.button.ordinary;
        for side in [
            &mut s.padding_top,
            &mut s.padding_right,
            &mut s.padding_bottom,
            &mut s.padding_left,
        ] {
            *side = length(side.clone(), containing_width);
        }
        // Native configurations and the painted button use circular corners;
        // retain their scalar-radius approximation for percentage corners.
        let basis = Some(frame.width.min(frame.height));
        for corner in [
            &mut s.border_radius_top_left,
            &mut s.border_radius_top_right,
            &mut s.border_radius_bottom_right,
            &mut s.border_radius_bottom_left,
        ] {
            *corner = length(corner.clone(), basis);
        }
    }
}

/// A native button's semantic face and resolved configuration (D11).
#[derive(Debug, Clone, PartialEq)]
pub struct ButtonMeasureRequest {
    /// Title, subtitle, symbol and placement.
    pub face: crate::PressFace,
    /// Resolved rows with authored masks.
    pub style: ButtonFaceStyle,
    /// The `buttonStyle` its author wrote, a name from `buttonStyles`;
    /// `None` when they wrote none, which each host draws as its platform's
    /// own default (LLP 1115.000 D15).
    pub button_style: Option<String>,
    /// Offered border-box width; hosts answer height-for-width.
    pub width: crate::AxisOffer,
}

/// The host's border-box measurement in logical pixels (D11).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ButtonMeasure {
    /// Fitting width.
    pub width: f32,
    /// Fitting height at the offered width.
    pub height: f32,
    /// A stand-in; the host must remeasure before it presents a frame.
    pub provisional: bool,
}

impl ButtonMeasure {
    /// Both axes must be finite and nonnegative.
    pub fn is_valid(self) -> bool {
        self.width.is_finite() && self.width >= 0.0 && self.height.is_finite() && self.height >= 0.0
    }
}
