//! Fallback derived columns (LLP 1183.005 P2): reading a derived column falls
//! back to its layout-identical source column where the derived column has no
//! row, holds conflict cleanly with source writes, and marks are the union.

use exact_game_data::{fnv1a, Data, DecodeError, Reader, Shape, Writer};
use exact_game_store::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

const LIST: ListId = ListId(1);

macro_rules! component {
    ($ty:ident, $index:expr, $class:ident) => {
        impl Component for $ty {
            const ID: u64 = fnv1a(stringify!($ty).as_bytes());
            const LIST: ListId = LIST;
            const INDEX: u32 = $index;
            const CLASS: Class = Class::$class;
            const LISTED: Listed = Listed::by_the_list_macro();
        }
        impl Stored for $ty {}
        impl Data for $ty {
            fn encode(&self, w: &mut Writer) {
                self.0.encode(w);
            }
            fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
                u32::decode(r).map(Self)
            }
            fn shape() -> Shape {
                Shape::U32
            }
        }
    };
}

#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Source(u32);

#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DerivedVal(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tag(u32);

component!(Source, 0, Saved);
component!(DerivedVal, 1, Derived);
component!(Tag, 2, Saved);

fn store(rows: usize) -> Store {
    let kinds = vec![
        Kind::saved::<Source>(Source::ID, "Source", rows),
        Kind::derived::<DerivedVal>(DerivedVal::ID, "DerivedVal", rows),
        Kind::saved::<Tag>(Tag::ID, "Tag", rows),
    ];
    let mut s = Store::new(rows, vec![(LIST, kinds)]);
    // SAFETY: `Source` and `DerivedVal` are both `#[repr(transparent)]` over `u32`.
    unsafe { s.set_fallback::<Source, DerivedVal>() };
    s
}

