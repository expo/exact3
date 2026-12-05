//! The stored geometry includes an outer block; compare its flex child and all items.
use super::*;
use exact_layout_flex::flex_factory;

fn style(row: &str, writing: Writing) -> BoxStyle {
    let mut s = BoxStyle {
        display: Display::Flex,
        writing,
        ..Default::default()
    };
    for decl in row.split(';') {
        let (key, v) = decl.split_once(':').unwrap();
        let length = || {
            if v == "auto" {
                LengthValue::Auto
            } else {
                LengthValue::Px(v.strip_suffix("px").unwrap().parse().unwrap())
            }
        };
        match (key, v) {
            ("width", _) => s.size[0] = length(),
            ("height", _) => s.size[1] = length(),
            ("flex-direction", _) => {
                s.flex_direction = match v {
                    "row" => FlexDirection::Row,
                    "row-reverse" => FlexDirection::RowReverse,
                    "column" => FlexDirection::Column,
                    "column-reverse" => FlexDirection::ColumnReverse,
                    _ => panic!("{v}"),
                }
            }
            ("flex-wrap", "wrap") => s.flex_wrap = FlexWrap::Wrap,
            ("flex-wrap", "wrap-reverse") => s.flex_wrap = FlexWrap::WrapReverse,
            ("direction", "rtl") => s.writing.direction = Direction::Rtl,
            ("direction", "ltr") | ("display", "flex") => (),
            ("align-content", _) => {
                s.align_content = match v {
                    "center" => AlignContent::Center,
                    "stretch" => AlignContent::Stretch,
                    "flex-end" => AlignContent::FlexEnd,
                    "flex-start" => AlignContent::FlexStart,
                    "space-between" => AlignContent::SpaceBetween,
                    "space-around" => AlignContent::SpaceAround,
                    "space-evenly" => AlignContent::SpaceEvenly,
                    _ => panic!("{v}"),
                }
            }
            ("justify-content", _) => {
                s.justify_content = match v {
                    "flex-start" => JustifyContent::FlexStart,
                    "space-between" => JustifyContent::SpaceBetween,
                    "space-around" => JustifyContent::SpaceAround,
                    "space-evenly" => JustifyContent::SpaceEvenly,
                    _ => panic!("{v}"),
                }
            }
            ("flex-shrink", "0") => s.flex_shrink = 0.,
            ("align-items", "center") => s.align_items = AlignItems::Center,
            ("align-self", "flex-end") => s.align_self = AlignSelf::FlexEnd,
            ("margin-top", _) => s.margin[0] = length(),
            ("margin-right", _) => s.margin[1] = length(),
            ("margin-bottom", _) => s.margin[2] = length(),
            ("margin-left", _) => s.margin[3] = length(),
            _ => panic!("unconverted {decl}"),
        }
    }
    s
}

#[test]
fn captured_wrap_and_margin_rectangles() {
    let mut checked = 0;
    let mut errors = Vec::new();
    for fixture in [
        include_str!("../../../parity/tests/fixtures/kernel_it/fixtures/browser_flex_wrap_reverse.tsv"),
        include_str!("../../../parity/tests/fixtures/kernel_it/fixtures/browser_flex_auto_margins.tsv"),
    ] {
        for (row, line) in fixture.lines().enumerate() {
            let fields: Vec<_> = line.split('\t').collect();
            let mut css = fields[2].split(" & ").map(|s| s.split('>').nth(2).unwrap());
            let root_style = css.next().unwrap();
            if !root_style.starts_with("display:flex;") {
                continue;
            }
            let parent = style(root_style, Writing::default());
            let items = css.map(|s| style(s, parent.writing)).collect::<Vec<_>>();
            let (t, root) = flat(parent, &items);
            let result = run(t, root, ConstraintSpace::default(), flex_factory, 128).0;
            let root = &result.fragments[result.root.0 as usize];
            let boxes = std::iter::once((LayoutPoint::default(), root.size)).chain(
                root.children.iter().map(|child| {
                    (
                        child.offset,
                        result.fragments[child.fragment.0 as usize].size,
                    )
                }),
            );
            let expected = fields[3].split_whitespace().skip(1).map(|r| {
                r.split_once('=')
                    .unwrap()
                    .1
                    .split(',')
                    .map(|v| px(v.parse().unwrap()))
                    .collect::<Vec<_>>()
            });
            let actual: Vec<_> = boxes
                .map(|(p, s)| [p.x, p.y, s.width, s.height].to_vec())
                .collect();
            let expected: Vec<_> = expected.collect();
            if actual != expected {
                errors.push((row + 1, actual, expected));
            }
            checked += 1;
        }
    }
    assert!(checked >= 100);
    assert!(
        errors.is_empty(),
        "{} mismatches, first {:?}",
        errors.len(),
        errors.first()
    );
}
