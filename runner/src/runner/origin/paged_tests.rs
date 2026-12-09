//! A paged collection's pages through the runner's answers: a page's answer at the head
//! already shown fits (a retry after a relaunch, or a page a window read first), an exact
//! page keeps `current` whether or not more pages come, a reload's final answer clears it
//! until its read, a one-row edit or an ordered insertion is applied in place with no read
//! and two row copies at any window size (its publication lists each row shown once), and
//! a page off the window publishes nothing. Each check runs once with its seed.

use super::*;
use crate::runner::committed_tests::{collecting_from, collection, Collected};

fn contract(served: bool) -> String {
    let order = if served { "order served" } else { "order (id)" };
    format!(
        r#"shape Product
  id: number
  title: string
source products() as shape Product[]
  url "https://products.example/items"
collection items: Product key id from products()
  {order}
component Products
  view
    column
      list virtualized=true height=384 estimated-item-height=48
        for item in items
          row height=48
            text item.title
"#
    )
}

fn head(seq: u64) -> Head {
    Head { seq, last_op: None }
}

fn row(k: u32, title: &str) -> Value {
    Value::record(vec![Value::Number(k.into()), Value::str(title)])
}

fn rows(keys: impl IntoIterator<Item = u32>) -> Vec<Value> {
    keys.into_iter().map(|k| row(k, &format!("P{k}"))).collect()
}

/// A paged collection with a window of `limit` rows, opened at `seq`, its first window
/// holding `shown`.
fn opened(
    served: bool,
    limit: usize,
    seq: u64,
    shown: Vec<Value>,
    seed: PageSeed,
) -> Runner<Collected> {
    let mut r = collecting_from(
        &contract(served),
        |_, _| None,
        Draws::Live(Box::new(|| [7; 16])),
    );
    let state = collection(&mut r);
    state.set_page_links(Some(&PageLinks::PAGED));
    if served {
        state.set_window_links(Some(&WindowLinks::EXTENDED));
    }
    state.set_limit(limit);
    state.page_seed = seed;
    r.origin_answer(OriginAnswer::Opened(Ok(head(seq))))
        .unwrap();
    window(&mut r, seq, shown);
    r
}

fn window(r: &mut Runner<Collected>, seq: u64, shown: Vec<Value>) {
    let (read, _) = collection(r).live_read().expect("a read is live");
    let rows = Ok((head(seq), shown));
    r.origin_answer(OriginAnswer::Window { read, rows })
        .unwrap();
}

/// One page released and committed at `seq`; an answer that does not fit is the error.
fn page(r: &mut Runner<Collected>, seq: u64, more: bool, rows: Vec<Value>) -> Result<(), String> {
    r.origin_answer(OriginAnswer::Sourced).unwrap();
    let answer = OriginAnswer::Paged {
        head: head(seq),
        more,
        rows,
    };
    collection(r).fits(&answer).map_err(str::to_owned)?;
    r.origin_answer(answer).unwrap();
    Ok(())
}

fn flag(r: &mut Runner<Collected>, slot: fn(&Declaration) -> SlotsId) -> bool {
    let slot = slot(collection(r).declaration());
    r.slots[slot.0 as usize] == Value::Bool(true)
}

fn failed(r: &mut Runner<Collected>) -> bool {
    let slot = collection(r).declaration().failure;
    !matches!(r.slots[slot.0 as usize], Value::Option(None))
}

fn shown(r: &mut Runner<Collected>) -> Vec<u32> {
    let slot = collection(r).window_slot();
    let Value::List(items) = &r.slots[slot.0 as usize] else {
        panic!("a list");
    };
    (items.iter())
        .map(|row| match row {
            Value::Record(fields) => fields[0].as_number().unwrap() as u32,
            _ => panic!("a row"),
        })
        .collect()
}

/// The load settled with no read: not pending, current, no failure, nothing asked.
fn settled(r: &mut Runner<Collected>, reads: usize, when: &str) -> Result<(), String> {
    let state = collection(r);
    let (live, counted) = (state.live_read().is_some(), state.counts().reads);
    match (flag(r, |d| d.pending), flag(r, |d| d.current), failed(r)) {
        (false, true, false) if !live && counted == reads => Ok(()),
        other => Err(format!(
            "{when}: (pending, current, failed) = {other:?}, read live {live}, {counted} reads"
        )),
    }
}

