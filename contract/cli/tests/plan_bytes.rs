//! Inspection sites leave every accepted corpus plan byte unchanged.
use std::path::Path;

#[test]
fn corpus_plan_bytes_and_digest_do_not_move() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../corpus");
    let mut files: Vec<_> = std::fs::read_dir(&corpus)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "contract"))
        .collect();
    files.sort();
    let mut rows = String::new();
    for path in files {
        let Ok(plan) = contract::compile_path(&path) else {
            continue;
        };
        let bytes = plan.encode();
        let (mapped, _) = contract::compile_path_mapped(&path).unwrap();
        assert_eq!(bytes, mapped.encode(), "{}", path.display());
        for development in [false, true] {
            let (publication, _) =
                contract::compile_path_mapped_with_omissions(&path, development).unwrap();
            assert_eq!(bytes, publication.encode(), "{}", path.display());
        }
        rows.push_str(&format!(
            "{} {} {}\n",
            path.file_name().unwrap().to_str().unwrap(),
            bytes.len(),
            contract::plan_digest(&bytes)
        ));
    }
    assert_eq!(rows, include_str!("fixtures/plan-bytes.txt"));
}

#[test]
fn publication_keeps_each_surface_call_signature_beside_the_plan() {
    use contract_lower::SurfaceType::*;
    let entry =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/surface-signature.contract");
    let row = Record(vec![
        ("label".into(), String),
        ("title".into(), String),
        ("count".into(), Number),
    ]);
    let plain = contract::compile_path(&entry).unwrap().encode();
    for development in [false, true] {
        let (plan, map) =
            contract::compile_path_mapped_with_omissions(&entry, development).unwrap();
        assert_eq!(plain, plan.encode());
        assert_eq!(plan.surfaces.len(), 2);
        assert_eq!(
            map.surface_signature(exact_plan::SurfacesId(0)).unwrap(),
            [List(Box::new(row.clone())), Bool, Number]
        );
        assert_eq!(
            map.surface_signature(exact_plan::SurfacesId(1)).unwrap(),
            [row.clone(), String]
        );
    }
}

/// P9's seed for component-owned requests (LLP 1172.013 E9): the check above
/// pins each plan's bytes, so a lowering that added a row for a child would
/// fail it. Giving `slot.contract`'s child one owned resource moves its
/// pinned row; the unseeded file holds it.
#[test]
fn a_child_owned_row_moves_the_pinned_plan_bytes() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../corpus/slot.contract");
    let row = |source: &str| {
        let bytes = contract::compile(source).unwrap().encode();
        let digest = contract::plan_digest(&bytes);
        format!("slot.contract {} {digest}", bytes.len())
    };
    let pinned = include_str!("fixtures/plan-bytes.txt")
        .lines()
        .find(|l| l.starts_with("slot.contract "))
        .unwrap();
    let source = std::fs::read_to_string(&path).unwrap();
    assert_eq!(row(&source), pinned, "the unseeded child adds nothing");
    let seeded = source.replace(
        "  slot\n",
        "  slot\n  resource extra = more(title) as shape string\n",
    );
    assert_eq!(source.matches("  slot\n").count(), 1, "the seed's anchor");
    assert_ne!(row(&seeded), pinned, "an owned row must move the bytes");
}

/// Each corpus plan's pinned row, after `seed` changes the compiled plan.
fn corpus_rows(seed: &dyn Fn(&mut exact_plan::Plan)) -> String {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../corpus");
    let mut files: Vec<_> = (std::fs::read_dir(&corpus).unwrap())
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "contract"))
        .collect();
    files.sort();
    let mut rows = String::new();
    for path in files {
        let Ok(mut plan) = contract::compile_path(&path) else {
            continue;
        };
        seed(&mut plan);
        let bytes = plan.encode();
        let name = path.file_name().unwrap().to_str().unwrap();
        let digest = contract::plan_digest(&bytes);
        rows.push_str(&format!("{name} {} {digest}\n", bytes.len()));
    }
    rows
}

/// P9's seeds for the lowering (LLP 1191 S4b): what a lowering that reached
/// apps with no component-owned request would emit, every child state of a
/// use outside every region started with the root's, or a gate on a
/// resource that wrote none, moves the pinned bytes of those apps.
#[test]
fn a_lowering_that_reaches_untouched_apps_moves_the_pinned_plan_bytes() {
    let pinned = include_str!("fixtures/plan-bytes.txt");
    assert_eq!(corpus_rows(&|_| {}), pinned, "the unseeded corpus");
    let early = corpus_rows(&|plan| {
        for slot in &mut plan.slots {
            slot.late = false;
        }
    });
    let gated = corpus_rows(&|plan| {
        for r in &mut plan.resources {
            if r.gate.len == 0 && r.args.len > 0 {
                r.gate = exact_plan::ArgsRange {
                    start: r.args.start,
                    len: 1,
                };
            }
        }
    });
    for (seed, rows) in [("early", early), ("gated", gated)] {
        let moved: Vec<&str> = (rows.lines().zip(pinned.lines()))
            .filter(|(seeded, pinned)| seeded != pinned)
            .map(|(seeded, _)| seeded.split(' ').next().unwrap())
            .collect();
        assert!(!moved.is_empty(), "the {seed} seed must move a pinned row");
        eprintln!("{seed}: moves {moved:?}");
    }
}
