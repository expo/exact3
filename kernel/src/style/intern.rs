pub use exact_style_api::css::intern::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::Hasher;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::LazyLock;

    static COMPARISONS: AtomicUsize = AtomicUsize::new(0);
    #[derive(Clone, Eq)]
    struct Counted(u32);
    impl PartialEq for Counted {
        fn eq(&self, other: &Self) -> bool {
            COMPARISONS.fetch_add(1, Ordering::Relaxed);
            self.0 == other.0
        }
    }
    impl Hash for Counted {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.0.hash(state);
        }
    }

    #[test]
    fn interning_uses_hash_indexes_and_releases_both_keys() {
        static TABLE: LazyLock<Mutex<Table<Counted, ()>>> =
            LazyLock::new(|| Mutex::new(Table::new()));
        let mut values = Vec::new();
        for n in 0..4096 {
            values.push(Table::intern(&TABLE, Counted(n), ()));
        }
        for n in [4095, 0, 2000] {
            COMPARISONS.store(0, Ordering::Relaxed);
            let found = Table::intern(&TABLE, Counted(n), ());
            assert_eq!(found.id, values[n as usize].id);
            assert!(COMPARISONS.load(Ordering::Relaxed) < 64);
        }
        drop(values);
        let table = TABLE.lock().unwrap();
        assert!(table.keys.is_empty());
        assert!(table.ids.is_empty());
    }

    #[test]
    fn concurrent_last_drops_do_not_remove_a_new_owner_of_the_same_key() {
        static TABLE: LazyLock<Mutex<Table<u32, ()>>> = LazyLock::new(|| Mutex::new(Table::new()));
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..2000 {
                        let value = Table::intern(&TABLE, 1, ());
                        let copy = Table::intern(&TABLE, 1, ());
                        assert!(Arc::ptr_eq(&value, &copy));
                        assert!(TABLE.lock().unwrap().get(value.id).is_some());
                    }
                });
            }
        });
        assert!(TABLE.lock().unwrap().keys.is_empty());
        assert!(TABLE.lock().unwrap().ids.is_empty());
    }
}
