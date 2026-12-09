//! CSS Scroll Snap 1's `scroll-snap-type` (§5.1) and `scroll-snap-align`
//! (§6.1) (types and methods live in `exact-schema`).
#[cfg(test)]
use crate::generated::{ScrollSnapAlign, ScrollSnapType};
pub use exact_schema::SnapAlign;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strictness_left_unsaid_is_proximity() {
        assert_eq!(ScrollSnapType::from_css("x"), Some(ScrollSnapType::X));
        assert_eq!(
            ScrollSnapType::from_css(" Y  proximity "),
            Some(ScrollSnapType::Y)
        );
        assert_eq!(
            ScrollSnapType::from_css("both mandatory"),
            Some(ScrollSnapType::BothMandatory)
        );
        assert_eq!(ScrollSnapType::from_css("none"), Some(ScrollSnapType::None));
        for refused in ["none mandatory", "block mandatory", "x y", "mandatory", ""] {
            assert_eq!(ScrollSnapType::from_css(refused), None, "{refused}");
        }
        assert_eq!(ScrollSnapType::Both.axes(), (true, true));
        assert!(!ScrollSnapType::Y.mandatory() && ScrollSnapType::YMandatory.mandatory());
    }

    #[test]
    fn two_alignments_are_the_block_axis_then_the_inline() {
        let a = ScrollSnapAlign::from_css("start center").unwrap();
        assert_eq!(a, ScrollSnapAlign::StartCenter);
        assert_eq!(a.along(true), Some(SnapAlign::Start));
        assert_eq!(a.along(false), Some(SnapAlign::Center));
        assert_eq!(
            ScrollSnapAlign::from_css("end end"),
            Some(ScrollSnapAlign::End)
        );
        assert_eq!(ScrollSnapAlign::End.along(true), Some(SnapAlign::End));
        assert_eq!(ScrollSnapAlign::NoneStart.along(true), None);
        assert_eq!(ScrollSnapAlign::from_css("start center end"), None);
    }
}
