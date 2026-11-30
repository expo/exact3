use super::{NativeDirectory, PARTITION, SLOTS, UNIT};
use crate::Directory;
use exact_store_api::{StoreDirectory, StoreKind};
use exact_store_sqlite::SqliteDirectory;
use exact_store_web::native::{header_version, read_selector};
use std::{cell::RefCell, fs, rc::Rc};

#[path = "cut_image.rs"]
mod cut_image;

pub(super) fn has_native_evidence(image: &cut_image::Image, prefix: &str) -> bool {
    evidence(image, prefix).into_iter().any(|proved| proved)
}

fn evidence(image: &cut_image::Image, prefix: &str) -> [bool; 4] {
    let (mut published, mut staged, mut slots, mut log) = (false, false, false, false);
    for (name, bytes) in image {
        let Some(name) = name.strip_prefix(prefix) else {
            continue;
        };
        match name {
            "selector" => published = true,
            "selector.stage" => staged = read_selector(bytes).is_ok(),
            _ => {
                let Some((_, leaf)) = name.split_once('/') else {
                    continue;
                };
                if leaf == "0" {
                    slots |= bytes
                        .chunks(UNIT)
                        .take(SLOTS)
                        .any(|unit| matches!(header_version(unit), Some(2..=4)));
                } else {
                    log |= leaf.starts_with('l') && matches!(header_version(bytes), Some(2..=4));
                }
            }
        }
    }
    [published, staged, slots, log]
}

#[test]
fn native_creation_cuts_identify_only_proven_images() {
    let mut failures = Vec::new();
    for present in [false, true] {
        let root = cut_image::temp();
        let path = root.path().join("p");
        if present {
            fs::create_dir(&path).unwrap();
        }
        let host = NativeDirectory::new(PARTITION, Default::default());
        let cuts = Rc::new(RefCell::new(Vec::new()));
        let (at, seen) = (root.path().to_owned(), cuts.clone());
        *host.fault.borrow_mut() = Some(Box::new(move |op| {
            if op.changes() {
                let image = cut_image::snapshot(&at);
                let operation = match op {
                    exact_store_faults::NativeOp::Write(..) => "write",
                    exact_store_faults::NativeOp::Rename(..) => "rename",
                    exact_store_faults::NativeOp::Create(..) => "create",
                    exact_store_faults::NativeOp::Directory(..) => "directory sync",
                    exact_store_faults::NativeOp::Sync(..) => "file sync",
                    _ => "other",
                };
                seen.borrow_mut().push((operation, image));
            }
            None
        }));
        let handle = host.create(&path, 0, 1).unwrap();
        host.fault.borrow_mut().take();
        cuts.borrow_mut()
            .push(("returned", cut_image::snapshot(root.path())));
        host.close(handle).unwrap();

        let mut phases = [0; 2];
        let cuts = cuts.borrow();
        assert!(cuts.iter().any(|(_, image)| {
            image
                .get("p/selector.stage")
                .is_some_and(|b| read_selector(b).is_ok())
        }));
        let mut checked_images = std::collections::BTreeSet::new();
        for (at, image) in cuts.iter() {
            let prefix = if image.contains_key("p/") {
                "p/"
            } else {
                "p.stage/"
            };
            let proof = evidence(image, prefix);
            let checked = proof.into_iter().any(|proved| proved);
            phases[usize::from(checked)] += 1;
            // Cuts with the same names and checked markers get the same admission probe.
            if !checked_images.insert((image.keys().collect::<Vec<_>>(), proof)) {
                continue;
            }
            let expected = checked.then_some(StoreKind::NativeFileDirectory);
            for (kind, answer) in [
                (
                    "numbered",
                    cut_image::check_next(image, &Directory::default(), "p", expected),
                ),
                (
                    "SQLite",
                    cut_image::check_next(image, &SqliteDirectory, "p", expected),
                ),
            ] {
                if let Err(error) = answer {
                    failures.push(format!("present {present}, {at}, {kind}: {error}"));
                }
            }
        }
        println!("native creation, initially present {present}: {} unmarked, {} identified, {} distinct evidence cases", phases[0], phases[1], checked_images.len());
        assert!(phases.iter().all(|count| *count > 0));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
