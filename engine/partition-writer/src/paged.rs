use crate::{absolute_path, open_next_checked, select, Partition, Refused, READ_LIMIT};
use exact_collection::{PagedCollection, ServedPages};
use exact_collection_api::{Anchor, Demand, Refusal, Row};
use exact_collection_door::{OriginHead, OriginRefusal, OriginWindow, ReplaceRefusal};
use exact_store_api::{
    Epoch, OpenDecision, Refusal as StoreRefusal, StoreDirectory, MAX_BATCH_BYTES,
};
use std::{
    fmt,
    path::{Path, PathBuf},
};

mod load;
use load::Advance;

#[derive(Clone, Debug, PartialEq)]
pub struct PageCommit {
    pub load_id: Option<u64>,
    pub page: u32,
    pub final_page: bool,
    pub rows: Vec<Row>,
    pub next_token: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageAck {
    pub head: OriginHead,
    pub load_id: u64,
    pub page: u32,
    pub final_page: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PageRefusal {
    Writer(Refused),
    Store(Refusal),
    DifferentRows,
    ReloadUnsupported,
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
            Self::ReloadUnsupported => {
                f.write_str("the first load is complete; reload is unsupported")
            }
        }
    }
}

pub struct PagedWriter<'a, D: StoreDirectory> {
    directory: D,
    path: PathBuf,
    epoch: Epoch,
    admitted: PagedCollection<'a>,
    collection: exact_collection_api::CollectionId,
    pages: Option<ServedPages<'a, D::Handle>>,
    live: bool,
    attempted_first: Option<(u64, u64)>,
    limit: usize,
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
            pages: Some(pages),
            live: false,
            attempted_first: None,
            limit,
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
        let next = match load::advance(recovered, &input, self.live)? {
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
        Ok(load::ack(next, successor))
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
