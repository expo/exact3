use super::*;
use exact_store_faults::{NativeCut, NativeOp};
use exact_store_file_host::NativeDirectory;
use std::{fs, os::unix::fs::MetadataExt};

fn capture(path: &Path, medium: &mut NativeCut) {
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        let name = entry.path();
        if entry.file_type().unwrap().is_dir() {
            medium.folder(name.clone());
            capture(&name, medium);
        } else {
            medium.existing(
                name.clone(),
                entry.metadata().unwrap().ino(),
                fs::read(name).unwrap(),
            );
        }
    }
}

fn cuts(seed: Seed, prior_page: bool, omit_last_sync: bool) -> Result<(), String> {
    let collection = collection(KEY_ORDER);
    let id = collection.id;
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[id],
        }],
        collections: &[collection],
    };
    let (_temp, path) = directory();
    let mut native = NativeDirectory::new(1, Default::default());
    native.record_file_operations();
    let native = Rc::new(native);
    let dir = Observed(native.clone(), seed);
    let mut writer = launch(&dir, &path, &schema);
    let mut expected = Vec::new();
    if prior_page {
        expected = rows(0..2, false);
        writer
            .post_page(request(None, 1, false, expected.clone()))
            .unwrap();
    }
    let before = stored(&writer);
    let mut medium = NativeCut::default();
    capture(&path, &mut medium);
    native.take_file_operations();
    let input = request(
        prior_page.then_some(1),
        if prior_page { 2 } else { 1 },
        true,
        rows(2..7, false),
    );
    let ack = writer.post_page(input.clone()).unwrap();
    let mut ops: Vec<_> = native
        .take_file_operations()
        .into_iter()
        .filter(NativeOp::changes)
        .collect();
    assert!(
        ops.iter().any(|op| matches!(op, NativeOp::Write(..))),
        "the commit reached the files"
    );
    assert!(
        ops.iter().any(|op| matches!(op, NativeOp::Sync(..))),
        "the commit synced"
    );
    if omit_last_sync {
        let last_sync = ops
            .iter()
            .rposition(|op| matches!(op, NativeOp::Sync(..)))
            .unwrap();
        ops.remove(last_sync);
    }
    let after = stored(&writer);
    let epoch = writer.epoch;
    drop(writer);
    let mut failures = std::collections::BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut count = [0; 2];
    let mut inside = 0;
    let mut final_images = 0;
    for (cut, op) in std::iter::once(None)
        .chain(ops.iter().map(Some))
        .enumerate()
    {
        if let Some(op) = op {
            medium.step(op);
        }
        medium.images(&path, |image| {
            inside += usize::from(cut != 0 && cut < ops.len());
            let final_cut = cut == ops.len();
            final_images += usize::from(final_cut);
            if !final_cut {
                use std::hash::{DefaultHasher, Hash, Hasher};
                let mut hasher = DefaultHasher::new();
                image.hash(&mut hasher);
                if !seen.insert(hasher.finish()) {
                    return;
                }
            }
            let cut_root = tempfile::tempdir().unwrap();
            for (name, bytes) in image {
                let name = cut_root.path().join(name);
                if name.is_dir() {
                    continue;
                }
                fs::create_dir_all(name.parent().unwrap()).unwrap();
                // Directory entries in the cut model carry a trailing slash.
                if name.as_os_str().as_encoded_bytes().ends_with(b"/") {
                    fs::create_dir_all(name).unwrap();
                } else {
                    fs::write(name, bytes).unwrap();
                }
            }
            let real = NativeDirectory::new(1, Default::default());
            let handle = real.open(cut_root.path(), epoch).unwrap();
            let found = records(&handle);
            if final_cut && found != after {
                failures
                    .entry("lost an acknowledged strict page")
                    .or_insert(cut);
            }
            if found != before && found != after {
                let all_metadata_landed = [head_key(SOURCE), layout_key(id), state_key(SOURCE)]
                    .iter()
                    .all(|key| {
                        found.iter().find(|(k, _)| k == key) == after.iter().find(|(k, _)| k == key)
                    });
                if all_metadata_landed
                    && found.iter().filter(|(k, _)| family(k) == Some(1)).count() == expected.len()
                {
                    failures
                        .entry("exposed the checkpoint without the page rows")
                        .or_insert(cut);
                } else {
                    failures.entry("exposed a partial page").or_insert(cut);
                }
                return;
            }
            drop(handle);
            let accepted = found == after;
            count[usize::from(accepted)] += 1;
            let mut reopened = launch(
                &Observed(Rc::new(real), Seed::None),
                cut_root.path(),
                &schema,
            );
            let open = reopened.read(0).unwrap().head;
            let mut visible_rows = expected.clone();
            if accepted {
                assert_eq!(open, ack.head);
                visible_rows.extend(rows(2..7, false));
                assert_eq!(reopened.post_page(input.clone()), Ok(ack.clone()));
            } else {
                assert_eq!(open.seq, u64::from(prior_page));
            }
            assert_eq!(visible(&mut reopened), visible_rows);
        });
    }
    assert!(
        inside > 0 && final_images > 0 && count.into_iter().all(|n| n > 0),
        "{inside} cuts inside commit; {count:?}"
    );
    eprintln!(
        "page {}: {inside} images inside the commit, {final_images} final images; absent {}, landed {}",
        input.page, count[0], count[1]
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures
            .into_iter()
            .map(|(why, cut)| format!("cut {cut} {why}"))
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

#[test]
fn page_commit_recovers_rows_checkpoint_and_source_state_at_every_native_cut() {
    cuts(Seed::None, false, false).unwrap();
    cuts(Seed::None, true, false).unwrap();
}

#[test]
fn a_separately_committed_checkpoint_is_refused_at_a_native_cut() {
    let failure = cuts(Seed::SplitCommit, false, false).unwrap_err();
    assert!(
        failure.contains("exposed the checkpoint without the page rows"),
        "{failure}"
    );
    eprintln!("{failure}");
}

#[test]
fn losing_the_final_sync_refuses_an_acknowledged_page() {
    let failure = cuts(Seed::None, true, true).unwrap_err();
    assert!(
        failure.contains("lost an acknowledged strict page"),
        "{failure}"
    );
    eprintln!("{failure}");
}
