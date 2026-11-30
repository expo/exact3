use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use exact_collection::Engine;
use exact_collection_api::{
    store_refusal, ApplyReply, Batch, Delta, Demand, Descriptor, DescriptorError, Receipt,
    RecordEdit, Refusal, Resume, SourceId,
};
use exact_store_api::{Epoch, Refusal as StoreRefusal, StoreDirectory};
use exact_sync_api::{Batch as SyncBatch, Commit, Handle as WriteHandle, Port, Stored};
use exact_sync_device::{CollectionPort, DevicePort, Error};

use crate::{handle::Handle, Partition};

pub(crate) struct Grant<'a, D: StoreDirectory>(Arc<Mutex<Lease<'a, D>>>);

struct Lease<'a, D: StoreDirectory> {
    directory: D,
    path: PathBuf,
    epoch: Epoch,
    catalog: &'a Descriptor<'a>,
    source: SourceId,
    id: u64,
    engine: Option<Engine<'a, Handle<D::Handle>>>,
    retired: bool,
    unknown_write: Option<WriteHandle>,
}

impl<'a, D: StoreDirectory> Grant<'a, D> {
    pub(crate) fn new(
        directory: D,
        path: &Path,
        epoch: Epoch,
        partition: Partition<'a>,
        engine: Engine<'a, Handle<D::Handle>>,
    ) -> Self {
        Self(Arc::new(Mutex::new(Lease {
            directory,
            path: path.to_owned(),
            epoch,
            catalog: partition.catalog,
            source: partition.binding.source,
            id: 1,
            engine: Some(engine),
            retired: false,
            unknown_write: None,
        })))
    }

    pub(crate) fn port(&self, partition: Partition<'a>) -> SessionPort<'a, D> {
        SessionPort {
            device: DevicePort::new(
                Self(Arc::clone(&self.0)),
                partition.binding,
                partition.limits,
            ),
            grant: Self(Arc::clone(&self.0)),
        }
    }

    pub(crate) fn take_unknown_write(&self) -> Option<WriteHandle> {
        self.lease().unknown_write.take()
    }

    pub(crate) fn owed(&self) -> bool {
        self.lease()
            .engine
            .as_ref()
            .is_some_and(Engine::maintenance_owed)
    }

    pub(crate) fn tending(&self) -> Option<StoreRefusal> {
        self.lease()
            .engine
            .as_ref()
            .and_then(|engine| engine.store().tending())
    }

    fn lease(&self) -> MutexGuard<'_, Lease<'a, D>> {
        self.0.lock().expect("the writer's grant is poisoned")
    }

    pub(crate) fn retired(&self) -> bool {
        self.lease().retired
    }

    pub(crate) fn maintain(&self) -> Result<bool, Refusal> {
        let mut lease = self.lease();
        if lease.engine.is_none() {
            return Ok(false);
        }
        lease.with_engine(|engine, _, _| engine.maintain())
    }
}

pub(crate) fn fences(error: &Refusal) -> bool {
    matches!(
        error,
        Refusal::HostFailure | Refusal::LostReply | Refusal::LostAuthority
    )
}

impl<'a, D: StoreDirectory> Lease<'a, D> {
    fn with_engine<T>(
        &mut self,
        run: impl FnOnce(&mut Engine<'a, Handle<D::Handle>>, SourceId, u64) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let engine = self.engine.as_mut().ok_or(Refusal::LostAuthority)?;
        let result = run(engine, self.source, self.id);
        if result.as_ref().is_err_and(fences) {
            // Releasing the lease here also lets a new launch take the directory
            // if the session's immediate reopen fails.
            self.engine = None;
        }
        result
    }

    fn reopen(&mut self) -> Result<(), Refusal> {
        let id = self.id.checked_add(1).ok_or(Refusal::Exhausted)?;
        let handle = self
            .directory
            .open(&self.path, self.epoch)
            .map_err(|error| {
                if matches!(error, StoreRefusal::Superseded { .. }) {
                    self.retired = true;
                }
                store_refusal(error)
            })?;
        let engine = Engine::new_with_local_collections(self.catalog, Handle::new(handle))
            .map_err(|error| {
                // The engine retains the remedy but does not return the store refusal.
                match error {
                    DescriptorError::OpenStore(..) => Refusal::HostFailure,
                    _ => Refusal::IncompatibleStore,
                }
            })?;
        self.engine = Some(engine);
        self.id = id;
        Ok(())
    }
}

impl<D: StoreDirectory> CollectionPort for Grant<'_, D> {
    fn resume(&mut self) -> Result<Resume, Refusal> {
        let mut lease = self.lease();
        if lease.retired {
            return Err(Refusal::LostAuthority);
        }
        if lease.engine.is_none() {
            lease.reopen()?;
        }
        // The live exclusive lease proves the epoch while the handle is unfenced.
        lease.with_engine(|engine, source, id| engine.source_read_grant(source, id).resume())
    }

    fn record(&self, name: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
        self.lease()
            .with_engine(|engine, source, id| engine.source_read_grant(source, id).record(name))
    }

    fn records(
        &self,
        prefix: &[u8],
        limit: usize,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.lease().with_engine(|engine, source, id| {
            engine
                .source_read_grant(source, id)
                .records(prefix, None, limit, visit)
        })
    }

    fn open_window(&mut self, demand: Demand) -> Result<Receipt, Refusal> {
        self.lease()
            .with_engine(|engine, _, id| engine.open_for(id, demand))
    }

    fn close_window(&mut self, lease: u64) -> Result<(), Refusal> {
        self.lease().with_engine(|engine, _, _| engine.close(lease))
    }

    fn apply_with_local(
        &mut self,
        batch: &Batch,
        records: &[RecordEdit<'_>],
        local: &[Delta],
    ) -> ApplyReply {
        self.lease()
            .with_engine(|engine, source, id| {
                match engine
                    .source_grant_for(source, id)
                    .apply_with_local(batch, records, local)
                {
                    ApplyReply::Refused(error) => Err(error),
                    reply => Ok(reply),
                }
            })
            .unwrap_or_else(ApplyReply::Refused)
    }
}

pub(crate) struct SessionPort<'a, D: StoreDirectory> {
    device: DevicePort<Grant<'a, D>>,
    grant: Grant<'a, D>,
}

impl<D: StoreDirectory> Port for SessionPort<'_, D> {
    type Error = Error;

    fn load(&mut self) -> Result<(Stored, bool), Error> {
        self.device.load()
    }

    fn commit(&mut self, batch: &SyncBatch) -> Commit<Error> {
        let reply = self.device.commit(batch);
        if let (Commit::Unknown, Some(head)) = (&reply, &batch.head) {
            // A write adds its issued number and the stored installation in one batch.
            if matches!(batch.pending.get(&head.last_saved), Some(Some(_))) {
                self.grant.lease().unknown_write = Some(WriteHandle {
                    installation: head.installation,
                    number: head.last_saved,
                });
            }
        }
        reply
    }
}

#[cfg(all(test, unix))]
#[path = "../tests/support/grant_unit.rs"]
mod tests;