#[test]
fn pure_and_mixed_fallback_reads_match_across_page_sizes() {
    let sizes = if cfg!(miri) {
        &[64][..]
    } else {
        &[64, 512][..]
    };
    for &rows in sizes {
        let mut s = store(rows);
        let n = (rows * 2 + 19) as u32;
        let mut ents = Vec::new();
        for i in 0..n {
            let e = s.spawn(Tag(i));
            // Page 0: pure fallback (no own DerivedVal); Page 1+: mixed with holes.
            if !i.is_multiple_of(11) {
                s.insert(e, Source(1000 + i));
            }
            if i >= rows as u32 && i.is_multiple_of(3) && !i.is_multiple_of(11) {
                s.insert(e, DerivedVal(2000 + i));
            }
            ents.push(e);
        }
        let expected = |i: u32| -> Option<u32> {
            if i.is_multiple_of(11) {
                None
            } else if i >= rows as u32 && i.is_multiple_of(3) {
                Some(2000 + i)
            } else {
                Some(1000 + i)
            }
        };
        // Own vs effective presence and single-row get.
        for (i, &e) in ents.iter().enumerate() {
            let i = i as u32;
            let want = expected(i);
            assert_eq!(s.has::<DerivedVal>(e), want.is_some());
            assert_eq!(
                s.own_has::<DerivedVal>(e),
                i >= rows as u32 && i.is_multiple_of(3) && !i.is_multiple_of(11)
            );
            assert_eq!(s.get::<DerivedVal>(e).map(|r| r.0), want);
        }
        // Query iter, for_each, Option<&DerivedVal>, with, without.
        let got: Vec<(u32, u32)> = s
            .query::<&DerivedVal>()
            .iter()
            .map(|(e, d)| (e.index, d.0))
            .collect();
        let want_all: Vec<(u32, u32)> =
            (0..n).filter_map(|i| expected(i).map(|v| (i, v))).collect();
        assert_eq!(got, want_all);

        let opt: Vec<(u32, Option<u32>)> = s
            .query::<(&Tag, Option<&DerivedVal>)>()
            .iter()
            .map(|(e, (_, d))| (e.index, d.map(|v| v.0)))
            .collect();
        assert_eq!(opt, (0..n).map(|i| (i, expected(i))).collect::<Vec<_>>());

        let with_d: Vec<u32> = s
            .query::<&Tag>()
            .with::<DerivedVal>()
            .iter()
            .map(|(e, _)| e.index)
            .collect();
        assert_eq!(with_d, want_all.iter().map(|(i, _)| *i).collect::<Vec<_>>());

        let without_d: Vec<u32> = s
            .query::<&Tag>()
            .without::<DerivedVal>()
            .iter()
            .map(|(e, _)| e.index)
            .collect();
        assert_eq!(
            without_d,
            (0..n)
                .filter(|i| expected(*i).is_none())
                .collect::<Vec<_>>()
        );

        // Dense traversal for_each_run on pure and mixed pages (plus permuted order).
        let mut run_rows = Vec::new();
        s.query::<(&DerivedVal, &mut Tag)>()
            .for_each_run(|first, (ds, tags)| {
                assert_eq!(ds.len(), tags.len());
                for (k, (d, t)) in ds.iter().zip(tags.iter_mut()).enumerate() {
                    let idx = first + k as u32;
                    assert_eq!(t.0, idx);
                    run_rows.push((idx, d.0));
                }
            });
        assert_eq!(run_rows, want_all);

        #[cfg(debug_assertions)]
        {
            s.work().permute(Some(7));
            let mut perm_rows = Vec::new();
            s.query::<(&DerivedVal, &mut Tag)>()
                .for_each_run(|first, (ds, tags)| {
                    assert_eq!(ds.len(), 1);
                    assert_eq!(tags.len(), 1);
                    perm_rows.push((first, ds[0].0));
                });
            s.work().permute(None);
            perm_rows.sort_unstable();
            assert_eq!(perm_rows, want_all);
        }

        // Pages API: get, word, and for_each_run across full and sub-ranges.
        let pages = s.pages::<DerivedVal>();
        assert_eq!(pages.len(), (n as usize).div_ceil(rows));
        let mut page_rows = Vec::new();
        for p in 0..pages.len() {
            let page = pages.page(p).unwrap();
            page.for_each_run(0..rows, |start, slice| {
                for (k, d) in slice.iter().enumerate() {
                    page_rows.push(((p * rows + start + k) as u32, d.0));
                }
            });
            // Sub-range crossing a 64-row word boundary when page size > 64.
            let lo = 5.min(rows);
            let hi = (rows - 3).max(lo);
            let mut sub = Vec::new();
            page.for_each_run(lo..hi, |start, slice| {
                for (k, d) in slice.iter().enumerate() {
                    sub.push(((p * rows + start + k) as u32, d.0));
                }
            });
            let want_sub: Vec<(u32, u32)> = (p * rows + lo..p * rows + hi)
                .filter(|&i| (i as u32) < n)
                .filter_map(|i| expected(i as u32).map(|v| (i as u32, v)))
                .collect();
            assert_eq!(sub, want_sub);
        }
        assert_eq!(page_rows, want_all);
        drop(pages);

        // Mutable query on DerivedVal visits ONLY own rows (never mutates Source).
        let mut own_mut = Vec::new();
        s.query::<&mut DerivedVal>().for_each_entity(|e, mut d| {
            d.0 += 1;
            own_mut.push(e.index);
        });
        assert!(own_mut
            .iter()
            .all(|&i| i >= rows as u32 && i % 3 == 0 && i % 11 != 0));
        assert_eq!(s.get::<Source>(ents[1]).unwrap().0, 1001);
    }
}

