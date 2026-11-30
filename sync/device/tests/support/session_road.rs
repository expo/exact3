#[path = "../../../search/tests/session/session_road.rs"]
pub(super) mod road_driver;
#[path = "../../../search/tests/session/session_changed.rs"]
mod session_changed;

use std::{cell::Cell, rc::Rc, time::Instant};

use exact_store_memory::{Directories, Memory};
use exact_sync_api::Port;
use exact_sync_device::DevicePort;
use exact_sync_search::store::Contents;

use crate::support::{memory_collection, Device, BINDING};
use road_driver::{road, road_masks, RoadStore, LIMITS, ROAD_END};

#[derive(Default)]
struct InstallationStore {
    dirs: Rc<Directories>,
    epoch: Cell<u64>,
}

impl RoadStore for InstallationStore {
    type Port = Device<Memory>;

    fn port(&self) -> Self::Port {
        let epoch = self.epoch.get() + 1;
        self.epoch.set(epoch);
        DevicePort::new(memory_collection(&self.dirs, epoch), BINDING, LIMITS)
    }

    fn contents(&self) -> Contents {
        let collection = memory_collection(&self.dirs, self.epoch.get());
        let mut device = DevicePort::new(collection, BINDING, LIMITS);
        let (stored, _) = device.load().unwrap();
        let device_only = device
            .into_inner()
            .drafts(&[b"draft".to_vec(), b"refused-text".to_vec()].into());
        Contents {
            stored,
            device_only,
        }
    }
}

fn run(mask: u16, stop: Option<usize>) {
    road(
        [InstallationStore::default(), InstallationStore::default()],
        mask,
        stop,
    );
}

#[test]
fn device_ports_converge_for_every_road_interleaving() {
    let mut interleavings = 0;
    for mask in road_masks() {
        run(mask, None);
        interleavings += 1;
    }
    assert_eq!(interleavings, 462);
    println!("{interleavings} device road interleavings without a stop");
}

#[test]
#[ignore = "hourly release enumeration"]
fn hourly_session_device_road_process_stops() {
    let started = Instant::now();
    let mut stopped_runs = 0;
    for mask in road_masks() {
        for boundary in 0..=ROAD_END {
            run(mask, Some(boundary));
            stopped_runs += 1;
        }
    }
    assert_eq!(stopped_runs, 9_240);
    println!(
        "{stopped_runs} device road runs with a process stop, {:.3} seconds",
        started.elapsed().as_secs_f64()
    );
}

mod changed_checks {
    use super::{session_changed, Contents, Device, Directories, Memory, RoadStore, BINDING};
    use crate::{
        faults::FaultStore,
        support::{memory, open_memory, CollectionOn},
    };
    use exact_sync_api::Port;
    use exact_sync_device::DevicePort;
    use exact_sync_search::store::Fate;
    use std::{cell::Cell, rc::Rc};

    #[derive(Default)]
    struct MemoryStore {
        dirs: Rc<Directories>,
        fate: Rc<Cell<Fate>>,
    }

    impl RoadStore for MemoryStore {
        type Port = Device<FaultStore<Memory>>;

        fn port(&self) -> Self::Port {
            let store = FaultStore {
                store: memory(&self.dirs, 1),
                fate: Rc::clone(&self.fate),
            };
            let dirs = Rc::clone(&self.dirs);
            let fate = Rc::clone(&self.fate);
            let collection = CollectionOn::new(store).with_opener(move || {
                Ok(FaultStore {
                    store: open_memory(&dirs, 1)?,
                    fate: Rc::clone(&fate),
                })
            });
            DevicePort::new(collection, BINDING, session_changed::CHECK_LIMITS)
        }

        fn contents(&self) -> Contents {
            let mut port = self.port();
            let (stored, _) = port.load().unwrap();
            let keys = std::iter::once(b"draft".to_vec())
                .chain((1..=5).map(|value| vec![value]))
                .collect();
            let device_only = port.into_inner().drafts(&keys);
            Contents {
                stored,
                device_only,
            }
        }
    }

    impl session_changed::ChangedStore for MemoryStore {
        fn lose_next(&self, fate: Fate) {
            self.fate.set(fate);
        }
    }

    session_changed::changed_session_checks!(MemoryStore);
}
