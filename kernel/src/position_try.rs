//! Re-exported from `exact-style-api::css::position_try` (LLP 1210.000 D1).
pub use exact_style_api::css::position_try::*;

pub(crate) trait BlockTacticExt {
    fn apply(self, style: &mut taffy::style::Style);
}

impl BlockTacticExt for BlockTactic {
    fn apply(self, style: &mut taffy::style::Style) {
        let sides = self.sides();
        let m = style.margin;
        let margins = [m.top, m.right, m.bottom, m.left];
        [
            style.margin.top,
            style.margin.right,
            style.margin.bottom,
            style.margin.left,
        ] = sides.map(|side| margins[usize::from(side)]);
        if sides[0] % 2 == 1 {
            std::mem::swap(&mut style.size.width, &mut style.size.height);
            std::mem::swap(&mut style.min_size.width, &mut style.min_size.height);
            std::mem::swap(&mut style.max_size.width, &mut style.max_size.height);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_attempts_and_combined_flips_round_trip() {
        for (source, expected) in [
            ("none", "none"),
            (
                " FLIP-INLINE , flip-block, flip-inline flip-block ",
                "flip-inline, flip-block, flip-inline flip-block",
            ),
            ("flip-block, flip-block", "flip-block, flip-block"),
            (
                "flip-start, flip-start flip-block,flip-block  Flip-Start",
                "flip-start, flip-start flip-block, flip-block flip-start",
            ),
            (
                "flip-inline flip-start flip-block",
                "flip-inline flip-start flip-block",
            ),
        ] {
            let value = PositionTryFallbacks::parse(source).unwrap();
            assert_eq!(value.css(), expected);
            assert_eq!(PositionTryFallbacks::parse(&value.css()), Some(value));
        }
        for source in [
            "",
            "flip-block,",
            "none, flip-block",
            "flip-block flip-block",
            "flip-start flip-block flip-start",
            "flip-x",
            "--custom",
            "top",
        ] {
            assert_eq!(PositionTryFallbacks::parse(source), None, "{source}");
        }
    }
}
