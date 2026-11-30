use super::{during, Call, Directory};
use crate::NativeDirectory;
use exact_store_api::{StoreDirectory, StoreKind};
use exact_store_sqlite::SqliteDirectory;
use exact_store_web::native::header_version;
use std::{cell::RefCell, rc::Rc};

#[path = "cut_image.rs"]
mod cut_image;

#[test]
fn numbered_creation_cuts_identify_the_first_checked_header() {
    let root = cut_image::temp();
    let path = root.path().join("p");
    let cuts = Rc::new(RefCell::new(vec![(None, cut_image::snapshot(root.path()))]));
    let (at, seen) = (root.path().to_owned(), cuts.clone());
    let numbered = Directory::default();
    let (handle, epoch) = during(
        Box::new(move |call| {
            seen.borrow_mut()
                .push((Some(call), cut_image::snapshot(&at)))
        }),
        || numbered.open_next(&path),
    )
    .unwrap();
    assert_eq!(epoch, 1);
    numbered.close(handle).unwrap();

    let mut failures = Vec::new();
    let mut phases = [0; 2];
    let cuts = cuts.borrow();
    let mut checked_images = std::collections::BTreeSet::new();
    for (call, image) in cuts.iter() {
        let checked = ["p/0", "p/1"].iter().any(|name| {
            image
                .get(*name)
                .is_some_and(|bytes| header_version(bytes) == Some(1))
        });
        phases[usize::from(checked)] += 1;
        if !checked_images.insert(image) {
            continue;
        }
        let expected = checked.then_some(StoreKind::NumberedFiles);
        for (kind, answer) in [
            (
                "native",
                cut_image::check_next(
                    image,
                    &NativeDirectory::new(7, Default::default()),
                    "p",
                    expected,
                ),
            ),
            (
                "SQLite",
                cut_image::check_next(image, &SqliteDirectory, "p", expected),
            ),
        ] {
            if let Err(error) = answer {
                failures.push(format!("before {call:?}, {kind}: {error}"));
            }
        }
    }
    println!(
        "numbered cuts {} unmarked, {} identified, {} distinct images",
        phases[0],
        phases[1],
        checked_images.len()
    );
    assert!(phases.iter().all(|count| *count > 0));
    assert!(cuts.iter().any(|(op, _)| *op == Some(Call::DirectorySync)));
    assert!(failures.is_empty(), "{}", failures.join("\\n"));
}
