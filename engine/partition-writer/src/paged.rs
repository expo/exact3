use crate::{absolute_path, open_next_checked, select, Partition, Refused, READ_LIMIT};
use exact_collection::{PagedCollection, ServedPages};
use exact_collection_api::{Anchor, Demand, Refusal};
use exact_collection_door::{
    CollectionOp, CollectionReply, OriginHead, OriginRefusal, OriginWindow, PageRefused,
    ReplaceRefusal,
};
pub use exact_collection_door::{PageAck, PageCommit};
use exact_store_api::{
    Epoch, OpenDecision, Refusal as StoreRefusal, StoreDirectory, MAX_BATCH_BYTES,
};
use std::{
    fmt,
    path::{Path, PathBuf},
};

mod load;
mod serve;
use load::Advance;

#[derive(Clone, Debug, PartialEq)]
pub enum PageRefusal {
    Writer(Refused),
    Store(Refusal),
    DifferentRows,
}

impl From<Refusal> for PageRefusal {
    fn from(why: Refusal) -> Self {
        Self::Store(why)
    }
}

impl fmt::Display for PageRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Writer(why) => why.fmt(f),
            Self::Store(why) => ReplaceRefusal::Store(why.clone()).fmt(f),
            Self::DifferentRows => f.write_str("retry with the committed page rows"),
        }
    }
}

pub struct PagedWriter<'a, D: StoreDirectory> {
    directory: D,
    path: PathBuf,
    epoch: Epoch,
    admitted: PagedCollection<'a>,
    collection: exact_collection_api::CollectionId,
    /// The launch's full names: an open naming another collection is refused.
    names: (&'a str, &'a str),
    /// Whether an open with the launch's names succeeded: a page or a read before it is
    /// refused, as a flat replace is.
    opened: bool,
    pages: Option<ServedPages<'a, D::Handle>>,
    live: bool,
    attempted_first: Option<(u64, u64)>,
    limit: usize,
    /// The seed (tests only): a refused page wipes the stored rows and is answered with
    /// the refusal it would have had.
    #[cfg(test)]
    pub(crate) wipe_on_refusal: bool,
    /// The seed (tests only): an open of any names succeeds and nothing waits for one.
    #[cfg(test)]
    pub(crate) unchecked_open: bool,
    /// The seed of a page's admission (tests only).
    #[cfg(test)]
    pub(crate) admit_seed: load::AdmitSeed,
}

impl<'a, D: StoreDirectory> PagedWriter<'a, D> {
    pub fn launch(
        directory: D,
        path: &Path,
        partition: Partition<'a>,
        limit: usize,
    ) -> Result<Self, Refused> {
        if !(1..=MAX_BATCH_BYTES).contains(&limit) {
            return Err(Refused::Store(StoreRefusal::BatchOutOfBounds));
        }
        let crate::Selection::Served(served) = select(partition)?.0 else {
            return Err(Refused::NotServed);
        };
        let admitted = PagedCollection::admit(
            partition.schema,
            served.source,
            partition.app_id,
            partition.name,
        )
        .map_err(crate::served::open_error)?;
        let path = absolute_path(path)?;
        let opened = open_next_checked(&directory, &path, |store| {
            admitted
                .prepare_open(store)
                .map(|prepared| (prepared, OpenDecision::Accept))
                .map_err(crate::served::open_error)
        });
        let (handle, epoch, prepared) = match opened {
            Ok(opened) => opened,
            Err(why) => return Err(why),
        };
        let pages = prepared.attach(handle);
        Ok(Self {
            directory,
            path,
            epoch,
            admitted,
            collection: served.collection,
            names: (partition.app_id, partition.name),
            opened: false,
            pages: Some(pages),
            live: false,
            attempted_first: None,
            limit,
            #[cfg(test)]
            wipe_on_refusal: false,
            #[cfg(test)]
            unchecked_open: false,
            #[cfg(test)]
            admit_seed: load::AdmitSeed::None,
        })
    }