#[test]
fn fallback_holds_conflict_with_source_writes_and_allow_disjoint_shapes() {
    let mut s = store(64);
    let e0 = s.spawn((Source(10), Tag(1)));
    let e1 = s.spawn((Source(20), DerivedVal(200), Tag(2)));
    let e2 = s.spawn(Source(30)); // no Tag

    // Holding Ref<DerivedVal> refuses get_mut<Source> on the same entity (both fallback and own).
    for e in [e0, e1] {
        let r = s.get::<DerivedVal>(e).unwrap();
        let err = catch_unwind(AssertUnwindSafe(|| drop(s.get_mut::<Source>(e))));
        assert!(
            err.is_err(),
            "source write should conflict with derived read"
        );
        drop(r);
        // After dropping Ref, source write succeeds.
        s.get_mut::<Source>(e).unwrap().0 += 1;
    }

    // Holding Mut<Source> refuses get<DerivedVal> and pages<DerivedVal>.
    let m = s.get_mut::<Source>(e0).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| drop(s.get::<DerivedVal>(e0)))).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| drop(s.pages::<DerivedVal>()))).is_err());
    drop(m);

    // Query (&mut Source, &DerivedVal) conflicts and leaves no partial holds.
    assert!(catch_unwind(AssertUnwindSafe(|| {
        s.query::<(&mut Source, &DerivedVal)>().for_each(|_| {});
    }))
    .is_err());
    // And (&mut Source).with::<DerivedVal>() conflicts too.
    assert!(catch_unwind(AssertUnwindSafe(|| {
        s.query::<&mut Source>()
            .with::<DerivedVal>()
            .for_each(|_| {});
    }))
    .is_err());
    // Store is still clean after refused queries.
    assert_eq!(s.get::<DerivedVal>(e0).unwrap().0, 11);

    // Disjoint shapes work: query (&DerivedVal, &Tag) does not conflict with get_mut<Source>(e2).
    // Matches e0 and e1 (2 rows), incrementing e2 twice.
    s.query::<(&DerivedVal, &Tag)>().for_each(|_| {
        s.get_mut::<Source>(e2).unwrap().0 += 1;
    });
    assert_eq!(s.get::<DerivedVal>(e2).unwrap().0, 32);
}

#[test]
fn fallback_marks_and_captures_follow_both_columns() {
    let mut s = store(64);
    let e0 = s.spawn(Source(1));
    let e1 = s.spawn((Source(2), DerivedVal(20)));
    let e2 = s.spawn(Source(3));
    let snap = s.capture();

    let since = s.revision();
    s.get_mut::<Source>(e0).unwrap().0 = 10;
    s.get_mut::<DerivedVal>(e1).unwrap().0 = 200;
    let marked: Vec<(u32, bool)> = s.marked_presence::<DerivedVal>(since).collect();
    assert_eq!(marked, vec![(e0.index, true), (e1.index, true)]);
    let changed: Vec<Entity> = s.changed::<DerivedVal>(since).collect();
    assert_eq!(changed, vec![e0, e1]);
    let pages = s.pages::<DerivedVal>();
    let changed_words: Vec<_> = pages.changed(since).collect();
    assert_eq!(changed_words.len(), 1);
    assert_eq!(changed_words[0].0, 0);
    assert_eq!(changed_words[0].1[0], 0b11);
    drop(pages);

    // Removing own DerivedVal reveals Source and marks DerivedVal as still present.
    let since = s.revision();
    s.remove::<DerivedVal>(e1);
    assert_eq!(s.get::<DerivedVal>(e1).unwrap().0, 2);
    assert_eq!(
        s.marked_presence::<DerivedVal>(since).collect::<Vec<_>>(),
        vec![(e1.index, true)]
    );

    // Removing Source on a fallback entity marks DerivedVal as absent.
    let since = s.revision();
    s.remove::<Source>(e2);
    assert!(!s.has::<DerivedVal>(e2));
    assert_eq!(
        s.marked_presence::<DerivedVal>(since).collect::<Vec<_>>(),
        vec![(e2.index, false)]
    );

    // Capture open preserves fallback binding.
    let opened = Store::open(&snap);
    assert_eq!(opened.get::<DerivedVal>(e0).unwrap().0, 1);
    assert_eq!(opened.get::<DerivedVal>(e1).unwrap().0, 20);
    assert_eq!(opened.get::<DerivedVal>(e2).unwrap().0, 3);
}

/// The panic of `refused` on a store whose entities 0 and 1 have a `Source` and
/// a `Tag`, 1 has its own `DerivedVal`, and 2 has a `Source` alone; `None` when it
/// ran. A refusal poisons nothing, but each runs on a fresh store.
fn refusal(refused: impl FnOnce(&Store, [Entity; 3])) -> Option<String> {
    let (s, es) = three();
    let caught = catch_unwind(AssertUnwindSafe(|| refused(&s, es)));
    caught.err().map(|panic| {
        let text = panic.downcast_ref::<String>().cloned();
        text.or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    })
}