/// Check 5: a page's answer at the head shown fits and settles, after a relaunch over a
/// complete load, over page one of an incomplete one, and after a window read it first.
fn head_shown(seed: PageSeed) -> Result<(), String> {
    for served in [true, false] {
        // (a) A relaunch over a complete one-page load: its page one is a retry.
        let mut r = opened(served, 16, 2, rows(1..=3), seed);
        page(&mut r, 2, false, rows(1..=3))?;
        settled(&mut r, 1, "a relaunch over a complete load")?;
        // (b) A relaunch over page one of a load: page one again, then page two.
        let mut r = opened(served, 16, 1, rows(1..=3), seed);
        page(&mut r, 1, true, rows(1..=3))?;
        if !flag(&mut r, |d| d.pending) || !collection(&mut r).ask_is_out() {
            return Err("page one's retry did not ask page two".into());
        }
        page(&mut r, 2, false, rows(4..=5))?;
        settled(&mut r, 1, "page two after page one's retry")?;
        assert_eq!(shown(&mut r), (1..=5).collect::<Vec<_>>());
        // (c) A window read while the page is out shows it before its answer.
        let mut r = opened(served, 16, 1, rows(1..=3), seed);
        r.origin_answer(OriginAnswer::Sourced).unwrap();
        collection(&mut r).force_demand_read();
        window(&mut r, 2, rows(1..=5));
        let answer = OriginAnswer::Paged {
            head: head(2),
            more: false,
            rows: rows(4..=5),
        };
        collection(&mut r).fits(&answer).map_err(str::to_owned)?;
        r.origin_answer(answer).unwrap();
        settled(&mut r, 2, "a page a window read first")?;
    }
    Ok(())
}

#[test]
fn a_page_at_the_head_shown_fits_and_settles() {
    head_shown(PageSeed::None).unwrap();
}

#[test]
fn the_head_check_refuses_a_page_at_the_head_shown() {
    let refused = head_shown(PageSeed::StrictHead).unwrap_err();
    assert_eq!(
        refused,
        "a page's commit follows the head the collection stands at"
    );
}

/// Check 6: page one is out when the first window arrives, which is empty: `current`
/// is false until page one's answer, which fills part of the window in served order and
/// sets it; then page two's request fails: `current` stands, the rows of page one stay,
/// and the failure is shown.
fn current_stands(seed: PageSeed) -> Result<(), String> {
    let mut r = collecting_from(
        &contract(true),
        |_, _| None,
        Draws::Live(Box::new(|| [7; 16])),
    );
    let state = collection(&mut r);
    state.set_page_links(Some(&PageLinks::PAGED));
    state.set_window_links(Some(&WindowLinks::EXTENDED));
    state.page_seed = seed;
    r.origin_answer(OriginAnswer::Opened(Ok(head(0)))).unwrap();
    r.origin_answer(OriginAnswer::Sourced).unwrap();
    window(&mut r, 0, Vec::new());
    if flag(&mut r, |d| d.current) {
        return Err("current is set while page one is out over an empty window".into());
    }
    let answer = OriginAnswer::Paged {
        head: head(1),
        more: true,
        rows: rows(1..=3),
    };
    collection(&mut r).fits(&answer).map_err(str::to_owned)?;
    r.origin_answer(answer).unwrap();
    if !flag(&mut r, |d| d.current) {
        return Err("current is false after page one's exact answer".into());
    }
    let http = PortRefusal {
        code: "collection-served",
        message: "the source answered HTTP 500".into(),
        reason: "Status".into(),
    };
    r.origin_answer(OriginAnswer::Served(Err(http))).unwrap();
    if !flag(&mut r, |d| d.current) {
        return Err("current is false after page two failed over the store's window".into());
    }
    assert!(!flag(&mut r, |d| d.pending) && failed(&mut r));
    assert_eq!(shown(&mut r), vec![1, 2, 3]);
    Ok(())
}

#[test]
fn an_exact_page_keeps_current_when_the_next_page_fails() {
    current_stands(PageSeed::None).unwrap();
}

#[test]
fn the_current_check_refuses_a_page_answer_that_does_not_restore_current() {
    let refused = current_stands(PageSeed::Strands).unwrap_err();
    assert_eq!(refused, "current is false after page one's exact answer");
}

/// Check 4: a reload over a window shown stages a page (no rows shown change), and its
/// final page answers by head: `current` is false while the read is out, and true once
/// the read shows the reload's rows.
fn reload_reads(seed: PageSeed) -> Result<(), String> {
    let mut r = opened(true, 16, 1, rows(1..=3), seed);
    page(&mut r, 2, true, Vec::new())?;
    if !flag(&mut r, |d| d.current) {
        return Err("a staged page of the reload cleared current".into());
    }
    r.origin_answer(OriginAnswer::Sourced).unwrap();
    r.origin_answer(OriginAnswer::Served(Ok(head(3)))).unwrap();
    if collection(&mut r).live_read().is_none() {
        return Err("the reload's final page asked no read".into());
    }
    if flag(&mut r, |d| d.current) {
        return Err("current is true while the reload's read is out".into());
    }
    window(&mut r, 3, rows(4..=5));
    assert_eq!(shown(&mut r), vec![4, 5]);
    settled(&mut r, 2, "the reload's read")
}

