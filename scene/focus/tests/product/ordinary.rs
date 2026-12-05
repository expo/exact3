use exact_engine_api::host_seams::web_runtime::WebDom as Kernel;
use exact_scene::{Acknowledgement, Facts, Producer, Revision, Snapshot};

pub struct Publisher(Producer, Snapshot);

impl Publisher {
    pub fn new() -> Self {
        Self(Producer::new(7, 1).unwrap(), Snapshot::default())
    }

    pub fn next(&mut self, kernel: &Kernel) -> (Revision, Vec<u8>) {
        let revision = self.0.publish(kernel, &Facts::default()).unwrap().unwrap();
        self.1.apply(&revision).unwrap();
        (revision, vec![])
    }

    pub fn acknowledge(&mut self, ack: Acknowledgement) {
        self.0.acknowledge(&ack).unwrap();
    }
}
