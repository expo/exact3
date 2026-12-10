//! Real layout feedback, collection arrivals and every at-rest edge re-arm.
mod support;
use serde_json::{json, Value};
use support::{exact, Scratch};

struct Walk(Scratch);
impl Walk {
    fn new(name: &str, list: &str, row: &str) -> Self {
        Self::using(name, list, row, |source| source)
    }
    fn using(name: &str, list: &str, row: &str, source: impl FnOnce(String) -> String) -> Self {
        let scratch = Scratch::new(name);
        std::fs::write(scratch.0.join("app.contract"), source(format!(r#"component App:
  state count = 80
  state older = 0
  state starts = 0
  state ends = 0
  state swapped = false
  state generation = 0
  action start:
    starts = starts + 1
  action end:
    ends = ends + 1
  action grow:
    count = count + 20
  action prepend:
    let nextCount = count + 20
    let nextOlder = older + 20
    count = nextCount
    older = nextOlder
  action empty:
    generation = generation + 1
  action reorder:
    swapped = !swapped
  action clear:
    count = 0
  action refill:
    count = 80
  view:
    column:
      text `${{starts}}/${{ends}}` testId="hits"
      button "grow" press=grow testId="grow"
      button "prepend" press=prepend testId="prepend"
      button "empty" press=empty testId="empty"
      button "reorder" press=reorder testId="reorder"
      button "clear" press=clear testId="clear"
      button "refill" press=refill testId="refill"
      list virtualized=true {list} reach-margin="0px" reachstart=start reachend=end testId="rows":
        for x in range(count + generation * 0) key=(swapped && x - older < 2 ? 1 - (x - older) : x - older):
          text `${{x}}` {row}
"#))).unwrap();
        let me = Self(scratch);
        me.run(&["open", "/"]);
        me
    }
    fn run(&self, words: &[&str]) -> Value {
        let e = exact(&self.0 .0, words).unwrap();
        assert_eq!(e["verdict"], "pass", "{words:?}: {e}");
        e["result"].clone()
    }
    fn scroll(&self, to: &str) -> Value {
        self.run(&["scroll", "rows", "--to", to])
    }
    fn hits(&self, expected: &str) {
        assert_eq!(self.run(&["show", "hits"])["texts"], json!([expected]));
    }
}
impl Drop for Walk {
    fn drop(&mut self) {
        let _ = exact_session::close(&exact_session::default_dir(&self.0 .0).unwrap());
    }
}
fn vertical(name: &str) -> Walk {
    Walk::new(
        name,
        "height=320 width=640 estimated-item-height=32",
        "height=32",
    )
}
#[test]
fn leaving_and_reentering_each_edge_rearms_once() {
    let w = vertical("edge-exit");
    w.scroll("start");
    w.scroll("start");
    w.hits("1/0");
    w.scroll("end");
    w.scroll("end");
    w.hits("1/1");
    w.scroll("start");
    w.scroll("start");
    w.hits("2/1");
    w.scroll("end");
    w.hits("2/2");
}
#[test]
fn only_a_page_before_the_start_rearms_it_and_an_empty_list_resets_it() {
    let w = vertical("edge-pages");
    w.scroll("start");
    for action in ["empty", "grow", "reorder"] {
        w.run(&["press", action]);
        w.scroll("start");
        w.scroll("start");
        w.hits("1/0");
    }
    // Restore the key order before prepending a page.
    w.run(&["press", "reorder"]);
    w.run(&["press", "prepend"]);
    w.scroll("start");
    w.scroll("start");
    w.hits("2/0");
    w.run(&["press", "clear"]);
    w.scroll("start");
    w.run(&["press", "refill"]);
    w.scroll("start");
    w.scroll("start");
    w.hits("3/0");
}
#[test]
fn an_appended_page_rearms_the_end_after_measured_geometry_leaves_it() {
    let w = vertical("edge-append");
    w.scroll("end");
    w.hits("0/1");
    w.run(&["press", "grow"]);
    w.run(&["scroll", "rows", "--by", "0"]);
    w.hits("0/1");
    w.scroll("end");
    w.scroll("end");
    w.hits("0/2");
}
#[test]
fn actual_sizes_padding_and_borders_define_both_axes() {
    for (name, list, row) in [
        ("geometry-y", "height=320 width=640 padding=10 border-width=2 border-style=\"solid\" box-sizing=\"border-box\" estimated-item-height=32", "height=40"),
        ("geometry-x", "height=640 width=320 padding=10 border-width=2 border-style=\"solid\" box-sizing=\"border-box\" display=\"flex\" estimated-item-width=32", "width=40 height=32"),
    ] {
        let w = Walk::new(name, list, row);
        let first = w.scroll("end");
        assert_eq!(first["position"]["offset"], first["position"]["maximum"]);
        w.scroll("start");
        // Visit every row so the oracle is actual layout, not unseen estimates.
        for _ in 0..12 { w.run(&["scroll", "rows", "--by", "260"]); }
        let end = w.scroll("end");
        assert_eq!(end["position"]["maximum"], 2904.0);
        assert_eq!(end["position"]["offset"], 2904.0);
        assert_eq!(w.run(&["scroll", "rows", "--by", "9999"])["position"], end["position"]);
        assert_eq!(w.run(&["scroll", "rows", "--by", "-9999"])["position"]["offset"], 0.0);
    }
}

#[test]
fn a_page_after_a_leading_row_rearms_the_start_once() {
    let w = Walk::using(
        "edge-leading",
        "height=320 width=640 estimated-item-height=32",
        "height=32",
        |s| {
            s.replace("state count = 80", "state count = 1").replace(
                "key=(swapped && x - older < 2 ? 1 - (x - older) : x - older)",
                "key=(x == 0 ? -999 : x - older)",
            )
        },
    );
    let starts = || {
        w.run(&["show", "hits"])["texts"][0]
            .as_str()
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .to_string()
    };
    w.scroll("start");
    assert_eq!(starts(), "1");
    for expected in ["2", "3"] {
        w.run(&["press", "prepend"]);
        // Unrelated arrivals cannot spend the page owed to the start.
        w.run(&["press", "empty"]);
        w.scroll("start");
        w.scroll("start");
        assert_eq!(starts(), expected);
    }
}
#[test]
fn replacing_the_first_row_does_not_manufacture_a_page() {
    let w = Walk::using(
        "edge-replaced",
        "height=320 width=640 estimated-item-height=32",
        "height=32",
        |s| {
            s.replace(
                "key=(swapped && x - older < 2 ? 1 - (x - older) : x - older)",
                "key=(swapped && x == 0 ? -999 : x - older)",
            )
        },
    );
    w.scroll("start");
    w.run(&["press", "reorder"]);
    w.scroll("start");
    w.scroll("start");
    w.hits("1/0");
}
