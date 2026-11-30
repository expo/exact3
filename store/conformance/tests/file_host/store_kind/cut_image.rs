use exact_store_api::{Refusal, StoreDirectory, StoreKind};
use exact_store_conformance::next::files;
use std::{collections::BTreeMap, fs, path::Path};

pub type Image = BTreeMap<String, Vec<u8>>;

pub fn temp() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

pub fn snapshot(root: &Path) -> Image {
    files(root)
        .into_iter()
        .map(|(path, bytes)| {
            let name = path.strip_prefix(root).unwrap().to_str().unwrap();
            match bytes {
                Some(bytes) => (name.to_owned(), bytes),
                None => (format!("{name}/"), Vec::new()),
            }
        })
        .collect()
}

pub fn copy(image: &Image) -> tempfile::TempDir {
    let root = temp();
    for (name, bytes) in image {
        let path = root.path().join(name);
        if name.ends_with('/') {
            fs::create_dir_all(path).unwrap();
        } else {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
    }
    root
}

pub fn check_next(
    image: &Image,
    other: &impl StoreDirectory,
    candidate: &str,
    expected: Option<StoreKind>,
) -> Result<(), String> {
    let root = copy(image);
    let path = root.path().join(candidate);
    let result = other.open_next(&path).map(|(handle, epoch)| {
        other.close(handle).unwrap();
        epoch
    });
    let wanted = expected.map_or(Ok(1), |found| Err(Refusal::DifferentStoreKind { found }));
    let changed = expected.is_some() && &snapshot(root.path()) != image;
    if result != wanted || changed {
        return Err(format!(
            "wanted {wanted:?}, got {result:?}, image changed {changed}"
        ));
    }
    Ok(())
}
