//! A row a scroll reveals settles as one an action reveals: its carried columns'
//! journal, and the extent its own state gives it.
use super::*;

fn boot(source: &str) -> Session {
    let plan = contract::compile(source).unwrap();
    let mut s = crate::boot(&plan, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
    drain(&mut s);
    s
}

fn drain(s: &mut Session) {
    while let Some(revision) = s.take_revision() {
        s.acknowledge(revision.epoch).unwrap();
    }
}

fn settle(s: &mut Session, id: SlotId, mut at: f64) {
    for _ in 0..10 {
        let f = s.report_window(id, at).unwrap();
        drain(s);
        if f.measured && f.offset == at {
            return;
        }
        at = f.offset;
    }
    panic!("rows did not settle");
}

const INVALID: &str = "invalid tabIndex value; unset";

fn invalid_lines(s: &Session) -> usize {
    s.journal().iter().filter(|l| *l == INVALID).count()
}

/// Rows from the fiftieth on carry `bad` as their tab index. Revealed by a scroll after
/// `spoil`, or spoiled by the action while mounted, each turn journals the unset once.
#[test]
fn a_scroll_and_an_action_journal_a_revealed_invalid_column_alike() {
    let source = r#"component App
  state bad = 3
  action spoil
    bad = 3.5
  view
    column
      list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="window"
        for i in range(100) key=i
          view height=24 tabindex=(i >= 50 ? bad : 3) testId=`row-${i}`
"#;
    let mut scrolled = boot(source);
    let id = scrolled.target("window").unwrap();
    settle(&mut scrolled, id, 0.);
    scrolled.action(exact_plan::ActionsId(0), &[]).unwrap();
    drain(&mut scrolled);
    let before = invalid_lines(&scrolled);
    assert!(scrolled.target("row-50").is_none());
    settle(&mut scrolled, id, 1200.);
    assert!(scrolled.target("row-50").is_some());
    assert_eq!(invalid_lines(&scrolled), before + 1, "a scroll's reveal");

    let mut acted = boot(source);
    let id = acted.target("window").unwrap();
    settle(&mut acted, id, 1200.);
    let before = invalid_lines(&acted);
    acted.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert_eq!(invalid_lines(&acted), before + 1, "an action's edit");
}

/// A row its own state grows from 24 px to 48 px: the next
/// report measures it and the list scrolls to its new end. A row measured at nothing is
/// not mounted, so no control of its own can write its state until it is.
#[test]
fn a_row_state_write_settles_at_the_rows_new_height() {
    let mut s = boot(
        r#"component App
  view
    column
      list listStyle="none" virtualized=true estimated-item-height=30 height=48 width=120 testId="window"
        for i in range(4) key=i
          Row(i=i)

component Row
  props
    i: number
  state tall = false
  action grow
    tall = true
  view
    column
      button aria-label="Grow" height=24 press=grow testId=`grow-${i}`
      if tall
        view height=24
"#,
    );
    let id = s.target("window").unwrap();
    settle(&mut s, id, 0.);
    assert_eq!(s.window_position(id), Some((0., 48.)));
    let grow = s.target("grow-1").unwrap();
    s.dispatch(grow, EventKind::Press, None).unwrap();
    drain(&mut s);
    settle(&mut s, id, 0.);
    assert_eq!(s.window_position(id), Some((0., 72.)));
    settle(&mut s, id, 72.);
    assert_eq!(s.window_position(id), Some((72., 72.)));
}

/// Rows read one of 64 cells in turn, in a window a keyed group holds, so the forest
/// keeps it. After a short and a long scroll history, one row's scroll
/// compares the same cells to stage its subscriptions: the mounted rows' and those whose
/// measurement came or went, never the whole history. The seed compares every measured
/// cell, and the history shows in its count.
#[test]
fn a_scroll_stages_subscriptions_from_its_own_changes() {
    const CELLS: usize = 64;
    let mut source = String::from("component App\n");
    for c in 0..CELLS {
        source.push_str(&format!("  state c{c} = \"c\"\n"));
    }
    fn pick(lo: usize, hi: usize) -> String {
        match hi - lo {
            1 => format!("c{lo}"),
            _ => {
                let mid = (lo + hi) / 2;
                let (a, b) = (pick(lo, mid), pick(mid, hi));
                format!("(i % {CELLS} < {mid} ? {a} : {b})")
            }
        }
    }
    let pick = pick(0, CELLS);
    source.push_str(&format!(
        "  view\n    column\n      for group in [1] key=group\n        list listStyle=\"none\" virtualized=true estimated-item-height=24 height=96 width=120 testId=\"window\"\n          for i in range(1024) key=i\n            view height=24 testId={pick}\n"
    ));
    let cells = |seed: bool, history: usize| {
        let mut s = boot(&source);
        s.state
            .as_mut()
            .unwrap()
            .region
            .as_mut()
            .unwrap()
            .program
            .downcast_mut::<forest::Payload>()
            .unwrap()
            .windows
            .scan_measured = seed;
        let id = s.target("window").unwrap();
        for at in 0..history {
            settle(&mut s, id, (at * 96) as f64);
        }
        let before = s.core().table_work().read().port_subscriber_cells;
        let at = s.window_position(id).unwrap().0 + 24.;
        settle(&mut s, id, at);
        s.core().table_work().read().port_subscriber_cells - before
    };
    if cfg!(debug_assertions) {
        let (short, long) = (cells(false, 2), cells(false, 20));
        eprintln!("subscription cells after 2 and 20 pages: {short}, {long}");
        assert_eq!(short, long);
        assert!(long <= CELLS as u64 / 2, "{long}");
        let (short, long) = (cells(true, 2), cells(true, 20));
        eprintln!("seeded: {short}, {long}");
        assert!(long >= CELLS as u64, "{long}");
        assert!(short < long);
    }
}

/// The component around a window, whose rows bind a value the host refuses.
fn counter_beside_list(row: &str) -> String {
    format!(
        r#"component App
  state bad = 3.5
  view
    column position="relative"
      for group in [1] key=group
        CounterBesideList(bad=bad)

component CounterBesideList
  props
    bad: number
  state count = 0
  action increment
    count = count + 1
  view
    column position="relative"
      button height=24 aria-label="Increment" testId="count" press=increment
        text `${{count}}` testId="shown"
      list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for i in range(32) key=i
          {row}
"#
    )
}

/// A local of the component around a window, which no row reads, written by a button
/// beside the list: only the occurrence holding it renders again, no window row, and the
/// rows' refused binding journals nothing.
#[test]
fn an_unread_enclosing_write_renders_no_window_row() {
    let mut s = boot(&counter_beside_list(
        "view height=24 tabindex=bad testId=`item-${i}`",
    ));
    let before = s.journal().to_vec();
    assert_eq!(invalid_lines(&s), 1);
    let work = s.core().table_work().read().rows_rendered;
    let count = s.target("count").unwrap();
    s.dispatch(count, EventKind::Press, None).unwrap();
    drain(&mut s);
    let shown = s.target("shown").unwrap();
    assert_eq!(s.reader().get(shown).unwrap().text, "1");
    assert_eq!(s.journal(), &before[..]);
    if cfg!(debug_assertions) {
        // The group's occurrence, which holds the written local, and no window row.
        let rendered = s.core().table_work().read().rows_rendered - work;
        assert_eq!(rendered, 1, "window rows rendered again");
    }
}

/// Rows whose handlers run the enclosing component's action: after a write beside the
/// list, a row's press reads the local as it now stands.
#[test]
fn a_row_handler_reads_the_enclosing_local_after_a_write_beside_it() {
    let mut s = boot(&counter_beside_list(
        "button height=24 aria-label=\"Row\" press=increment testId=`item-${i}`",
    ));
    let count = s.target("count").unwrap();
    s.dispatch(count, EventKind::Press, None).unwrap();
    drain(&mut s);
    let row = s.target("item-0").unwrap();
    s.dispatch(row, EventKind::Press, None).unwrap();
    drain(&mut s);
    let shown = s.target("shown").unwrap();
    assert_eq!(s.reader().get(shown).unwrap().text, "2");
}

#[test]
fn seeded_seek_window_by_id_rejects_nonfinite_negative_and_ambiguous_sibling_id_without_misrouting()
{
    // Two sibling virtualized lists in one forest: one has id="feed" with keys 0..20,
    // another has id="feed" with keys 100..120 (or nested lists sharing outer keys).
    // Seeking id="feed" for key 115 must target the matching list that holds key 115
    // rather than stopping at the first id="feed" and silently returning Ok(false)!
    let source = r#"component App
  view
    column
      list id="feed" listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="first"
        for i in range(20) key=i
          view height=24 testId=`a-${i}`
      list id="feed" listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="second"
        for i in range(20) key=(100 + i)
          view height=24 testId=`b-${100 + i}`
"#;
    let mut s = boot(source);
    let first = s.target("first").unwrap();
    let second = s.target("second").unwrap();
    settle(&mut s, first, 0.);
    settle(&mut s, second, 0.);
    let first_before = s.window_position(first);

    // Seeking key 115 in id="feed" must scroll `second` and leave `first` untouched.
    assert_eq!(
        s.seek_window_by_id("feed", &Value::Number(115.)).unwrap(),
        true
    );
    assert_eq!(s.window_position(first), first_before);
    assert!(s.window_position(second).unwrap().0 > 0.);

    // Seeking an absent key must leave both lists untouched and return Ok(false).
    let second_after = s.window_position(second);
    assert_eq!(
        s.seek_window_by_id("feed", &Value::Number(999.)).unwrap(),
        false
    );
    assert_eq!(s.window_position(first), first_before);
    assert_eq!(s.window_position(second), second_after);

    // Non-finite key (NaN / Inf) must return Ok(false) without altering either list.
    assert_eq!(
        s.seek_window_by_id("feed", &Value::Number(f64::NAN))
            .unwrap(),
        false
    );
    assert_eq!(
        s.seek_window_by_id("feed", &Value::Number(f64::INFINITY))
            .unwrap(),
        false
    );
    assert_eq!(s.window_position(first), first_before);
    assert_eq!(s.window_position(second), second_after);
}

#[test]
fn seeded_report_window_rejects_nan_and_negative_offset_without_mutating_state() {
    let source = r#"component App
  view
    column
      list id="feed" listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="window"
        for i in range(40) key=i
          view height=24 testId=`row-${i}`
"#;
    let mut s = boot(source);
    let id = s.target("window").unwrap();
    settle(&mut s, id, 120.);
    let before = s.window_position(id);

    // Non-finite offsets (NaN / +Inf / -Inf) must be rejected cleanly without mutating offset or poisoning the session.
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(
            s.report_window(id, bad).is_err(),
            "report_window must reject invalid offset {bad}"
        );
        assert_eq!(s.window_position(id), before);
    }

    // Negative offset (iOS rubber-band overscroll / leading padding) clamps cleanly to 0 without poisoning.
    let neg = s.report_window(id, -10.0).unwrap();
    drain(&mut s);
    assert_eq!(neg.offset, 0.0);

    // Session stays completely healthy after rejected reports.
    settle(&mut s, id, 240.);
    assert_eq!(s.window_position(id).unwrap().0, 240.);
}
