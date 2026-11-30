use super::{
    read::read,
    tests::{browser_captures, captures_for, ledger_for},
    Control, C,
};
use crate::property::{Extent, Length, Property as P, Size};
use exact_layout::{
    AlignItems, AlignSelf, Direction, Display, FlexDirection as F, FlexWrap, JustifyContent as J,
    Position,
};

const FILE: &str = "controls-flex-static-root.tsv";
fn cases() -> Vec<Control> {
    let mut cases = Vec::new();
    for (i, axis) in [F::Row, F::Column, F::RowReverse, F::ColumnReverse]
        .into_iter()
        .enumerate()
    {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for align in [
                AlignSelf::Auto,
                AlignSelf::Center,
                AlignSelf::Baseline,
                AlignSelf::End,
            ] {
                for (j, justify) in [J::FlexStart, J::Center, J::SpaceAround]
                    .into_iter()
                    .enumerate()
                {
                    for forwarded in [false, true] {
                        let mut child = C::div()
                            .p(P::Position(Position::Absolute))
                            .p(P::AlignSelf(align))
                            .p(P::MarginLeft(Length::Percent(11)))
                            .p(P::MarginRight(Length::Px(3)))
                            .text(if j == 2 {
                                "XXXXXXXXXXXXXX"
                            } else {
                                "XX XXX XXXXX"
                            });
                        if i == 0 {
                            child = child.p(P::Right(Length::Px(7)));
                        }
                        if i == 1 {
                            child = child.p(P::Top(Length::Percent(9)));
                        }
                        let mut root = C::div()
                            .p(P::Display(Display::Flex))
                            .p(P::Direction(direction))
                            .p(P::FlexDirection(axis))
                            .p(P::JustifyContent(justify))
                            .p(P::AlignItems(AlignItems::End))
                            .p(P::FlexWrap(if j % 2 == 0 {
                                FlexWrap::WrapReverse
                            } else {
                                FlexWrap::Nowrap
                            }))
                            .p(P::FontSize(9))
                            .p(P::Width(Size::Units(6401)))
                            .p(P::Height(Size::Units(4225)))
                            .p(P::PaddingLeft(Extent::Px(4)))
                            .child(child);
                        if forwarded {
                            root = C::div()
                                .p(P::Position(Position::Relative))
                                .p(P::Width(Size::Px(149)))
                                .p(P::PaddingLeft(Extent::Px(5)))
                                .child(root);
                        } else {
                            root = root.p(P::Position(Position::Relative));
                        }
                        cases.push(Control { family: "flex-static-root", name: format!("{axis:?} {direction:?} {align:?} {justify:?} forwarded {forwarded}"), root, job_root:true });
                    }
                }
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn pinned_flex_static_root() {
    browser_captures(FILE, &cases());
}
#[test]
fn flex_static_root_matches() {
    let cases = cases();
    let readings: Vec<_> = cases.iter().map(read).collect();
    let stored = captures_for(FILE);
    let ledger = ledger_for(&cases, &readings, &stored);
    assert_eq!(ledger.lines().count(), 2, "{ledger}");
}
