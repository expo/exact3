//! The paging checks of `tests/served_paging.rs`, each run on an engine with its seed:
//! a repeated next place followed, the next page asked before its predecessor's commit,
//! every row of the load handed to the window with each page, the request URL committed
//! as the cursor, the first URL held as followed as written, and a reload's staged page
//! shown. Each check refuses its
//! seed, for the seed's own reason.
use super::PageSeed;
use crate as engine;

#[path = "../tests/served_paging/harness.rs"]
mod harness;
use harness::*;

fn seeded(seed: PageSeed) -> impl Fn(&mut engine::Collecting) {
    move |engine| {
        let served = engine.served.as_mut().expect("a served collection");
        let slot = served.paging.as_mut().expect("a paged collection");
        slot.state_mut().seed = seed;
    }
}

#[test]
fn the_repeated_place_check_refuses_a_loop_that_follows_one_again() {
    for next in [Next::Cursor, Next::Link] {
        repeated_place(next, &seeded(PageSeed::None)).unwrap();
        let refused = repeated_place(next, &seeded(PageSeed::RepeatedCursor)).unwrap_err();
        assert!(refused.contains("not pages 1 and 2"), "{next:?}: {refused}");
    }
}

#[test]
fn the_single_flight_check_refuses_a_page_asked_before_its_predecessor_commits() {
    five_pages(Next::Cursor, false, &seeded(PageSeed::None)).unwrap();
    let refused = five_pages(Next::Cursor, false, &seeded(PageSeed::AskBeforeCommit));
    let refused = refused.unwrap_err();
    assert!(
        refused.contains("2 requests and commits were out at once"),
        "{refused}"
    );
}

#[test]
fn the_window_law_refuses_a_page_that_hands_the_window_the_whole_load() {
    for selection in [(Next::Cursor, false), (Next::Link, true)] {
        off_window_law(2, 150, selection, &seeded(PageSeed::None)).unwrap();
        let refused = off_window_law(2, 150, selection, &seeded(PageSeed::WholeLoad));
        let refused = refused.err().unwrap();
        assert!(
            refused.contains("300 rows visited"),
            "{selection:?}: {refused}"
        );
    }
}

#[test]
fn the_opaque_cursor_check_refuses_a_commit_of_the_encoded_request_url() {
    opaque_cursor(&seeded(PageSeed::None)).unwrap();
    let refused = opaque_cursor(&seeded(PageSeed::EncodedToken)).unwrap_err();
    assert!(
        refused.starts_with("the writer was given tokens"),
        "{refused}"
    );
}

#[test]
fn the_respelled_first_url_check_refuses_a_loop_that_holds_it_as_written() {
    respelled_first_link(&seeded(PageSeed::None)).unwrap();
    let refused = respelled_first_link(&seeded(PageSeed::RawFirstUrl)).unwrap_err();
    assert!(refused.ends_with("after page 1"), "{refused}");
}

#[test]
fn the_reload_check_refuses_a_staged_page_shown_before_the_final_page() {
    reload_replaces_rows(&seeded(PageSeed::None)).unwrap();
    let refused = reload_replaces_rows(&seeded(PageSeed::ShowStaged)).unwrap_err();
    assert_eq!(refused, "the reload's page 1 changed the rows shown");
}

#[test]
fn a_development_host_resolves_the_page_loop_from_a_paged_envelope() {
    use exact_engine_api::Engine;
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/paged_served.contract"
    );
    let (_dir, app) =
        crate::development_tests::compiled_from(&std::fs::read_to_string(path).unwrap());
    let mut engine = crate::development_tests::mapped(&app);
    engine.open("/").unwrap();
    assert!(engine.page_counts().is_some(), "the page loop is selected");
    let work = engine.take_work();
    let urls: Vec<_> = work.iter().map(|work| work.url.as_str()).collect();
    assert_eq!(urls, ["https://products.example/items"]);
}
