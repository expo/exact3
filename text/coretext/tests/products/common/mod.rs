//! One paragraph laid out through whichever breaker a product selects.
use exact_layout::{LayoutUnit, Rounding, TextStyle};
use exact_text::{items::Items, lines::Settings};
use exact_text_typeset::{lines, Typesetter};

pub const TEXT: &str = "A product lays out the text it has, through the breaker it selected.";

pub fn settings() -> Settings {
    Settings {
        width: LayoutUnit::from_f64(120., Rounding::Trunc).unwrap(),
        ..Default::default()
    }
}

#[allow(dead_code)]
pub fn lay_out(typesetter: &mut dyn Typesetter) {
    let styles = [TextStyle::default()];
    let lines = lines(typesetter, &Items::plain(TEXT), &styles, &settings(), None).unwrap();
    let glyphs: usize = lines.iter().map(|line| line.glyphs.len()).sum();
    println!("{} lines, {glyphs} glyphs", lines.len());
}