    fn pages(&mut self) -> Result<&mut ServedPages<'a, D::Handle>, PageRefusal> {
        if self.pages.is_none() {
            let handle = self
                .directory
                .open(&self.path, self.epoch)
                .map_err(|why| PageRefusal::Writer(Refused::Store(why)))?;
            self.pages = Some(
                self.admitted
                    .attach(handle)
                    .map_err(crate::served::open_error)
                    .map_err(PageRefusal::Writer)?,
            );
        }
        self.pages
            .as_mut()
            .ok_or_else(|| Refusal::LostAuthority.into())
    }

    pub fn read(&mut self, limit: usize) -> Result<OriginWindow, PageRefusal> {
        if limit > READ_LIMIT {
            return Err(PageRefusal::Writer(Refused::ReadLimit(limit)));
        }
        let demand = Demand {
            collection: self.collection,
            prefix: Vec::new(),
            anchor: Anchor::Start,
            before: 0,
            after: limit.saturating_sub(1) as u32,
            velocity_rows_per_second: 0.0,
        };
        let result = (|| {
            let (seq, rows) = self.pages()?.read(demand, limit)?;
            Ok(OriginWindow {
                head: head(seq),
                rows,
            })
        })();
        self.fence(&result);
        result
    }

    pub fn post_page(&mut self, input: PageCommit) -> Result<PageAck, PageRefusal> {
        let first = input.page == 1;
        let result = self.commit(input);
        self.fence(&result);
        self.live |= first && result.is_ok();
        #[cfg(test)]
        if self.wipe_on_refusal && result.is_err() {
            self.wipe();
        }
        result
    }

    pub fn maintain(&mut self) -> Result<bool, PageRefusal> {
        let result = self.pages()?.maintain().map_err(Into::into);
        self.fence(&result);
        result
    }

    pub fn close(mut self) -> Result<(), Refused> {
        let pages = self
            .pages
            .take()
            .ok_or(Refused::Origin(OriginRefusal::RecoveryRequired))?;
        self.directory
            .close(pages.into_store())
            .map_err(Refused::Store)
    }

    fn fence<T>(&mut self, result: &Result<T, PageRefusal>) {
        if result.as_ref().is_err_and(lost_authority) {
            self.pages = None;
        }
    }

    fn commit(&mut self, input: PageCommit) -> Result<PageAck, PageRefusal> {
        self.pages()?;
        let limit = self.limit;
        let mut page = self.pages.as_mut().ok_or(Refusal::LostAuthority)?.page()?;
        let seq = page.head();
        let recovered = page.checkpoint();
        if let Some((head, id)) = self.attempted_first.take() {
            self.live |=
                seq == head && recovered.is_some_and(|saved| saved.id == id && saved.page == 1);
        }
        #[cfg(test)]
        let next = load::advance(recovered, &input, self.live, self.admit_seed)?;
        #[cfg(not(test))]
        let next = load::advance(recovered, &input, self.live)?;
        let next = match next {
            Advance::Retry(saved) => return Ok(load::ack(saved, seq)),
            Advance::Stage(next) => next,
        };
        page.rank_rows(input.rows, next)?;
        let successor = seq.checked_add(1).ok_or(Refusal::Exhausted)?;
        let result = page
            .commit(input.next_token, limit)
            .map_err(PageRefusal::from);
        if next.page == 1 && result.as_ref().is_err_and(lost_authority) {
            self.attempted_first = Some((successor, next.id));
        }
        result?;
        // An earlier page of the reload staging now, posted again with its receipt's rows,
        // is acknowledged by the store with nothing committed: answer the head it holds.
        let late = recovered.is_some_and(|saved| {
            saved.next && saved.id > 1 && saved.id == next.id && next.page < saved.page
        });
        if late {
            let held = self.pages()?.page()?.head();
            return Ok(load::ack(next, held));
        }
        Ok(load::ack(next, successor))
    }
}

impl<D: StoreDirectory> PagedWriter<'_, D> {
    /// Answer one collection operation of a paged served collection, for a host that
    /// carries the engine's work to this writer: an open and a read answer the source's
    /// head and window, a page is committed by [`PagedWriter::post_page`], and an edit or a
    /// whole replace, which a paged collection does not take, is refused by name.
    pub fn answer(&mut self, op: CollectionOp) -> CollectionReply {
        let port = |why: PageRefusal| match why {
            PageRefusal::Writer(Refused::Origin(why) | Refused::Partition(why)) => why,
            PageRefusal::Store(why) if lost_authority(&PageRefusal::Store(why.clone())) => {
                OriginRefusal::RecoveryRequired
            }
            _ => OriginRefusal::Store(exact_collection_api::origin::StoreWhy::ReopenStore),
        };
        let closed = !self.opened;
        #[cfg(test)]
        let closed = closed && !self.unchecked_open;
        match op {
            CollectionOp::Open { app_id, name } => {
                let other = (app_id.as_str(), name.as_str()) != self.names;
                #[cfg(test)]
                let other = other && !self.unchecked_open;
                if other {
                    return CollectionReply::Opened(Err(OriginRefusal::Descriptor));
                }
                let head = self.read(0).map(|window| window.head).map_err(port);
                self.opened |= head.is_ok();
                CollectionReply::Opened(head)
            }
            CollectionOp::Read { .. } if closed => {
                CollectionReply::Read(Err(OriginRefusal::NotOpen))
            }
            // A served read starts at the low cut, as the flat served writer's does.
            CollectionOp::Read { from, .. } if from != exact_collection_api::Cut::Low => {
                let why = OriginRefusal::InvalidWindow(exact_collection_api::Invalid::Span);
                CollectionReply::Read(Err(why))
            }
            CollectionOp::Read { limit, .. } => {
                CollectionReply::Read(self.read(limit).map_err(port))
            }
            CollectionOp::CommitPage(_) if closed => CollectionReply::Paged(Box::new(Err(
                PageRefused::Replace(ReplaceRefusal::NotOpened),
            ))),
            CollectionOp::CommitPage(page) => {
                let answer = self.post_page(*page).map_err(|why| match why {
                    PageRefusal::DifferentRows => PageRefused::DifferentRows,
                    PageRefusal::Store(why)
                        if !lost_authority(&PageRefusal::Store(why.clone())) =>
                    {
                        PageRefused::Replace(ReplaceRefusal::Store(why))
                    }
                    why => PageRefused::Replace(ReplaceRefusal::Port(port(why))),
                });
                CollectionReply::Paged(Box::new(answer))
            }
            CollectionOp::Replace { .. } => {
                CollectionReply::Replaced(Err(ReplaceRefusal::Store(Refusal::WrongPage)))
            }
            CollectionOp::Edit(edit) => {
                CollectionReply::Edited(exact_collection_door::EditDelivery::Answer(
                    exact_collection_door::EditReply::Refused {
                        op: edit.op,
                        why: OriginRefusal::Descriptor,
                    },
                ))
            }
        }
    }
}

fn lost_authority(why: &PageRefusal) -> bool {
    matches!(
        why,
        PageRefusal::Store(Refusal::HostFailure | Refusal::LostAuthority | Refusal::LostReply)
    )
}

fn head(seq: u64) -> OriginHead {
    OriginHead { seq, last_op: None }
}

#[cfg(test)]
#[path = "paged_tests.rs"]
mod paged_tests;