fn three() -> (Store, [Entity; 3]) {
    let mut s = store(64);
    let e0 = s.spawn((Source(10), Tag(1)));
    let e1 = s.spawn((Source(20), DerivedVal(200), Tag(2)));
    let e2 = s.spawn(Source(30));
    (s, [e0, e1, e2])
}

/// Each entity's `Source` after `edit` on a fresh store.
fn sources_after(edit: impl FnOnce(&Store, [Entity; 3])) -> Vec<u32> {
    let (s, es) = three();
    edit(&s, es);
    es.iter().map(|&e| s.get::<Source>(e).unwrap().0).collect()
}

/// Whether a refusal names both columns and says each phrase.
fn names_both(found: &Option<String>, phrases: &[&str]) -> Result<(), String> {
    let m = found.as_deref().ok_or("it ran")?;
    if !(m.contains("`DerivedVal`") && m.contains("`Source`")) {
        return Err(format!("it names one column: {m}"));
    }
    match phrases.iter().find(|p| !m.contains(**p)) {
        Some(p) => Err(format!("it does not say {p:?}: {m}")),
        None => Ok(()),
    }
}

/// A `with` filter on the column read through the fallback, on a query that
/// writes the source, is told to write in a query that does not read it; run
/// as written, with its holds unchecked, the refused query writes exactly the
/// rows that query writes.
#[test]
fn a_with_filter_through_the_fallback_is_told_to_write_without_it_and_that_writes_the_same_rows() {
    let found = refusal(|s, _| {
        s.query::<&mut Source>()
            .with::<DerivedVal>()
            .for_each(|mut v| v.0 += 1);
    });
    let phrases = [
        "a query that reads `DerivedVal` and writes `Source` is refused",
        "then write `Source` in a second query that does not read `DerivedVal`",
    ];
    names_both(&found, &phrases).unwrap();
    let dropped = sources_after(|s, _| s.query::<&mut Source>().for_each(|mut v| v.0 += 1));
    assert_eq!(dropped, [11, 21, 31]);
    #[cfg(debug_assertions)]
    assert_eq!(as_refused(true), dropped);
}

/// A `without` filter there is told the query writes nothing and to remove it;
/// run as written, the refused query writes no row, as removing it does. So is
/// one whose terms read the column too, which a read of its own first does not
/// help.
#[test]
fn a_without_filter_through_the_fallback_is_told_the_query_writes_nothing() {
    let phrases = [
        "`.without::<DerivedVal>()` is refused",
        "it writes nothing",
        "remove the query",
    ];
    let alone = refusal(|s, _| {
        s.query::<&mut Source>()
            .without::<DerivedVal>()
            .for_each(|mut v| v.0 += 1);
    });
    let read_too = refusal(|s, _| {
        s.query::<(&mut Source, Option<&DerivedVal>)>()
            .without::<DerivedVal>()
            .for_each(|(mut v, _)| v.0 += 1);
    });
    for found in [alone, read_too] {
        names_both(&found, &phrases).unwrap();
        assert!(!found.unwrap().contains("in a second query"));
    }
    let removed = sources_after(|_, _| {});
    assert_eq!(removed, [10, 20, 30]);
    #[cfg(debug_assertions)]
    assert_eq!(as_refused(false), removed);
}

/// The refused query of the two tests above, `with` or `without` the column read
/// through the fallback, run with its holds unchecked.
#[cfg(debug_assertions)]
fn as_refused(with: bool) -> Vec<u32> {
    sources_after(|s, _| {
        // SAFETY: the query reads no row of the column it writes.
        unsafe { s.work().inject_unsound(Fault::NoQueryHoldCheck) };
        let q = s.query::<&mut Source>();
        match with {
            true => q.with::<DerivedVal>().for_each(|mut v| v.0 += 1),
            false => q.without::<DerivedVal>().for_each(|mut v| v.0 += 1),
        }
    })
}

