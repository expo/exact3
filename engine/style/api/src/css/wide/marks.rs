//! What holds a wide colour: each type that keeps `ColorValue`s visits
//! them into a [`WideMark`], for the sweep (`reclaim`).

use super::WideMark;
use crate::css::gradient::{BackgroundImage, Gradient};
use crate::css::svg::filter::{FilterFn, FilterList};
use crate::css::svg::{Paint, PaintFallback};
use crate::css::symbols::SymbolPalette;
use crate::css::{BoxShadows, ColorValue, RowValue, StyleProps, TextShadow};
use crate::{StyleCodec, StyleId, StyleMask};
use std::sync::LazyLock;

/// Visit each colour held.
pub trait Colors {
    /// Mark each `ColorValue` this holds.
    fn colors(&self, m: &mut WideMark);
}

impl Colors for ColorValue {
    fn colors(&self, m: &mut WideMark) {
        m.color(*self);
    }
}

impl<T: Colors> Colors for Option<T> {
    fn colors(&self, m: &mut WideMark) {
        if let Some(c) = self {
            c.colors(m);
        }
    }
}

impl<T: Colors> Colors for [T] {
    fn colors(&self, m: &mut WideMark) {
        for c in self {
            c.colors(m);
        }
    }
}

impl Colors for Paint {
    fn colors(&self, m: &mut WideMark) {
        match self {
            Paint::Color(c) | Paint::Url(_, PaintFallback::Color(c)) => m.color(*c),
            _ => {}
        }
    }
}

impl Colors for BoxShadows {
    fn colors(&self, m: &mut WideMark) {
        for s in &self.0 {
            m.color(s.color);
        }
    }
}

impl Colors for TextShadow {
    fn colors(&self, m: &mut WideMark) {
        if let Some(s) = self.shadow() {
            s.color.colors(m);
        }
    }
}

impl Colors for Gradient {
    fn colors(&self, m: &mut WideMark) {
        for s in &self.stops {
            m.color(s.color);
        }
    }
}

impl Colors for BackgroundImage {
    fn colors(&self, m: &mut WideMark) {
        self.layers().colors(m);
    }
}

impl Colors for FilterList {
    fn colors(&self, m: &mut WideMark) {
        for f in &self.0 {
            if let FilterFn::DropShadow(.., Some(c)) = f {
                m.color(*c);
            }
        }
    }
}

impl Colors for SymbolPalette {
    fn colors(&self, m: &mut WideMark) {
        self.0.colors(m);
    }
}

/// Style rows that can hold a `ColorValue`.
static COLOURED_MASK: LazyLock<StyleMask> = LazyLock::new(|| {
    let mut mask = StyleMask::EMPTY;
    for id in StyleId::ALL {
        let coloured = matches!(
            id.codec(),
            StyleCodec::ColorValue
                | StyleCodec::KeywordColor
                | StyleCodec::Paint
                | StyleCodec::BackgroundImage
                | StyleCodec::MaskImage
                | StyleCodec::BoxShadow
                | StyleCodec::TextShadow
                | StyleCodec::Filter
                | StyleCodec::SymbolPalette
        );
        if coloured {
            mask.set(id);
        }
    }
    mask
});

/// Rows of `style` that can hold a wide colour.
pub fn coloured(style: &StyleProps) -> StyleMask {
    style.mask.intersect(*COLOURED_MASK)
}

impl Colors for StyleProps {
    fn colors(&self, m: &mut WideMark) {
        for id in coloured(self).iter() {
            match self.get(id) {
                RowValue::ColorValue(c) => m.color(c),
                RowValue::Paint(p) => p.colors(m),
                RowValue::BackgroundImage(b) | RowValue::MaskImage(b) => b.colors(m),
                RowValue::BoxShadow(b) => b.colors(m),
                RowValue::TextShadow(t) => t.colors(m),
                RowValue::Filter(f) => f.colors(m),
                RowValue::SymbolPalette(p) => p.colors(m),
                _ => {}
            }
        }
    }
}
