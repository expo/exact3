use exact_store_conformance::named_answers;
use exact_store_memory::Directories;
use std::path::Path;

#[test]
fn reference_named_answers() {
    named_answers(&Directories::default(), Path::new("answers"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sqlite_named_answers() {
    let directory = tempfile::tempdir().unwrap();
    named_answers(&exact_store_sqlite::SqliteDirectory, directory.path());
}

mod next_writer {
    use super::*;
    use exact_store_conformance::next::*;

    #[test]
    fn memory_next_starts_at_one() {
        next_starts_at_one(&Directories::default(), Path::new("memory-next"));
    }

    #[test]
    fn memory_next_fences_lower_open() {
        next_fences_lower_open(&Directories::default(), Path::new("memory-next"), || ());
    }

    #[test]
    fn memory_next_is_exclusive() {
        next_is_exclusive(
            &Directories::default(),
            Path::new("memory-next"),
            || (),
            false,
        );
    }
}

#[test]
fn memory_next_follows_open_and_refuses_max() {
    use exact_store_api::Refusal;
    use exact_store_conformance::next::*;
    let directory = Directories::default();
    next_follows_ordinary_open(&directory, Path::new("epochs"));
    next_refuses_max(
        &directory,
        Path::new("maximum"),
        || (),
        Refusal::CannotRecover("the epoch cannot advance".into()),
    );
}

#[test]
fn seeded_memory_split_exposes_epoch_zero() {
    exact_store_conformance::next::split_creates_at_zero(
        &Directories::default(),
        Path::new("split"),
    );
}