/// A query that writes every row of the source (a dense run) meets a query of
/// the column read through it, in either order: the refusal says to end the
/// first, and suggests no filter, which no filter could follow here. Ended
/// first, the read and then the same write run. With its holds unchecked the
/// refused code is refused still, by the same row and before the read reaches
/// a row: a slice is the store's own reference for the whole of its call, and
/// no fault lets a second hold meet it. What it meant is what it writes with
/// the write made by rows, whose guards the unchecked run can keep apart.
#[test]
fn a_hold_on_every_row_is_told_to_end_the_first() {
    let dense = |s: &Store, filtered: bool| {
        s.query::<&mut Source>().for_each_run(|_, rows| {
            match filtered {
                true => s.query::<&DerivedVal>().without::<Tag>().for_each(|_| {}),
                false => s.query::<&DerivedVal>().for_each(|_| {}),
            }
            rows.iter_mut().for_each(|v| v.0 += 1);
        })
    };
    let phrases = [
        "meets another hold of `Source`",
        "end the first before the second begins",
    ];
    for filtered in [false, true] {
        let found = refusal(|s, _| dense(s, filtered));
        names_both(&found, &phrases).unwrap();
        assert!(!found.unwrap().contains(".without::<"));
    }
    let reversed = refusal(|s, _| {
        s.query::<&DerivedVal>().for_each(|_| {
            s.query::<&mut Source>().for_each_run(|_, _| {});
        });
    });
    names_both(&reversed, &phrases).unwrap();
    let ended = sources_after(|s, _| {
        s.query::<&DerivedVal>().for_each(|_| {});
        s.query::<&mut Source>().for_each_run(|_, rows| {
            rows.iter_mut().for_each(|v| v.0 += 1);
        });
    });
    assert_eq!(ended, [11, 21, 31]);
    #[cfg(debug_assertions)]
    {
        for filtered in [false, true] {
            let found = refusal(|s, _| {
                // SAFETY: no guard is dereferenced under the fault.
                unsafe { s.work().inject_unsound(Fault::NoQueryHoldCheck) };
                dense(s, filtered)
            });
            names_both(&found, &phrases).unwrap();
        }
        let by_rows = sources_after(|s, _| {
            // SAFETY: each row's guard is dereferenced after the inner query,
            // whose items are dropped, has ended.
            unsafe { s.work().inject_unsound(Fault::NoQueryHoldCheck) };
            s.query::<&mut Source>().for_each(|mut v| {
                s.query::<&DerivedVal>().for_each(|_| {});
                v.0 += 1;
            })
        });
        assert_eq!(by_rows, ended);
    }
    // Two row queries: the same advice, though a filter parts them.
    let two = refusal(|s, _| {
        s.query::<(&mut Source, &Tag)>().for_each(|_| {
            s.query::<&DerivedVal>().for_each(|_| {});
        });
    });
    names_both(&two, &phrases).unwrap();
    assert!(!two.unwrap().contains(".without::<"));
    let parted = refusal(|s, _| {
        s.query::<(&mut Source, &Tag)>().for_each(|_| {
            s.query::<&DerivedVal>().without::<Tag>().for_each(|_| {});
        });
    });
    assert_eq!(parted, None);
}

/// A query that reads the source and the column read through it holds the
/// source for both, whichever term comes first: a write of the source's row
/// inside it is refused naming both columns, in either order.
#[test]
fn a_hold_another_term_took_records_the_fallback_in_every_order() {
    let phrases = ["`Source` of entity 0v0 cannot be written while `DerivedVal` is read"];
    let first = refusal(|s, [e0, ..]| {
        s.query::<(&Source, &DerivedVal)>()
            .for_each_entity(|e, _| drop(s.get_mut::<Source>(e).filter(|_| e == e0)));
    });
    let second = refusal(|s, [e0, ..]| {
        s.query::<(&DerivedVal, &Source)>()
            .for_each_entity(|e, _| drop(s.get_mut::<Source>(e).filter(|_| e == e0)));
    });
    let filtered = refusal(|s, [e0, ..]| {
        s.query::<&Source>()
            .with::<DerivedVal>()
            .for_each_entity(|e, _| drop(s.get_mut::<Source>(e).filter(|_| e == e0)));
    });
    for found in [first, second, filtered] {
        names_both(&found, &phrases).unwrap();
    }
}

