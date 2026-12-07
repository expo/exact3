//! A reload of a complete load stages beside it and publishes at its final page: until
//! then every read shows the complete load whole, and a reload refused or abandoned before
//! its final page leaves it as it was, across a relaunch. The seed wipes the stored rows
//! when a page is refused and answers the refusal it would have had, so the rows read
//! after a reopen are what the check refuses.
use super::*;

impl<D: StoreDirectory> PagedWriter<'_, D> {
    /// The seed: drop every stored record, durably.
    pub(crate) fn wipe(&mut self) {
        let pages = self.pages.take().expect("an open writer");
        let mut store = pages.into_store();
        let deletes: Vec<_> = (records(&store).into_iter())
            .map(|(key, _)| Operation::Delete(key))
            .collect();
        (store.commit(&Batch::new(deletes).unwrap(), Durability::Strict)).unwrap();
        let prepared = self.admitted.prepare_open(&store).unwrap();
        self.pages = Some(prepared.attach(store));
    }
}

fn check(writer: &mut PagedWriter<'_, impl StoreDirectory>, want: &[Row], when: &str) -> Res {
    match visible(writer) == want {
        true => Ok(()),
        false => Err(format!("{when} changed the rows read")),
    }
}

type Res = Result<(), String>;

/// Load two pages; reload with an edited row (0), a new row (6) and an omitted row (5),
/// refuse its page 3 and abandon it; reload again to its final page.
fn reload_replaces_the_complete_load_at_its_final_page(wipe: bool) -> Res {
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection(KEY_ORDER).id],
        }],
        collections: &[collection(KEY_ORDER)],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    writer.wipe_on_refusal = wipe;
    let first = (writer.post_page(request(None, 1, false, rows(0..3, false)))).unwrap();
    let rest = request(Some(first.load_id), 2, true, rows(3..6, false));
    writer.post_page(rest).unwrap();
    let loaded = rows(0..6, false);
    check(&mut writer, &loaded, "the first load")?;
    let page_one = [vec![row(0, true)], rows(1..3, false)].concat();
    let page_two = [rows(3..5, false), vec![row(6, false)]].concat();
    let one = writer.post_page(request(None, 1, false, page_one.clone()));
    let one = one.map_err(|why| format!("a reload's first page was refused: {why:?}"))?;
    check(&mut writer, &loaded, "the reload's first page")?;
    if one.load_id != first.load_id + 1 {
        return Err(format!("the reload took load {}", one.load_id));
    }
    let two = request(Some(one.load_id), 2, false, page_two.clone());
    writer.post_page(two).map_err(|why| format!("{why:?}"))?;
    check(&mut writer, &loaded, "the reload's second page")?;
    let stray = request(Some(one.load_id + 1), 3, true, vec![row(7, false)]);
    match writer.post_page(stray) {
        Err(PageRefusal::Store(Refusal::StatePrecondition)) => {}
        other => return Err(format!("a page 3 naming another load answered {other:?}")),
    }
    writer.close().unwrap();
    // The stored rows, read whole after a reopen: the refused page and the abandoned
    // reload left the complete load as it was.
    let mut writer = launch(&dir, &path, &schema);
    check(&mut writer, &loaded, "a refused page 3, after a reopen,")?;
    let one = (writer.post_page(request(None, 1, false, page_one))).unwrap();
    writer
        .post_page(request(Some(one.load_id), 2, false, page_two))
        .unwrap();
    check(&mut writer, &loaded, "a restarted reload")?;
    let last = request(Some(one.load_id), 3, true, vec![row(7, false)]);
    let done = writer.post_page(last).unwrap();
    assert_eq!((done.page, done.final_page), (3, true));
    let reloaded = [vec![row(0, true)], rows(1..5, false), rows(6..8, false)].concat();
    if visible(&mut writer) != reloaded {
        return Err("the final page did not publish the reload whole".into());
    }
    let mut slices = 0;
    while writer.maintain().unwrap() {
        slices += 1;
        assert!(slices < 64, "reclaim ends");
    }
    writer.close().unwrap();
    let mut relaunched = launch(&dir, &path, &schema);
    assert_eq!(visible(&mut relaunched), reloaded);
    Ok(())
}

#[test]
fn a_reload_replaces_the_complete_load_whole_and_only_at_its_final_page() {
    reload_replaces_the_complete_load_at_its_final_page(false).unwrap();
}

#[test]
fn the_reload_check_refuses_a_refused_page_that_wipes_the_stored_rows() {
    let refused = reload_replaces_the_complete_load_at_its_final_page(true).unwrap_err();
    assert_eq!(
        refused,
        "a refused page 3, after a reopen, changed the rows read"
    );
}

