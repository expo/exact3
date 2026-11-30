use super::read::read;
use super::tests::{browser_captures, captures_for, ledger_for};
use super::{Control, Extra, C};
use crate::property::{Extent, Factor, Property as P, Size};
use exact_layout::{AlignItems, BoxStyle, Display, FlexDirection as F, IntrinsicSizeKeyword as K};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dimension {
    Width,
    Height,
    Basis,
}

impl Dimension {
    pub(super) fn css(self, keyword: K) -> (&'static str, String) {
        let name = match self {
            Self::Width => "width",
            Self::Height => "height",
            Self::Basis => "flex-basis",
        };
        let value = match keyword {
            K::MinContent => "min-content",
            K::MaxContent => "max-content",
            K::FitContent => "fit-content",
        };
        (name, value.into())
    }
    pub(super) fn apply(self, keyword: K, style: &mut BoxStyle) {
        match self {
            Self::Width => style.flex_item_keywords.set_preferred(0, Some(keyword)),
            Self::Height => style.flex_item_keywords.set_preferred(1, Some(keyword)),
            Self::Basis => style.flex_item_keywords.set_basis(Some(keyword)),
        };
    }
}

const FILE: &str = "controls-flex-intrinsic-keywords.tsv";
const CONTEXT_FILE: &str = "controls-flex-keyword-context.tsv";

fn positioned_min_content() -> Control {
    let root = C::div()
        .p(P::Display(Display::Flex))
        .p(P::Position(exact_layout::Position::Relative))
        .p(P::Width(Size::Px(83)))
        .p(P::Height(Size::Px(32)))
        .p(P::FontSize(10))
        .child(
            C::div()
                .p(P::Position(exact_layout::Position::Absolute))
                .x(Extra::FlexIntrinsic(Dimension::Width, K::MinContent))
                .text("XX XXX"),
        );
    Control {
        family: "flex-keyword-context",
        name: "absolute width min-content".into(),
        root,
        job_root: true,
    }
}

fn cases() -> Vec<Control> {
    let mut cases = vec![];
    for axis in [F::Row, F::Column] {
        for dimension in [Dimension::Width, Dimension::Height, Dimension::Basis] {
            for keyword in [K::MinContent, K::MaxContent, K::FitContent] {
                for (width, content) in [(39, "XX XXX"), (83, "XXX X"), (31, "XXXXXXX")] {
                    for shrink in [0, 4] {
                        for align in [AlignItems::Start, AlignItems::Stretch] {
                            let item = C::div()
                                .x(Extra::FlexIntrinsic(dimension, keyword))
                                .p(P::FlexShrink(Factor(shrink)))
                                .p(P::PaddingLeft(Extent::Px(3)))
                                .text(content);
                            let root = C::div()
                                .p(P::Display(Display::Flex))
                                .p(P::FlexDirection(axis))
                                .p(P::AlignItems(align))
                                .p(P::Width(Size::Px(width)))
                                .p(P::Height(Size::Px(32)))
                                .p(P::FontSize(10))
                                .child(
                                    C::div()
                                        .p(P::Width(Size::Px(15)))
                                        .p(P::Height(Size::Px(17))),
                                )
                                .child(item);
                            cases.push(Control { family: "flex-intrinsic-keywords", name: format!("{axis:?} {dimension:?} {keyword:?} {width} {content} shrink {shrink} {align:?}"), root, job_root:false });
                        }
                    }
                }
            }
        }
    }
    for dimension in [Dimension::Width, Dimension::Basis] {
        for keyword in [K::MinContent, K::MaxContent, K::FitContent] {
            for width in [1, 49, 153] {
                for definite in [false, true] {
                    for grow in [0, 4] {
                        let mut item = C::div()
                            .x(Extra::FlexIntrinsic(dimension, keyword))
                            .p(P::PaddingLeft(Extent::Px(3)))
                            .p(P::FlexGrow(Factor(grow)))
                            .text("XX XXXX XXX");
                        if definite {
                            item = item.p(match dimension {
                                Dimension::Basis => P::Width(Size::Px(21)),
                                _ => P::FlexBasis(Size::Px(23)),
                            });
                        }
                        let inner = C::div()
                            .p(P::Display(Display::Flex))
                            .child(item)
                            .child(C::div().text("X"));
                        let outer = C::div().p(P::Display(Display::InlineFlex)).child(inner);
                        let root = C::div()
                            .p(P::Width(Size::Px(width)))
                            .p(P::FontSize(10))
                            .child(outer);
                        cases.push(Control { family: "flex-intrinsic-keywords", name: format!("nested {dimension:?} {keyword:?} {width} definite {definite} grow {grow}"), root, job_root:false });
                    }
                }
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn pinned_flex_intrinsic_keywords() {
    browser_captures(FILE, &cases());
    browser_captures(CONTEXT_FILE, &[positioned_min_content()]);
}
#[test]
fn flex_intrinsic_keywords_match() {
    let cases = cases();
    let stored = captures_for(FILE);
    let readings: Vec<_> = cases.iter().map(read).collect();
    let ledger = ledger_for(&cases, &readings, &stored);
    assert_eq!(ledger.lines().count(), 2, "{ledger}");
}

#[test]
fn unread_flex_item_keywords_are_refused() {
    use exact_layout::Position;
    let positioned = positioned_min_content();
    let reading = read(&positioned);
    let ledger = ledger_for(&[positioned], &[reading], &captures_for(CONTEXT_FILE));
    assert_eq!(
        ledger.lines().last(),
        Some(
            "flex-keyword-context\tabsolute width min-content\trefused: MisplacedFlexItemKeywords"
        )
    );
    for dimension in [Dimension::Width, Dimension::Height, Dimension::Basis] {
        let item = C::div()
            .x(Extra::FlexIntrinsic(dimension, K::FitContent))
            .text("XX XXX");
        let refused = |root| {
            let case = Control {
                family: "flex-intrinsic-keywords",
                name: "unread keyword".into(),
                root,
                job_root: true,
            };
            assert_eq!(
                read(&case).unwrap_err(),
                "refused: MisplacedFlexItemKeywords"
            );
        };
        refused(item.clone());
        for display in [Display::Block, Display::Grid] {
            refused(C::div().p(P::Display(display)).child(item.clone()));
        }
        refused(
            C::div()
                .p(P::ColumnCount(crate::property::ColumnCount(
                    2.try_into().unwrap(),
                )))
                .child(item.clone()),
        );
        for position in [Position::Absolute, Position::Fixed] {
            refused(
                C::div()
                    .p(P::Display(Display::Flex))
                    .child(item.clone().p(P::Position(position))),
            );
        }
        refused(C::div().child(item.clone().p(P::Display(Display::Inline))));
        refused(
            C::div()
                .p(P::Display(Display::Flex))
                .child(item.clone().p(P::Display(Display::Contents))),
        );
        let case = Control {
            family: "flex-intrinsic-keywords",
            name: "flattened flex item".into(),
            job_root: true,
            root: C::div()
                .p(P::Display(Display::Flex))
                .child(C::div().p(P::Display(Display::Contents)).child(item)),
        };
        read(&case).unwrap();
    }
}
