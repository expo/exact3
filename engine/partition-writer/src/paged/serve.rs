//! The paged writer on the partition's worker thread. A product whose collection loads
//! page by page starts its worker with [`Worker::start_paged`], so only such a product
//! links the paged writer: the flat start names neither it nor its page admission.
use super::PagedWriter;
use crate::worker::{reporting, Report, Run, Serve, Served, SlotKind, Start};
use crate::{retired, Answer, Partition, Posted, Refused, Worker};
use exact_collection_door::{CollectionOp, CollectionWork};
use exact_store_api::{Epoch, StoreDirectory, MAX_BATCH_BYTES};

/// The paged writer's posted work: one open, one read and one page or other operation,
/// each answered by [`PagedWriter::answer`] in that order, one a step.
struct PagedServe<'a, D: StoreDirectory, C> {
    writer: PagedWriter<'a, D>,
    open: Option<CollectionWork<C>>,
    read: Option<CollectionWork<C>>,
    page: Option<CollectionWork<C>>,
}

/// A paged writer's admission: a page takes the edit slot, the one a flat replace takes.
fn admit<C>(Posted::Origin(work): &Posted<C>) -> Result<SlotKind, Refused> {
    match work.op {
        CollectionOp::CommitPage(_) => Ok(SlotKind::Edit),
        ref op => SlotKind::collection(op),
    }
}

impl<D: StoreDirectory, C: Send + 'static> Serve for PagedServe<'_, D, C> {
    type Work = Posted<C>;

    const OPEN_FIRST: bool = true;

    fn epoch(&self) -> Epoch {
        self.writer.epoch
    }

    fn accepts(&self, _kind: SlotKind) -> bool {
        true
    }

    fn post(&mut self, Posted::Origin(work): Posted<C>) -> Option<Answer<C>> {
        match work.op {
            CollectionOp::Read { .. } => return self.read.replace(work).map(retired),
            CollectionOp::Open { .. } => self.open = Some(work),
            _ => self.page = Some(work),
        }
        None
    }

    fn step(&mut self) -> Served<Answer<C>> {
        let next = (self.open.take())
            .or_else(|| self.read.take())
            .or_else(|| self.page.take());
        match next {
            Some(CollectionWork { capability, op }) => Served::Answered(Answer::Origin {
                capability,
                reply: self.writer.answer(op),
            }),
            // With nothing posted, one reclaim slice a reload owes.
            None => match self.writer.maintain() {
                Ok(true) => Served::Owed,
                _ => Served::Idle,
            },
        }
    }

    fn unanswered(&self) -> usize {
        [
            self.open.is_some(),
            self.read.is_some(),
            self.page.is_some(),
        ]
        .into_iter()
        .filter(|&waiting| waiting)
        .count()
    }

    fn close(self) -> Result<(), Refused> {
        self.writer.close()
    }
}

impl<C: Send + 'static> Worker<C> {
    /// [`Worker::start_reporting`] for a paged served collection: the thread launches its
    /// paged writer, which answers its open, reads and pages, and the worker admits a page.
    pub fn start_paged<D, F>(
        launch: Start<F>,
        reply: impl Fn(Report<C>) -> Result<(), Report<C>> + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, Refused>
    where
        D: StoreDirectory,
        F: FnOnce() -> D + Send + 'static,
    {
        let Start {
            directory,
            path,
            schema,
            origin_links,
            app_id,
            name,
        } = launch;
        let serve = move |path: &std::path::Path, run: Run<'_, Posted<C>, _, _>| {
            let partition = Partition {
                schema: &schema,
                app_id: &app_id,
                name: &name,
                origin_links,
            };
            let launched = PagedWriter::launch(directory(), path, partition, MAX_BATCH_BYTES);
            run.serve(launched.map(|writer| PagedServe {
                writer,
                open: None,
                read: None,
                page: None,
            }));
        };
        let mut worker = Self::start_serving(path, serve, reporting(reply), wake)?;
        worker.admit = admit;
        Ok(worker)
    }
}
