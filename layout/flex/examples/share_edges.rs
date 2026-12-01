//! The flex share on containers at the edges of the pinned browser's
//! arithmetic: the first two of the drawn edge family and every eighth,
//! each item's main size as the browser measured it
//! (`layout/corpus/README.md`). The program lays each container out through
//! the product's factory and through the general path and ends abnormally
//! on a difference, so one source reads the table on every target the
//! solver is built for.
#![forbid(unsafe_code)]

#[allow(dead_code)]
#[path = "../tests/support/mod.rs"]
mod support;
use exact_layout::*;
use exact_layout_flex::{flex_factory, general_flex_factory};

/// A line is the direction and main size, then for each item its basis,
/// main-start padding, grow and shrink factors as single-precision bits,
/// minimum, maximum and measured main size. Lengths are border-box and in
/// sixty-fourths of a pixel; a zero minimum or maximum is not declared.
pub const TABLE: &str = include_str!("../tests/share-edges.tsv");

fn length(units: i32) -> LengthValue {
    LengthValue::Px(units as f32 / 64.)
}

/// How many containers of `table` have an item whose main size, through
/// either path, is not the measured one.
pub fn differing(table: &str) -> usize {
    let differs = |line: &&str| {
        let mut fields = line.split('\t');
        let (dir, main) = fields.next().unwrap().split_once(' ').unwrap();
        let dir: usize = dir.parse().unwrap();
        let a = dir / 2;
        let mut parent = BoxStyle {
            display: Display::Flex,
            flex_direction: [
                FlexDirection::Row,
                FlexDirection::RowReverse,
                FlexDirection::Column,
                FlexDirection::ColumnReverse,
            ][dir],
            ..Default::default()
        };
        parent.size[a] = length(main.parse().unwrap());
        parent.size[1 - a] = length(512);
        let mut measured = vec![];
        let items: Vec<_> = fields
            .map(|field| {
                let v: Vec<_> = field.split(' ').collect();
                let n = |i: usize| v[i].parse::<i32>().unwrap();
                let bits = |i: usize| f32::from_bits(u32::from_str_radix(v[i], 16).unwrap());
                let mut item = BoxStyle {
                    display: Display::Flex,
                    box_sizing: BoxSizing::BorderBox,
                    flex_basis: length(n(0)),
                    flex_grow: bits(2),
                    flex_shrink: bits(3),
                    ..Default::default()
                };
                item.padding[if a == 0 { 3 } else { 0 }] = length(n(1));
                if n(4) != 0 {
                    item.min_size[a] = length(n(4));
                }
                if n(5) != 0 {
                    item.max_size[a] = length(n(5));
                }
                measured.push(n(6));
                item
            })
            .collect();
        [flex_factory, general_flex_factory]
            .into_iter()
            .any(|factory: SolverFactory| {
                let (tree, root) = support::flat(parent.clone(), &items);
                let (t, _) = support::run(tree, root, ConstraintSpace::default(), factory, 1);
                let sizes: Vec<_> = t.fragments[t.root.0 as usize]
                    .children
                    .iter()
                    .map(|c| {
                        let size = t.fragments[c.fragment.0 as usize].size;
                        [size.width, size.height][a].raw()
                    })
                    .collect();
                sizes != measured
            })
    };
    table.lines().filter(differs).count()
}

/// The table's first container with its last measured size one unit larger.
pub fn moved() -> String {
    let (rest, size) = TABLE.lines().next().unwrap().rsplit_once(' ').unwrap();
    format!("{rest} {}", size.parse::<i32>().unwrap() + 1)
}

fn main() {
    assert_eq!(differing(TABLE), 0);
    assert_eq!(differing(&moved()), 1);
}
