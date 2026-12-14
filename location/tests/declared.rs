//! The declared table's rule over generated input: any rows, parameter names, query names
//! and URL, composed of dot segments, encoded slashes and parameters that decode to refused
//! values. It answers a URL or a refusal and never panics, and a URL it answers reopens to
//! itself.
use exact_location::{canonical, Declared};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// A small deterministic generator, so a failure names the case that made it.
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

const NAMES: [&str; 7] = ["home", "item", "a", "b", "notfound", "", "9x"];
const PATTERNS: [&str; 11] = [
    "/",
    "/a",
    "/b",
    "/item/:id",
    "/item/:id/x",
    "/:p",
    "a",
    "",
    "//",
    "/item/:id/:id",
    "/A",
];
const PARAMS: [&str; 4] = ["id", "p", "q", "_x"];
const URLS: [&str; 25] = [
    "/",
    "/a",
    "/b",
    "/item/1",
    "/item/1/x",
    "/x",
    "/a/..//b",
    "/a/../b",
    "//b",
    "/./a/.",
    "/a/",
    "/a?q=1",
    "/a?q=1&q=2",
    "/a?z=1",
    "/a#f",
    "/a?q=%zz",
    "/a b",
    "relative",
    "",
    "/item/..",
    "/item/%2F",
    "/missing/../..//a?q=",
    "/%C3%A9",
    "/a/..//b?q=x%20y",
    "/missing/../item/%2F",
];

/// Path segments a URL is composed of: literals the tables declare, dot segments, encoded
/// slashes and dots, and values a parameter decodes to and a row refuses.
const SEGMENTS: [&str; 14] = [
    "item", "a", "b", "missing", "1", "..", ".", "%2F", "%2E%2E", "%2e", "x%2Fy", "", "%00",
    "%C3%A9",
];

/// A URL composed of drawn segments, with a query half the time.
fn composed(d: &mut Draw) -> String {
    let mut url = String::new();
    for _ in 0..1 + d.below(5) {
        url.push('/');
        url.push_str(d.pick(&SEGMENTS));
    }
    if d.below(2) == 0 {
        url.push_str(d.pick(&["?q=1", "?q=%2F", "?a=x&q=", "?q=a%20b", "?id=%2E%2E"]));
    }
    url
}

/// One generated table: rows whose names, patterns, parents and notfound marks are drawn,
/// a parent index possibly past the last row.
fn rows(d: &mut Draw) -> Vec<Declared<'static>> {
    let n = d.below(5);
    (0..n)
        .map(|_| Declared {
            name: d.pick(&NAMES),
            pattern: d.pick(&PATTERNS),
            parent: match d.below(4) {
                0 => Some(d.below(n + 2)),
                _ => None,
            },
            tab: false,
            notfound: d.below(5) == 0,
            pages: None,
        })
        .collect()
}

