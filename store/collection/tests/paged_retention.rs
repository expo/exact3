#![cfg(not(target_arch = "wasm32"))]

use exact_collection::{Checkpoint, PagedCollection};
use exact_collection_api::{
    origin::collection_id, Anchor, Collection, Demand, Descriptor, Field, Holding, Projection, Row,
    Scalar, Source, Value,
};
use exact_store_api::{
    Batch, Durability, Range, Refusal, Space, Store, Value as Entry, MAX_BATCH_BYTES,
};
use exact_store_sqlite::SqliteDirectory;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::{Cell, RefCell},
    time::Instant,
};

const BODY: usize = 1 << 20;

#[derive(Clone, Copy, Default)]
struct Retained {
    live: isize,
    peak: isize,
}

thread_local! {
    static RETAINED: Cell<Option<Retained>> = const { Cell::new(None) };
}

struct Counting;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            count(0, layout.size());
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let ptr = unsafe { System.realloc(ptr, layout, size) };
        if !ptr.is_null() {
            count(layout.size(), size);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(layout.size(), 0);
        unsafe { System.dealloc(ptr, layout) };
    }
}

fn count(before: usize, after: usize) {
    let _ = RETAINED.try_with(|held| {
        if let Some(mut counts) = held.get() {
            counts.live += after as isize - before as isize;
            counts.peak = counts.peak.max(counts.live);
            held.set(Some(counts));
        }
    });
}

#[derive(Clone, Copy)]
enum Seed {
    None,
    Whole,
    Split,
}

struct Lookups<'a, S> {
    store: S,
    seed: Seed,
    retained: &'a RefCell<Vec<Entry>>,
}

