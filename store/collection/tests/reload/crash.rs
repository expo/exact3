//! Power cuts across a reload, judged against the durability each commit asked for.
//!
//! For every prefix of the logged commits, a reopen must find one whole load: load 1 before
//! the final page's commit, load 2 from it on. When a commit's outcome is unknown the reopen
//! finds the prefix without it or with it, and both are checked. Once a commit has returned,
//! a cut can still lose every relaxed commit after the last strict one: the reopen after an
//! acknowledged staging page must recover that page's checkpoint, and after the acknowledged
//! final page, load 2. Each reopen resumes from the checkpoint it recovered, from the page
//! after it, and finishes the reload with nothing left to reclaim.

use super::{fixture::*, loads};
use exact_collection_api::Row;
use exact_store_api::MAX_BATCH_BYTES;

#[derive(Debug, Default, PartialEq)]
pub struct Cuts {
    pub reopened: usize,
    /// Reopens that resumed a reload from a page after page one.
    pub resumed: usize,
}

fn whole(entries: &Entries, order: Order, load: &[Vec<Row>]) -> Result<bool, String> {
    let pages = attach(order, Log::from_entries(order, Seed::None, entries.clone()));
    let mut keys: Vec<_> = load.iter().flatten().map(key_of).collect();
    keys.sort();
    Ok(visible(&pages) == expected(order, load) && served(entries, order)? == keys)
}

/// Reopen `entries`, resume from its checkpoint and finish the reload: the abandoned
/// attempt where its space (space 1) is the one staging, `second` otherwise.
fn finish(entries: Entries, order: Order, loads: [&[Vec<Row>]; 2]) -> Result<bool, String> {
    let abandoned = checkpoint(&entries, order).is_some_and(|saved| saved.staging == 1);
    let second = loads[usize::from(abandoned)];
    let store = Log::from_entries(order, Seed::None, entries);
    let mut pages = attach(order, store.clone());
    let saved = pages.page().unwrap().checkpoint().unwrap();
    let from = match saved.id {
        1 => 1,
        _ if saved.next => saved.page + 1,
        _ => second.len() as u32 + 1,
    };
    resume(&mut pages, 2, from, second).map_err(|why| format!("resume at {from}: {why:?}"))?;
    reclaim(&mut pages, MAX_BATCH_BYTES);
    let after = store.entries();
    if visible(&pages) != expected(order, second) || retired(&after, order) != 0 {
        return Err(format!("the reload resumed at page {from} is not whole"));
    }
    Ok(from > 1 && saved.id == 2 && saved.next)
}

pub fn cuts(order: Order, seed: Seed) -> Result<Cuts, String> {
    let store = Log::new(order, seed);
    let mut pages = attach(order, store.clone());
    let (first, second) = loads();
    load(&mut pages, 1, &first).unwrap();
    let start = store.log().len();
    // An attempt staged two pages of the same rows in another order and died; page one,
    // with other rows, restarts it in a fresh space.
    let abandoned = [&second[1], &second[2], &second[0]].map(Vec::clone);
    post(&mut pages, 2, 1, false, abandoned[0].clone()).unwrap();
    post(&mut pages, 2, 2, false, abandoned[1].clone()).unwrap();
    let loads = [&second[..], &abandoned[..]];
    load(&mut pages, 2, &second).unwrap();
    reclaim(&mut pages, MAX_BATCH_BYTES);
    let log = store.log();
    let promotion = start + 5;
    let mut cuts = Cuts::default();
    for cut in start..=log.len() {
        let present = Log::replay(&log, cut);
        let published = cut >= promotion;
        let wanted = if published { &second } else { &first };
        if !whole(&present, order, wanted)? {
            return Err(format!(
                "the reopen at reload cut {} is neither whole load",
                cut - start
            ));
        }
        cuts.resumed += usize::from(finish(present.clone(), order, loads)?);
        cuts.reopened += 1;
        if cut == start {
            continue;
        }
        let durable = Log::after_ack(&log, cut);
        if published && !whole(&durable, order, &second)? {
            return Err(format!(
                "after the promotion was acknowledged, a reopen shows load 1 (cut {})",
                cut - start
            ));
        }
        if !published {
            let saved = checkpoint(&durable, order);
            let acked = checkpoint(&present, order);
            if saved != acked {
                return Err(format!(
                    "after page {} of the reload was acknowledged, the reopen recovered {:?}",
                    acked.map_or(0, |saved| saved.page),
                    saved.map(|saved| (saved.id, saved.page)),
                ));
            }
            finish(durable, order, loads)?;
        }
    }
    Ok(cuts)
}

#[test]
fn every_crash_cut_of_a_reload_reopens_to_one_whole_load() {
    for order in ORDERS {
        let cuts = cuts(order, Seed::None).unwrap();
        println!("{order:?}: {cuts:?}");
        // Five page commits and two reclaim slices; four reopens resume past page one.
        assert_eq!(
            cuts,
            Cuts {
                reopened: 8,
                resumed: 4
            }
        );
    }
}

#[test]
fn seeded_reload_that_clears_the_prior_load_is_refused_at_a_cut() {
    for order in ORDERS {
        let failure = cuts(order, Seed::ClearAtFirstPage).unwrap_err();
        assert_eq!(failure, "the reopen at reload cut 1 is neither whole load");
        println!("{order:?}: {failure}");
    }
}

#[test]
fn seeded_relaxed_promotion_is_refused_after_its_acknowledgement() {
    for order in ORDERS {
        let failure = cuts(order, Seed::RelaxedPromotion).unwrap_err();
        assert_eq!(
            failure,
            "after the promotion was acknowledged, a reopen shows load 1 (cut 5)"
        );
        println!("{order:?}: {failure}");
    }
}

#[test]
fn seeded_relaxed_staging_is_refused_after_its_acknowledgement() {
    for order in ORDERS {
        let failure = cuts(order, Seed::RelaxedStaging).unwrap_err();
        assert_eq!(
            failure,
            "after page 1 of the reload was acknowledged, the reopen recovered Some((1, 3))"
        );
        println!("{order:?}: {failure}");
    }
}
