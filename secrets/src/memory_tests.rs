use super::*;
use std::borrow::Borrow;
use std::cmp::Ordering;
use std::sync::{
    atomic::{AtomicUsize, Ordering::Relaxed},
    Arc,
};

pub(super) struct RecordName {
    name: String,
    comparisons: Option<Arc<AtomicUsize>>,
}

impl From<&str> for RecordName {
    fn from(name: &str) -> Self {
        Self {
            name: name.into(),
            comparisons: None,
        }
    }
}

impl RecordName {
    pub(super) fn as_str(&self) -> &str {
        if let Some(comparisons) = &self.comparisons {
            comparisons.fetch_add(1, Relaxed);
        }
        &self.name
    }
}

impl Borrow<str> for RecordName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq for RecordName {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for RecordName {}

impl PartialOrd for RecordName {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for RecordName {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(&other.name)
    }
}

fn populate(records: &Records, retained: usize) -> Arc<AtomicUsize> {
    let comparisons = Arc::new(AtomicUsize::new(0));
    let mut records = records.lock().unwrap();
    for index in 0..retained {
        records.insert(
            RecordName {
                name: format!("asset.{index:03}"),
                comparisons: Some(Arc::clone(&comparisons)),
            },
            format!("value-{index}"),
        );
    }
    comparisons.store(0, Relaxed);
    comparisons
}

// A B-tree of up to 512 records has at most four levels of up to 11 keys each.
fn bound(comparisons: &AtomicUsize, read: impl FnOnce()) -> Result<(), usize> {
    let start = Instant::now();
    read();
    let work = comparisons.swap(0, Relaxed);
    println!("{work} key comparisons in {:?}", start.elapsed());
    if work > 44 {
        Err(work)
    } else {
        Ok(())
    }
}

#[test]
fn memory_record_lookup_follows_the_index() {
    let mut violations = Vec::new();
    for retained in [64, 512] {
        let store = OAuthMemoryStore::new();
        let ordinary = populate(&store.backend.values, retained);
        let credentials = populate(&store.credentials, retained);
        let lease = store.lease().unwrap();
        let last = retained - 1;
        let key = format!("asset.{last:03}");
        let value = format!("value-{last}");
        for (name, value) in [("auth.session", None), (key.as_str(), Some(value.as_str()))] {
            println!("{retained} retained records, query {name}");
            let ordinary = bound(&ordinary, || {
                assert_eq!(store.read_typed(name).unwrap().as_deref(), value);
            });
            let credentials = bound(&credentials, || {
                assert_eq!(lease.read_credential(name).unwrap().as_deref(), value);
            });
            if ordinary.is_err() || credentials.is_err() {
                violations.push((retained, name.to_owned(), ordinary, credentials));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "lookup work exceeded the bound {violations:?}"
    );
}

#[test]
fn seeded_ordered_linear_memory_record_lookup_exceeds_the_bound() {
    for retained in [64, 512] {
        let store = OAuthMemoryStore::new();
        let comparisons = populate(&store.credentials, retained);
        assert_eq!(
            bound(&comparisons, || {
                let records = store.credentials.lock().unwrap();
                let mut found = None;
                for (key, value) in records.iter() {
                    let key = key.as_str();
                    if key >= "auth.session" {
                        found = (key == "auth.session").then_some(value);
                        break;
                    }
                }
                assert_eq!(found, None);
            }),
            Err(retained)
        );
    }
}

#[test]
fn seeded_memory_write_predicate_can_read_the_leased_record() {
    let (result, completed) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let store = OAuthMemoryStore::new();
        let lease = store.lease().unwrap();
        lease
            .write_credential("auth.session", Some("previous"))
            .unwrap();
        let permit =
            &mut || lease.read_credential("auth.session").unwrap().as_deref() == Some("previous");
        assert!(lease
            .write_credential_if("auth.session", Some("next"), permit)
            .unwrap());
        assert!(!lease
            .write_credential_if("auth.session", None, permit)
            .unwrap());
        result
            .send(lease.read_credential("auth.session").unwrap())
            .unwrap();
    });
    assert_eq!(
        completed
            .recv_timeout(Duration::from_secs(2))
            .expect("predicate blocked reading its leased record")
            .as_deref(),
        Some("next")
    );
    worker.join().unwrap();
}

#[test]
fn seeded_lock_during_predicate_refuses_memory_write() {
    let store = OAuthMemoryStore::new();
    let lease = store.lease().unwrap();
    assert!(matches!(
        lease.write_credential_if("session", Some("login"), &mut || {
            store.set_locked(true);
            true
        }),
        Err(SecretError::UnavailableBeforeFirstUnlock(_))
    ));
    store.set_locked(false);
    assert_eq!(lease.read_credential("session").unwrap(), None);
}

#[test]
fn a_memory_flight_is_held_once_apart_from_the_lease_until_it_drops() {
    let store = OAuthMemoryStore::new();
    let flight = store.try_flight("auth.flight.a").unwrap();
    assert_eq!(
        store.try_flight("auth.flight.a").err(),
        Some(SecretError::Busy)
    );
    // Another flight, and the lease, are free while it is held, and it while the lease is.
    let other = store.try_flight("auth.flight.b").unwrap();
    let lease = store.try_lease().unwrap();
    drop(flight);
    let again = store.try_flight("auth.flight.a").unwrap();
    drop((lease, other, again));
    assert!(store.try_flight("auth.flight.b").is_ok());
}