impl<S: Store> Store for Lookups<'_, S> {
    fn opened_durable(&self) -> bool {
        self.store.opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Entry>, Refusal> {
        self.store.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Entry>>, Refusal> {
        let found = self.store.get_many(keys)?;
        let mut retained = self.retained.borrow_mut();
        if retained.is_empty() {
            if let Some(body) = found.iter().flatten().find(|bytes| bytes.len() >= BODY) {
                match self.seed {
                    Seed::None => {}
                    Seed::Whole => retained.push(body.clone()),
                    Seed::Split => {
                        retained.extend(body[..BODY].chunks_exact(BODY / 4).map(<[u8]>::to_vec))
                    }
                }
            }
        }
        Ok(found)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.store.range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, mode: Durability) -> Result<(), Refusal> {
        self.store.commit(batch, mode)
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.store.maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.store.space()
    }
}

fn row(key: usize, body: String, rank: u64) -> Row {
    Row {
        shape: 1,
        version: 1,
        fields: vec![
            Value::Unsigned(key as u64),
            Value::Text(body),
            Value::Unsigned(rank),
        ],
    }
}

fn check(n: usize, seed: Seed) -> Result<(), String> {
    let (app, name) = ("dev.example.paging", "feed");
    let id = collection_id(app, name).unwrap();
    let schema = Descriptor {
        sources: &[Source {
            id: 1,
            collections: &[id],
        }],
        collections: &[Collection {
            id,
            holding: Holding::Windowed,
            shape: 1,
            version: 1,
            fields: &[
                Field {
                    number: 1,
                    scalar: Scalar::Unsigned,
                    nullable: false,
                    apart: None,
                },
                Field {
                    number: 2,
                    scalar: Scalar::Text,
                    nullable: false,
                    apart: None,
                },
                Field {
                    number: 3,
                    scalar: Scalar::Unsigned,
                    nullable: false,
                    apart: None,
                },
            ],
            primary: &[1],
            order: &[Projection {
                field: 3,
                descending: false,
            }],
            prefix_len: 0,
        }],
    };
    let admitted = PagedCollection::admit(&schema, 1, app, name).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let store = SqliteDirectory::open_exclusive(directory.path(), 1).unwrap();
    let retained = RefCell::default();
    let mut pages = admitted
        .attach(Lookups {
            store,
            seed,
            retained: &retained,
        })
        .unwrap();
    for start in (0..n).step_by(2) {
        let mut page = pages.page().unwrap();
        let old = (start..start + 2)
            .map(|key| row(key, "x".repeat(BODY), 0))
            .collect();
        page.rank_rows(
            old,
            Checkpoint::new(1, (start / 2 + 1) as u32, true, [0; 32]),
        )
        .unwrap();
        page.commit(Some("more".into()), MAX_BATCH_BYTES).unwrap();
        while pages.maintain().unwrap() {}
    }

    let mut page = pages.page().unwrap();
    let start = Instant::now();
    RETAINED.set(Some(Retained::default()));
    let replacement = (0..n)
        .rev()
        .map(|key| row(key, "replaced".into(), 0))
        .collect();
    let result = page.rank_rows(replacement, Checkpoint::new(1, 1, false, [0; 32]));
    let Retained { live, peak } = RETAINED.take().unwrap();
    drop(std::mem::take(&mut *retained.borrow_mut()));
    let time = start.elapsed();
    result.unwrap();
    eprintln!("{n} replaced rows, peak {peak} B, retained {live} B, {time:?}");
    assert!(
        peak >= BODY as isize,
        "the gather read the old inline bodies"
    );
    // One encoded and one decoded old body can overlap. The new rows, staged
    // writes and lookup scratch use bounded metadata for each replaced row.
    let metadata = (4096 + n * 1024) as isize;
    if peak > 2 * BODY as isize + metadata {
        return Err(format!(
            "prior inline bodies were retained: peak {peak}, retained {live}"
        ));
    }
    assert!(live <= metadata, "staging retained {live} bytes");
    page.commit(None, MAX_BATCH_BYTES).unwrap();
    let demand = Demand {
        collection: id,
        prefix: Vec::new(),
        anchor: Anchor::Start,
        before: 0,
        after: n as u32 - 1,
        velocity_rows_per_second: 0.0,
    };
    let actual: Vec<_> = pages
        .read(demand, n)
        .unwrap()
        .1
        .into_iter()
        .map(|presented| presented.row)
        .collect();
    let expected: Vec<_> = (0..n)
        .map(|key| row(key, "replaced".into(), key as u64))
        .collect();
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn replacing_a_ranked_page_keeps_only_one_old_inline_body_at_a_time() {
    check(4, Seed::None).unwrap();
    check(32, Seed::None).unwrap();
    for seed in [Seed::Whole, Seed::Split] {
        let failure = check(32, seed).unwrap_err();
        assert!(
            failure.contains("prior inline bodies were retained"),
            "{failure}"
        );
    }
}

#[test]
fn a_paged_text_primary_key_too_long_to_store_is_the_wrong_key() {
    let (app, name) = ("dev.example.paging", "named");
    let id = collection_id(app, name).unwrap();
    let text = |number| Field {
        number,
        scalar: Scalar::Text,
        nullable: false,
        apart: None,
    };
    let fields = [
        text(1),
        text(2),
        Field {
            scalar: Scalar::Unsigned,
            ..text(3)
        },
    ];
    let schema = Descriptor {
        sources: &[Source {
            id: 1,
            collections: &[id],
        }],
        collections: &[Collection {
            id,
            holding: Holding::Windowed,
            shape: 1,
            version: 1,
            fields: &fields,
            primary: &[1],
            order: &[Projection {
                field: 3,
                descending: false,
            }],
            prefix_len: 0,
        }],
    };
    let admitted = PagedCollection::admit(&schema, 1, app, name).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let store = SqliteDirectory::open_exclusive(directory.path(), 1).unwrap();
    let mut pages = admitted.attach(store).unwrap();
    let mut page = pages.page().unwrap();
    let keyed = |key: String| Row {
        shape: 1,
        version: 1,
        fields: vec![
            Value::Text(key),
            Value::Text("body".into()),
            Value::Unsigned(0),
        ],
    };
    let next = || Checkpoint::new(1, 1, false, [0; 32]);
    assert_eq!(
        page.rank_rows(vec![keyed("k".repeat(2 * 1024))], next()),
        Err(exact_collection_api::Refusal::WrongKey)
    );
    page.rank_rows(vec![keyed("k".into())], next()).unwrap();
    page.commit(None, MAX_BATCH_BYTES).unwrap();
}
