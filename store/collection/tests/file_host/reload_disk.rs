//! A reload of a paged collection through the web store on the fault model's files. Every
//! file operation of each page's commit is a cut, and every image a power cut can leave there
//! is reopened: load 1 whole before the final page's commit, load 1 or load 2 whole while
//! that commit is uncertain, load 2 whole once it has returned, and after a staging page has
//! returned, that page's checkpoint. Each unfinished image resumes from the page after the
//! checkpoint it recovered and finishes load 2 with nothing left to reclaim.

use super::origin_disk::{for_images, open, Disk};
use exact_collection::ServedPages;
use exact_collection_api::Row;
use exact_store_api::{
    Batch, Bound, Durability, Range, Refusal, Space, Store, Value, MAX_BATCH_BYTES,
};
use exact_store_faults::{Files, Image};
use exact_store_files::FileLayer;
use std::{cell::Cell, rc::Rc};

#[allow(dead_code)]
#[path = "../reload/fixture.rs"]
mod fixture;
use fixture::*;

const ORDER: Order = Order::Apart;

/// The web store, with every reload page committed relaxed where a seed asks for it.
struct Relaxing<S> {
    store: S,
    relax: Rc<Cell<bool>>,
}

impl<S: Store> Store for Relaxing<S> {
    fn opened_durable(&self) -> bool {
        self.store.opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.store.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.store.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.store.range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let durability = match self.relax.get() {
            true => Durability::Relaxed,
            false => durability,
        };
        self.store.commit(batch, durability)
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.store.maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.store.space()
    }
}

/// Every key and value the store holds.
fn entries(store: &impl Store) -> Entries {
    let mut entries = Entries::new();
    let all = Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    };
    store
        .range(all, &mut |key, value| {
            entries.insert(key.to_vec(), value.to_vec());
            true
        })
        .unwrap();
    entries
}

fn whole(pages: &ServedPages<'_, impl Store>, load: &[Vec<Row>]) -> Result<bool, String> {
    let mut keys: Vec<_> = load.iter().flatten().map(key_of).collect();
    keys.sort();
    let held = served(&entries(pages.store()), ORDER)?;
    Ok(visible(pages) == expected(ORDER, load) && held == keys)
}

#[derive(Debug, Default, PartialEq)]
pub struct Images {
    pub checked: usize,
    pub uncertain_new: usize,
    pub promoted: usize,
    pub resumed: usize,
}

/// Reopen one image of the cut made while page `page` committed, or after it returned.
fn check(
    image: Image,
    loads: [&[Vec<Row>]; 2],
    page: u32,
    returned: bool,
    images: &mut Images,
) -> Result<(), String> {
    let [first, second] = loads;
    let last = page as usize == second.len();
    let at = format!(
        "page {page}, {}",
        ["uncertain", "returned"][usize::from(returned)]
    );
    let mut pages = attach(ORDER, open(Disk::new(Files::from_image(image))));
    let saved = pages.page().unwrap().checkpoint().unwrap();
    let saved = (saved.id, saved.page, saved.next);
    images.checked += 1;
    if whole(&pages, second)? && last && saved == (2, page, false) {
        images.uncertain_new += usize::from(!returned);
        images.promoted += usize::from(returned);
        return Ok(());
    }
    if last && returned {
        return Err(format!(
            "{at}: the acknowledged promotion reopened as {saved:?}"
        ));
    }
    if !whole(&pages, first)? {
        return Err(format!(
            "{at}: the reopen is neither whole load ({saved:?})"
        ));
    }
    let before = match page {
        1 => (1, first.len() as u32, false),
        _ => (2, page - 1, true),
    };
    let staged = (2, page, !last);
    if !(saved == staged || (!returned && saved == before)) {
        return Err(format!("{at}: the reopen recovered {saved:?}"));
    }
    let from = match saved {
        (1, ..) => 1,
        (_, page, _) => page + 1,
    };
    resume(&mut pages, 2, from, second)
        .map_err(|why| format!("{at}: resume at {from}: {why:?}"))?;
    reclaim(&mut pages, MAX_BATCH_BYTES);
    if !whole(&pages, second)? || retired(&entries(pages.store()), ORDER) != 0 {
        return Err(format!(
            "{at}: the reload resumed at page {from} is not whole"
        ));
    }
    images.resumed += usize::from(from > 1);
    Ok(())
}

fn images(relaxed: bool) -> Result<Images, String> {
    let mut files = Files::default();
    for id in 0..=2 {
        files.create(id).unwrap();
        files.flush(id).unwrap();
    }
    let disk = Disk::new(files);
    let relax = Rc::new(Cell::new(false));
    let store = Relaxing {
        store: open(disk.clone()),
        relax: relax.clone(),
    };
    let mut pages = attach(ORDER, store);
    let first = paged(0..6, 2, "a");
    let second = paged((3..9).rev(), 2, "b");
    load(&mut pages, 1, &first).unwrap();
    relax.set(relaxed);
    disk.take_cuts();
    let mut images = Images::default();
    let mut failure = None;
    for (index, rows) in second.iter().enumerate() {
        let page = index as u32 + 1;
        post(
            &mut pages,
            2,
            page,
            page as usize == second.len(),
            rows.clone(),
        )
        .unwrap();
        let cuts = [disk.take_cuts(), vec![disk.files.crash()]];
        for (returned, cuts) in cuts.into_iter().enumerate() {
            for_images(cuts, |image| {
                let checked = check(image, [&first, &second], page, returned == 1, &mut images);
                failure = failure.take().or(checked.err());
            });
            if let Some(failure) = failure.take() {
                return Err(failure);
            }
        }
    }
    Ok(images)
}

#[test]
fn reload_file_crash_images_show_one_whole_load() {
    let images = images(false).unwrap();
    println!("{images:?} through file-model cuts of a three-page reload");
    assert!(images.uncertain_new > 0 && images.resumed > 0, "{images:?}");
    assert_eq!(images.promoted, 1, "{images:?}");
}

#[test]
fn seeded_relaxed_reload_pages_are_refused_on_file_images() {
    let failure = images(true).unwrap_err();
    assert_eq!(
        failure,
        "page 1, returned: the reopen recovered (1, 3, false)"
    );
    println!("{failure}");
}