#[test]
fn a_reload_clears_current_until_its_read_shows_it() {
    reload_reads(PageSeed::None).unwrap();
}

#[test]
fn the_reload_check_refuses_a_final_answer_that_keeps_current() {
    let refused = reload_reads(PageSeed::KeepsCurrent).unwrap_err();
    assert_eq!(refused, "current is true while the reload's read is out");
}

/// The work of one page over a full window of `limit` rows.
fn one_page(served: bool, limit: usize, page_rows: Vec<Value>, seed: PageSeed) -> OriginCounts {
    let keys = (1..=limit as u32).map(|k| 2 * k);
    let mut r = opened(served, limit, 1, rows(keys), seed);
    let before = collection(&mut r).counts();
    page(&mut r, 2, true, page_rows).unwrap();
    let after = collection(&mut r).counts();
    assert!(collection(&mut r).live_read().is_none(), "no read");
    OriginCounts {
        reads: after.reads - before.reads,
        copied: after.copied - before.copied,
        diffed: after.diffed - before.diffed,
        publications: after.publications - before.publications,
        shifts: after.shifts - before.shifts,
        ..after
    }
}

/// Check 9: a one-row edit over windows of 16 and 128 rows visits one row, reads
/// nothing, and copies the edited row twice (base and presented run) and one reference
/// to each row shown into the window's new list, which a list value requires of every
/// publication; an ordered insertion into a window that is not full moves only the rows
/// after it.
fn edits_in_place(seed: PageSeed) -> Result<(), String> {
    for served in [true, false] {
        for limit in [16, 128] {
            let counts = one_page(served, limit, vec![row(4, "edited")], seed);
            let work = (counts.reads, counts.diffed, counts.copied);
            if work != (0, 1, 2 + limit) {
                return Err(format!(
                    "a one-row edit at window {limit}: (reads, visits, copies) = {work:?}"
                ));
            }
            assert_eq!(
                counts.publications, 1,
                "the edit; its release changes nothing shown"
            );
        }
    }
    let mut r = opened(false, 16, 1, rows([2, 4, 6]), seed);
    let before = collection(&mut r).counts();
    page(&mut r, 2, false, vec![row(3, "P3")]).unwrap();
    let after = collection(&mut r).counts();
    assert_eq!(shown(&mut r), vec![2, 3, 4, 6]);
    let work = (after.reads - before.reads, after.copied - before.copied);
    if work != (0, 2 + 4) || after.shifts - before.shifts != 4 {
        return Err(format!("an ordered insertion: (reads, copies) = {work:?}"));
    }
    settled(&mut r, 1, "an ordered insertion")
}

#[test]
fn a_one_row_page_edits_the_window_in_place_at_two_sizes() {
    edits_in_place(PageSeed::None).unwrap();
}

#[test]
fn the_work_check_refuses_a_page_that_copies_the_window() {
    let refused = edits_in_place(PageSeed::Refold).unwrap_err();
    assert_eq!(
        refused,
        "a one-row edit at window 16: (reads, visits, copies) = (0, 1, 34)"
    );
}

/// Check 10: a page whose rows are all off a full window, at windows of 16 and 128 rows,
/// reads nothing and makes no publication attempt, its release included.
fn off_window(seed: PageSeed) -> Result<(), String> {
    for served in [true, false] {
        for limit in [16, 128] {
            let past = (1..=8).map(|k| 2 * limit as u32 + k);
            let counts = one_page(served, limit, rows(past), seed);
            let work = (counts.reads, counts.diffed, counts.publications);
            if work != (0, 8, 0) {
                return Err(format!(
                    "a page off window {limit}: (reads, visits, publications) = {work:?}"
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn a_page_off_the_window_publishes_nothing_at_two_sizes() {
    off_window(PageSeed::None).unwrap();
}

#[test]
fn the_publication_check_refuses_a_page_off_the_window_that_publishes() {
    let refused = off_window(PageSeed::Publishes).unwrap_err();
    assert_eq!(
        refused,
        "a page off window 16: (reads, visits, publications) = (0, 8, 2)"
    );
}