/// A relaunch over an unfinished reload posts its staged pages again with the same rows:
/// each is acknowledged at the head the store holds, nothing is committed, and the next
/// page completes the reload.
#[test]
fn a_relaunched_reload_acknowledges_its_staged_pages_at_the_held_head() {
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection(KEY_ORDER).id],
        }],
        collections: &[collection(KEY_ORDER)],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    let first = (writer.post_page(request(None, 1, false, rows(0..3, false)))).unwrap();
    let rest = request(Some(first.load_id), 2, true, rows(3..6, false));
    writer.post_page(rest).unwrap();
    let one = request(None, 1, false, rows(0..3, true));
    let staged = writer.post_page(one.clone()).unwrap();
    let two = request(Some(staged.load_id), 2, false, rows(3..5, true));
    let held = writer.post_page(two.clone()).unwrap().head;
    writer.close().unwrap();
    let mut writer = launch(&dir, &path, &schema);
    let writes = dir.counts().strict;
    let again = writer.post_page(one).unwrap();
    let answered = (again.head, again.load_id, again.page, again.final_page);
    assert_eq!(answered, (held, staged.load_id, 1, false));
    assert_eq!(writer.post_page(two).unwrap().head, held);
    assert_eq!(dir.counts().strict, writes, "a late page committed");
    assert_eq!(visible(&mut writer), rows(0..6, false));
    let last = request(Some(staged.load_id), 3, true, vec![row(7, true)]);
    let done = writer.post_page(last).unwrap();
    assert_eq!(done.head.seq, held.seq + 1);
    let reloaded = [rows(0..5, true), vec![row(7, true)]].concat();
    assert_eq!(visible(&mut writer), reloaded);
}

/// A complete one-page load whose page one, posted again after a relaunch with the same
/// rows, now names a next page: that is the next load's first page, not a retry of the
/// complete one, and its page two publishes both pages.
fn a_page_one_that_names_a_next_page(seed: load::AdmitSeed) {
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection(KEY_ORDER).id],
        }],
        collections: &[collection(KEY_ORDER)],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    let only = writer.post_page(request(None, 1, true, rows(0..3, false)));
    let only = only.unwrap();
    assert!(only.final_page);
    writer.close().unwrap();
    let mut writer = launch(&dir, &path, &schema);
    writer.admit_seed = seed;
    let one = writer.post_page(request(None, 1, false, rows(0..3, false)));
    let one = one.unwrap();
    let answered = (one.load_id, one.page, one.final_page);
    assert_eq!(
        answered,
        (only.load_id + 1, 1, false),
        "the page was taken as a retry"
    );
    assert_eq!(visible(&mut writer), rows(0..3, false));
    let two = writer.post_page(request(Some(one.load_id), 2, true, rows(3..5, false)));
    let two = two.unwrap();
    assert_eq!(
        (two.load_id, two.page, two.final_page),
        (one.load_id, 2, true)
    );
    assert_eq!(visible(&mut writer), rows(0..5, false));
    writer.close().unwrap();
    assert_eq!(
        visible(&mut launch(&dir, &path, &schema)),
        rows(0..5, false)
    );
}

#[test]
fn a_complete_page_one_that_now_names_a_next_page_starts_the_next_load() {
    a_page_one_that_names_a_next_page(load::AdmitSeed::None);
}

#[test]
#[should_panic(expected = "the page was taken as a retry")]
fn the_next_load_check_refuses_a_page_one_retried_by_its_rows_alone() {
    a_page_one_that_names_a_next_page(load::AdmitSeed::RetryByRows);
}

/// A relaunch over a reload that staged three pages posts them again unchanged: each is
/// acknowledged at the held head with nothing written, the complete load stays read,
/// and the final page four publishes the reload.
fn three_staged_pages_posted_again(seed: load::AdmitSeed) {
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection(KEY_ORDER).id],
        }],
        collections: &[collection(KEY_ORDER)],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    let first = writer.post_page(request(None, 1, true, rows(0..2, false)));
    assert!(first.unwrap().final_page);
    let pages = [rows(0..2, true), rows(2..4, true), rows(4..6, true)];
    let one = request(None, 1, false, pages[0].clone());
    let staged = writer.post_page(one.clone()).unwrap();
    let mut posted = vec![one];
    let mut held = staged.head;
    for (at, rows) in (2..).zip(&pages[1..]) {
        let page = request(Some(staged.load_id), at, false, rows.clone());
        held = writer.post_page(page.clone()).unwrap().head;
        posted.push(page);
    }
    writer.close().unwrap();
    let mut writer = launch(&dir, &path, &schema);
    writer.admit_seed = seed;
    let writes = dir.counts().strict;
    for page in posted {
        let number = page.page;
        let again = writer.post_page(page);
        let again = again.unwrap_or_else(|why| panic!("page {number} posted again: {why:?}"));
        let answered = (again.head, again.load_id, again.page, again.final_page);
        assert_eq!(answered, (held, staged.load_id, number, false));
    }
    assert_eq!(dir.counts().strict, writes, "a page posted again committed");
    assert_eq!(visible(&mut writer), rows(0..2, false));
    let last = request(Some(staged.load_id), 4, true, rows(6..7, true));
    let done = writer.post_page(last).unwrap();
    assert_eq!((done.head.seq, done.page), (held.seq + 1, 4));
    assert_eq!(visible(&mut writer), rows(0..7, true));
    writer.close().unwrap();
    assert_eq!(visible(&mut launch(&dir, &path, &schema)), rows(0..7, true));
}

#[test]
fn a_relaunched_reload_of_three_staged_pages_resumes_at_its_fourth() {
    three_staged_pages_posted_again(load::AdmitSeed::None);
}

#[test]
#[should_panic(expected = "page 2 posted again: Store(StatePrecondition)")]
fn the_resume_check_refuses_an_earlier_staged_page_refused_before_its_receipt() {
    three_staged_pages_posted_again(load::AdmitSeed::RefuseStaged);
}
