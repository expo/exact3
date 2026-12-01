//! Controls outside the generator's range: small parametric families, one a
//! solver rule, whose parameters go past what the generator emits. They are
//! development only: they are not part of either seed set, and the corpus
//! ledgers do not count them. Each control is written by the shared
//! declaration table (`Property::declaration` for the browser and
//! `Property::apply` for the engine) plus the few declarations the table has
//! no row for, which `Extra` writes to both sides. Inline spans and runs of
//! text after an element are not principal boxes: the browser measures only
//! the boxes marked `data-box`, and the engine's frames are read for the same
//! boxes.
#[cfg(test)]
mod aligned_collapse;
#[cfg(test)]
mod bidi_pieces;
#[cfg(test)]
mod bidi_wrap;
#[cfg(test)]
mod block_justify;
#[cfg(test)]
mod button_box;
#[cfg(test)]
mod clamp;
#[cfg(test)]
mod clearance_nested;
mod client;
#[cfg(test)]
mod column_intrinsic;
#[cfg(test)]
mod column_nested;
#[cfg(test)]
mod column_overflow;
#[cfg(test)]
mod column_short;
mod columns;
#[cfg(test)]
mod cyclic_leaf;
#[cfg(test)]
mod cyclic_minimum;
#[cfg(test)]
mod cyclic_preferred;
#[cfg(test)]
mod drawn;
#[cfg(test)]
mod drawn_flex;
mod effect_controls;
#[path = "../../../parity/tests/suite/effects.rs"]
mod effects;
#[cfg(test)]
mod equivalent;
#[cfg(test)]
mod equivalent_tests;
#[cfg(test)]
mod every_solver;
mod families;
mod flex_baseline;
#[cfg(test)]
mod flex_column_ratio;
#[cfg(test)]
mod flex_contribution;
mod flex_items;
mod flex_keywords;
mod flex_static_root;
#[cfg(test)]
mod floats;
#[cfg(test)]
mod fragment_baseline;
#[cfg(test)]
mod grid_block_constraint;
#[cfg(test)]
mod grid_fractions;
#[cfg(test)]
mod grid_positioned_padded;
#[cfg(test)]
mod grid_ratio_heights;
mod grid_span_limits;
#[cfg(test)]
mod grid_static_rtl;
#[cfg(test)]
mod grid_stretch;
#[cfg(test)]
mod grid_track_minimum;
#[cfg(test)]
mod inline;
#[cfg(test)]
mod justify_spaces;
#[cfg(test)]
mod leading;
#[cfg(test)]
mod margins;
mod overflow_projection;
#[cfg(test)]
mod paragraph_edges;
#[cfg(test)]
mod place_space;
#[cfg(test)]
mod positioned_ratio;
mod ratio_controls;
#[cfg(test)]
mod ratio_minimum;
mod read;
#[cfg(test)]
mod repairs;
#[cfg(test)]
mod replaced;
#[cfg(test)]
mod rtl_overflow;
#[cfg(test)]
mod rtl_placement;
#[cfg(test)]
mod scroll_alignment;
#[cfg(test)]
mod scroll_flex;
#[cfg(test)]
mod scroll_measure;
#[cfg(all(test, debug_assertions))]
mod seeds;
#[cfg(test)]
mod static_alignment;
#[cfg(test)]
mod static_position;
#[cfg(test)]
mod svg_default;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod trailing_space;
#[cfg(test)]
mod translate_overflow;
#[cfg(test)]
mod vertical_align;
#[cfg(test)]
mod viewport_direction;
#[cfg(test)]
mod wrapping;
#[cfg(test)]
mod writing_mode;

use crate::property::Property;
use exact_layout::{BoxStyle, FloatSide, LayoutUnit, LengthValue, TextStyle, UnicodeBidi};
use std::fmt::Write;

/// A declaration the shared table has no row for, written to both sides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extra {
    UnicodeBidiPlaintext,
    /// `line-height` in sixty-fourths of a pixel.
    LineHeightUnits(i32),
    Float(FloatSide),
    Effect(effects::Effect),
    AutoRatio(u16, u16),
    FlexIntrinsic(flex_keywords::Dimension, exact_layout::IntrinsicSizeKeyword),
    /// A grow (`true`) or shrink factor the table's quarters cannot write.
    FlexFactor(bool, f32),
    /// A size in sixty-fourths of a pixel that single-precision pixels hold
    /// exactly and the table's sixteen bits cannot write.
    Wide(&'static str, i32),
}

impl Extra {
    fn css(self) -> (&'static str, String) {
        match self {
            Self::UnicodeBidiPlaintext => ("unicode-bidi", "plaintext".into()),
            Self::LineHeightUnits(units) => {
                ("line-height", format!("{}px", f64::from(units) / 64.))
            }
            Self::Float(side) => (
                "float",
                match side {
                    FloatSide::Left => "left",
                    FloatSide::Right => "right",
                    _ => "none",
                }
                .into(),
            ),
            Self::Effect(effect) => match effect {
                effects::Effect::Filter => ("filter", "blur(0px)".into()),
                effects::Effect::BackdropFilter => ("backdrop-filter", "blur(1px)".into()),
                effects::Effect::Rotate => ("rotate", "0deg".into()),
                effects::Effect::Scale => ("scale", "1".into()),
                effects::Effect::Transform => ("transform", "translateX(0px)".into()),
                effects::Effect::Translate([x, y]) => ("translate", format!("{x}px {y}px")),
            },
            Self::FlexIntrinsic(dimension, keyword) => dimension.css(keyword),
            Self::AutoRatio(w, h) => ("aspect-ratio", format!("auto {w} / {h}")),
            Self::FlexFactor(true, v) => ("flex-grow", v.to_string()),
            Self::FlexFactor(false, v) => ("flex-shrink", v.to_string()),
            Self::Wide(name, units) => (name, format!("{}px", f64::from(units) / 64.)),
        }
    }

