//! A paged served collection, end to end over the paged partition writer: five pages by
//! a body cursor and by `Link`, one at a time; the refusals before a commit (a cap, a
//! repeated place, another origin, a failed page) keep what was committed; a key a later
//! page repeats keeps its place; a close cancels; a reload replaces the complete load at its final page; a cursor is
//! committed as written; and
//! pages off the window read nothing, at two sizes eight times apart (W10).
use exact_engine_origin as engine;

#[path = "served_paging/harness.rs"]
mod harness;
use harness::*;

fn none(_: &mut engine::Collecting) {}

#[test]
fn five_pages_by_a_body_cursor_load_one_at_a_time() {
    five_pages(Next::Cursor, false, &none).unwrap();
    five_pages(Next::Cursor, true, &none).unwrap();
}

#[test]
fn five_pages_with_a_mapped_field_load_through_the_mapped_page_decoder() {
    for next in [Next::Cursor, Next::Link] {
        let feed = Feed::mapped(next);
        assert_eq!(
            feed.emitted,
            "exact_engine_origin::CollectionLinks::FLAT.with_mapped_fields().with_paging()"
        );
        five_pages_of(feed, false, &none).unwrap();
    }
    // The mapped page decoder after the paging entry is a selection the open refuses.
    let feed = Feed::mapped(Next::Cursor);
    let reordered = engine::CollectionLinks::FLAT
        .with_paging()
        .with_mapped_fields();
    let plan = reordered
        .decode(&feed.envelope, exact_plan::collection::Admission::Open)
        .unwrap();
    assert!(reordered.select(plan).is_err());
}

#[test]
fn five_pages_by_link_headers_load_one_at_a_time() {
    five_pages(Next::Link, false, &none).unwrap();
    five_pages(Next::Link, true, &none).unwrap();
}

#[test]
fn a_repeated_next_place_is_refused_before_its_page_commits() {
    repeated_place(Next::Cursor, &none).unwrap();
    repeated_place(Next::Link, &none).unwrap();
}

#[test]
fn a_page_past_max_pages_is_refused_before_it_commits() {
    page_cap(Next::Cursor, &none).unwrap();
    page_cap(Next::Link, &none).unwrap();
}

#[test]
fn a_failed_third_page_keeps_the_first_two() {
    failed_third(&none).unwrap();
}

#[test]
fn a_key_a_later_page_repeats_keeps_its_served_place() {
    repeated_key_in_place(&none).unwrap();
}

#[test]
fn close_cancels_the_page_out_and_asks_nothing_more() {
    close_cancels(&none).unwrap();
}

#[test]
fn a_reload_replaces_the_complete_load_only_at_its_final_page() {
    reload_replaces_rows(&none).unwrap();
}

#[test]
fn a_body_cursor_is_committed_as_written_and_asked_encoded() {
    opaque_cursor(&none).unwrap();
}

#[test]
fn a_link_back_to_a_respelled_first_url_is_refused_before_page_one_commits() {
    respelled_first_link(&none).unwrap();
}

#[test]
fn pages_off_the_window_read_nothing_at_two_sizes() {
    for selection in [
        (Next::Cursor, false),
        (Next::Cursor, true),
        (Next::Link, false),
        (Next::Link, true),
    ] {
        // The rows loaded before the last page, eightfold apart: its work is its own rows.
        let few = off_window_law(2, 150, selection, &none).unwrap();
        let many = off_window_law(16, 150, selection, &none).unwrap();
        assert_eq!((few.reads, few.diffed), (0, 150), "{selection:?}");
        assert_eq!((many.reads, many.diffed), (0, 150), "{selection:?}");
        // The page's own rows, eightfold apart: one visit a row.
        let large = off_window_law(2, 1200, selection, &none).unwrap();
        assert_eq!((large.reads, large.diffed), (0, 1200), "{selection:?}");
    }
}

#[test]
fn a_paged_envelope_emits_and_opens_only_with_the_page_loop() {
    let feed = Feed::new(Next::Cursor, 50, false);
    assert_eq!(
        feed.emitted,
        "exact_engine_origin::CollectionLinks::FLAT.with_paging()"
    );
    let served = Feed::new(Next::Link, 50, true);
    assert_eq!(
        served.emitted,
        "exact_engine_origin::CollectionLinks::FLAT.with_served_order().with_paging()"
    );
    let flat = engine::CollectionLinks::FLAT;
    assert!(flat
        .decode(&feed.envelope, exact_plan::collection::Admission::Open)
        .is_err());
    assert!(feed
        .links
        .decode(&feed.envelope, exact_plan::collection::Admission::Open)
        .is_ok());
}