#[test]
fn any_table_and_url_answer_without_panicking_and_answered_urls_reopen() {
    let (mut answered, mut refused, mut panics, mut reopen) = (0, 0, Vec::new(), Vec::new());
    for seed in 1..20_000u64 {
        let mut d = Draw(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let rows = rows(&mut d);
        let params: Vec<&str> = (0..d.below(3)).map(|_| d.pick(&PARAMS)).collect();
        let queries: Vec<&str> = (0..d.below(3)).map(|_| d.pick(&["q", "a", "id"])).collect();
        let url = match d.below(2) {
            0 => d.pick(&URLS).to_string(),
            _ => composed(&mut d),
        };
        for raw in [None, Some(url.as_str())] {
            let run = || canonical(&rows, &params, &queries, raw);
            match catch_unwind(AssertUnwindSafe(run)) {
                Err(_) => panics.push(format!("{rows:?} {params:?} {queries:?} {raw:?}")),
                Ok(Err(_)) => refused += 1,
                Ok(Ok(spelled)) => {
                    answered += 1;
                    let Some(_) = raw else { continue };
                    let again = catch_unwind(AssertUnwindSafe(|| {
                        canonical(&rows, &params, &queries, Some(&spelled))
                    }));
                    if !matches!(&again, Ok(Ok(s)) if *s == spelled) {
                        let again = again.map(|r| r.map_err(|e| e.reason));
                        reopen.push(format!(
                            "{rows:?} {url:?} gives {spelled:?}, reopened {again:?}"
                        ));
                    }
                }
            }
        }
    }
    println!(
        "{answered} answered, {refused} refused, {} panics, {} answered URLs that do not reopen",
        panics.len(),
        reopen.len()
    );
    panics.truncate(5);
    reopen.truncate(5);
    assert!(panics.is_empty(), "the rule panics:\n{}", panics.join("\n"));
    assert!(
        reopen.is_empty(),
        "an answered URL does not reopen:\n{}",
        reopen.join("\n")
    );
    assert!(
        answered > 1000 && refused > 1000,
        "{answered} answered, {refused} refused"
    );
}

#[test]
fn an_out_of_range_parent_is_refused_and_a_dot_path_reopens() {
    let row = |name, pattern, parent, notfound| Declared {
        name,
        pattern,
        parent,
        tab: false,
        notfound,
        pages: None,
    };
    let bad = [row("home", "/", Some(1), false)];
    let refused = catch_unwind(|| canonical(&bad, &[], &[], None));
    assert!(matches!(refused, Ok(Err(_))), "{refused:?}");
    // `/a/..//b` normalizes to `//b`, which the table does not open: it is refused, not
    // answered; `/a/../b` answers `/b`, which reopens.
    let rows = [
        row("home", "/", None, false),
        row("notfound", "/", None, true),
    ];
    assert!(canonical(&rows, &[], &[], Some("/a/..//b")).is_err());
    let spelled = canonical(&rows, &[], &[], Some("/a/../b")).unwrap();
    assert_eq!(spelled, "/b");
    assert_eq!(canonical(&rows, &[], &[], Some(&spelled)), Ok(spelled));
}

/// A URL no row matches is spelled by the notfound row only when that spelling reopens: a
/// fallback whose dot segments leave a declared row's pattern, with a parameter the row
/// refuses, is refused rather than answered.
#[test]
fn a_fallback_spelling_that_reopens_to_a_refusal_is_refused() {
    let row = |name, pattern, notfound| Declared {
        name,
        pattern,
        parent: None,
        tab: false,
        notfound,
        pages: None,
    };
    let rows = [
        row("home", "/", false),
        row("item", "/item/:id", false),
        row("notfound", "/", true),
    ];
    let refused = canonical(&rows, &["id"], &[], Some("/missing/../item/%2F"));
    assert!(refused.is_err(), "{refused:?}");
    assert!(canonical(&rows, &["id"], &[], Some("/item/%2F")).is_err());
    let spelled = canonical(&rows, &["id"], &[], Some("/missing/../item/1"));
    assert_eq!(spelled.as_deref(), Ok("/item/1"));
}

#[test]
fn static_membership_applies_to_route_selection_and_output_ownership() {
    use exact_location::{match_route_names, StaticPages};
    let row = |name, pattern, pages| Declared {
        name,
        pattern,
        parent: None,
        tab: false,
        notfound: false,
        pages,
    };
    let closed = row(
        "static",
        "/articles/:slug",
        Some(StaticPages::new(vec!["intro".into()])),
    );
    let catchall = row("rest", "/articles/:slug", None);
    let rows = [closed.clone(), catchall];
    for (path, name) in [
        ("/articles/intro", "static"),
        ("/articles/caf%C3%A9", "rest"),
    ] {
        let names = match_route_names(&rows, &["slug"], &[], &[path.into()].into()).unwrap();
        assert_eq!(names, [name.into()].into());
    }
    let literal = row("intro", "/articles/intro", None);
    for rows in [[closed.clone(), literal.clone()], [literal, closed]] {
        let err = canonical(&rows, &["slug"], &[], None).unwrap_err();
        assert_eq!(err.reason, exact_location::Reason::Table);
        assert_eq!(err.detail, rows[1].name);
    }
}