    fn apply(self, style: &mut BoxStyle, text: &mut TextStyle) {
        match self {
            Self::UnicodeBidiPlaintext => text.unicode_bidi = UnicodeBidi::Plaintext,
            Self::LineHeightUnits(units) => text.line_height = Some(LayoutUnit::from_raw(units)),
            Self::Float(side) => style.float = side,
            Self::Effect(_) => {
                let (name, value) = self.css();
                let mut slots = [None; 6];
                effects::Effect::parse(&mut slots, name, &value).unwrap();
                slots
                    .into_iter()
                    .flatten()
                    .next()
                    .unwrap()
                    .lower(style)
                    .unwrap();
            }
            Self::FlexIntrinsic(dimension, keyword) => dimension.apply(keyword, style),
            Self::AutoRatio(w, h) => {
                style.aspect_ratio = Some(exact_layout::AspectRatio::new(w.into(), h.into()));
                style.aspect_ratio_content_box = true;
            }
            Self::FlexFactor(true, v) => style.flex_grow = v,
            Self::FlexFactor(false, v) => style.flex_shrink = v,
            Self::Wide(name, units) => {
                let px = units as f32;
                assert_eq!(px as i32, units, "{name} is wider than single precision");
                let value = LengthValue::Px(px / 64.);
                let axis = usize::from(name.ends_with("height"));
                match name.split('-').next().unwrap() {
                    "flex" => style.flex_basis = value,
                    "min" => style.min_size[axis] = value,
                    "max" => style.max_size[axis] = value,
                    _ => style.size[axis] = value,
                }
            }
        }
    }
}

/// One child of a control box: a run of text or an element.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    Box(C),
}

/// A control box: a measured `div`, or an inline `span` that is not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct C {
    pub span: bool,
    pub properties: Vec<Property>,
    pub extra: Vec<Extra>,
    pub parts: Vec<Part>,
}

impl C {
    pub fn div() -> Self {
        Self::default()
    }

    pub fn span() -> Self {
        Self {
            span: true,
            ..Self::default()
        }
    }

    pub fn p(mut self, property: Property) -> Self {
        self.properties.push(property);
        self
    }

    pub fn x(mut self, extra: Extra) -> Self {
        self.extra.push(extra);
        self
    }

    pub fn text(mut self, text: &str) -> Self {
        self.parts.push(Part::Text(text.into()));
        self
    }

    pub fn child(mut self, child: C) -> Self {
        self.parts.push(Part::Box(child));
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = C>) -> Self {
        self.parts.extend(children.into_iter().map(Part::Box));
        self
    }

    /// The measured boxes in preorder.
    pub fn count(&self) -> usize {
        usize::from(!self.span)
            + self
                .parts
                .iter()
                .map(|part| match part {
                    Part::Box(c) => c.count(),
                    Part::Text(_) => 0,
                })
                .sum::<usize>()
    }

    fn write(&self, html: &mut String, index: &mut usize) {
        let tag = if self.span { "span" } else { "div" };
        write!(html, "<{tag}").unwrap();
        if !self.span {
            write!(html, " data-box=\"{index}\"").unwrap();
            *index += 1;
        }
        let declarations: Vec<_> = self
            .properties
            .iter()
            .map(Property::declaration)
            .chain(self.extra.iter().map(|e| e.css()))
            .collect();
        if !declarations.is_empty() {
            html.push_str(" style=\"");
            for (i, (name, value)) in declarations.iter().enumerate() {
                if i != 0 {
                    html.push(';');
                }
                write!(html, "{name}:{value}").unwrap();
            }
            html.push('"');
        }
        html.push('>');
        for part in &self.parts {
            match part {
                Part::Text(text) => {
                    for ch in text.chars() {
                        match ch {
                            '&' => html.push_str("&amp;"),
                            '<' => html.push_str("&lt;"),
                            '>' => html.push_str("&gt;"),
                            '\u{200f}' => html.push_str("&#x200f;"),
                            '\t' => html.push_str("&#9;"),
                            _ => html.push(ch),
                        }
                    }
                }
                Part::Box(child) => child.write(html, index),
            }
        }
        write!(html, "</{tag}>").unwrap();
    }

    /// The page the browser measures: the corpus's viewport shell around the
    /// control.
    pub fn browser_html(&self) -> String {
        let mut html = String::from("<div style=\"");
        for (i, property) in crate::document::viewport().properties.iter().enumerate() {
            let (name, value) = property.declaration();
            if i != 0 {
                html.push(';');
            }
            write!(html, "{name}:{value}").unwrap();
        }
        html.push_str("\">");
        self.write(&mut html, &mut 0);
        html.push_str("</div>");
        html
    }
}

/// One control: its family, a name that states its parameters, the document,
/// and whether the engine lays the control's root out as the job's root
/// instead of inside the viewport shell.
#[derive(Clone, Debug)]
pub struct Control {
    pub family: &'static str,
    pub name: String,
    pub root: C,
    pub job_root: bool,
}

pub use families::all;

mod column_context;
mod column_row_height;
#[cfg(test)]
mod style_support;

#[cfg(test)]
mod calculated_width;

#[cfg(test)]
mod paragraph_runs;
#[cfg(test)]
mod text_properties;
