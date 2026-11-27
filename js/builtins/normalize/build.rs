#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;

struct Mapping {
    compatibility: bool,
    composition: bool,
    points: Vec<u32>,
}

fn number(point: &str) -> u32 {
    u32::from_str_radix(point, 16).unwrap()
}

fn expand(
    point: u32,
    compat: bool,
    data: &BTreeMap<u32, Mapping>,
    output: &mut Vec<u32>,
    depth: u8,
) {
    assert!(depth < 16, "cyclic decomposition");
    match data.get(&point) {
        Some(mapping) if compat || !mapping.compatibility => {
            for &member in &mapping.points {
                expand(member, compat, data, output, depth + 1);
            }
        }
        _ => output.push(point),
    }
}

fn add(points: Vec<u32>, pool: &mut Vec<u32>, known: &mut BTreeMap<Vec<u32>, u32>) -> u32 {
    if let Some(&word) = known.get(&points) {
        return word;
    }
    assert!(pool.len() < 1 << 24 && points.len() < 256);
    let word = (pool.len() as u32) << 8 | points.len() as u32;
    pool.extend_from_slice(&points);
    known.insert(points, word);
    word
}

fn main() {
    let source = "data/normalization.txt";
    println!("cargo:rerun-if-changed={source}");
    let mut classes = Vec::new();
    let mut mappings = BTreeMap::new();
    for line in std::fs::read_to_string(source).unwrap().lines() {
        if line.starts_with('#') {
            continue;
        }
        let fields = line.split(';').collect::<Vec<_>>();
        assert_eq!(fields.len(), 4);
        let point = number(fields[0]);
        let class: u8 = fields[1].parse().unwrap();
        if class != 0 {
            classes.push((point, class));
        }
        let mode = fields[2];
        assert!(matches!(mode, "C" | "K" | "X"));
        let points: Vec<_> = fields[3].split_ascii_whitespace().map(number).collect();
        if !points.is_empty() {
            let mapping = Mapping {
                compatibility: mode == "K",
                composition: mode == "C",
                points,
            };
            assert!(mappings.insert(point, mapping).is_none());
        }
    }
    let mut pairs = BTreeMap::new();
    let (mut index, mut pool, mut known) = (Vec::new(), Vec::new(), BTreeMap::new());
    for (&point, mapping) in &mappings {
        if mapping.composition {
            let &[first, second] = mapping.points.as_slice() else {
                panic!("a composable mapping must have two scalars");
            };
            assert!(pairs
                .insert((u64::from(first) << 21) | u64::from(second), point)
                .is_none());
        }
        let mut canonical = Vec::new();
        if !mapping.compatibility {
            expand(point, false, &mappings, &mut canonical, 0);
        }
        let mut compatibility = Vec::new();
        expand(point, true, &mappings, &mut compatibility, 0);
        index.push((
            point,
            add(canonical, &mut pool, &mut known),
            add(compatibility, &mut pool, &mut known),
        ));
    }
    assert!(classes.is_sorted() && classes.len().max(index.len()).max(pairs.len()) < (1 << 15));
    let directory = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let mut output = String::new();
    let pairs = pairs.into_iter().collect::<Vec<_>>();
    writeln!(output, "const COMPOSITION: &[(u64,u32)] = &{pairs:?};").unwrap();
    writeln!(
        output,
        "const DECOMPOSITION: &[(u32,u32,u32)] = &{index:?};"
    )
    .unwrap();
    writeln!(output, "const MAPPING: &[u32] = &{pool:?};").unwrap();
    writeln!(output, "const CLASSES: &[(u32,u8)] = &{classes:?};").unwrap();
    std::fs::write(directory.join("normalization.rs"), output).unwrap();
}