/// Pages, and a development watch, of the column read through the fallback,
/// while the source is written: refused naming both, and told to end the write,
/// after which they read.
#[test]
fn a_read_of_every_row_through_the_fallback_names_both_columns() {
    let phrases = [
        "`DerivedVal` cannot be read whole while `Source` is written",
        "end the write",
    ];
    let by_pages = refusal(|s, [e0, ..]| {
        let _write = s.get_mut::<Source>(e0);
        drop(s.pages::<DerivedVal>());
    });
    names_both(&by_pages, &phrases).unwrap();
    let in_a_query = refusal(|s, _| {
        s.query::<&mut Source>()
            .for_each(|_| drop(s.pages::<DerivedVal>()));
    });
    names_both(&in_a_query, &phrases).unwrap();
    #[cfg(debug_assertions)]
    {
        let by_a_watch = refusal(|s, [e0, ..]| {
            let _write = s.get_mut::<Source>(e0);
            let slot = s.slot::<DerivedVal>();
            s.column_encoded(slot, e0.index, std::panic::Location::caller());
        });
        names_both(&by_a_watch, &phrases).unwrap();
    }
    let ended = refusal(|s, [e0, ..]| {
        drop(s.get_mut::<Source>(e0));
        let pages = s.pages::<DerivedVal>();
        assert_eq!(pages.len(), 1);
    });
    assert_eq!(ended, None);
}

/// The checks above refuse the sentences this change replaced: the one that told
/// a `without` filter to drop it, and the one that named `Source` alone.
#[test]
fn seeded_the_replaced_sentences_are_refused() {
    let filter = "the query at a.rs:1 writes `Source` and filters on `DerivedVal`, which \
                  falls back to `Source` where it has no row of its own, so every row the \
                  query writes is a row of `DerivedVal`: `.with::<DerivedVal>()` keeps them \
                  all and `.without::<DerivedVal>()` none, so drop the filter";
    let without = ["`.without::<DerivedVal>()` is refused", "remove the query"];
    assert!(names_both(&Some(filter.into()), &without).is_err());
    let pages = "`Source` is written by the borrow at a.rs:1, so it cannot be read by pages \
                 at a.rs:2: end the write first";
    let whole = ["cannot be read whole while `Source` is written"];
    assert!(names_both(&Some(pages.into()), &whole)
        .unwrap_err()
        .contains("names one column"));
}

/// A query's words inspected count every presence word it reads: on a page
/// where both columns are allocated, the coverage scan reads each word of both
/// pages, and a page whose own rows do not cover the fallback's reads both in
/// every word it matches. A wasm32 build makes no scan and reads both.
#[test]
#[cfg(debug_assertions)]
fn the_coverage_scan_is_counted_as_words_inspected() {
    let counted = |own_every: bool| {
        let mut s = store(512);
        for i in 0..512u32 {
            let e = s.spawn(Source(i));
            if own_every || i % 2 == 0 {
                s.insert(e, DerivedVal(i));
            }
        }
        s.work().reset();
        s.query::<&DerivedVal>().for_each(|_| {});
        s.work().counters().words_inspected()
    };
    // Covered: 8 words of each page scanned, then 8 matched from the own page.
    // Not covered: the same scan, then 8 matched from each page. On wasm32,
    // which scans nothing, both match 8 words from each page.
    let (covered, mixed) = match cfg!(target_arch = "wasm32") {
        true => (16, 16),
        false => (8 + 8 + 8, 8 + 8 + 16),
    };
    assert_eq!(counted(true), covered);
    assert_eq!(counted(false), mixed);
    // No own page: the fallback's words alone, and no scan.
    let mut s = store(512);
    for i in 0..512 {
        s.spawn(Source(i));
    }
    s.work().reset();
    s.query::<&DerivedVal>().for_each(|_| {});
    assert_eq!(s.work().counters().words_inspected(), 8);
}
