//! The board's check (LLP 1172.020 E2; LLP 1177.010 W1), over `apps/notes` on a host.
//!
//! Five scenarios: the list, a note's detail, a missing note, a detail whose request is
//! still outstanding and one whose request failed, each reached by its URL and prefix with
//! its fixture's answers. Each is first opened and replayed by hand; what it presents is the
//! preview the board under check is declared with as cached, and the reference it is held
//! to. Then, counting launches and open hosts through the launcher:
//!
//! 1. Declaring starts nothing.
//! 2. Selecting two makes exactly two live, each presenting what the same host shows when
//!    the scenario is opened and replayed by hand.
//! 3. A token edit lands on both live copies: each presents the edited colour, and keeps its
//!    URL, typed draft and outstanding request as its answer (`kept` or `replayed`) says.
//! 4. The three others are stale, with their old previews and revisions; ticking refreshes
//!    them with no more refreshes at once than the bound, each ending current at the edited
//!    revision with the edited colour and what a copy opened by hand presents, and nothing
//!    left open but the two selected.
//! 5. Selecting past the live bound is refused by name and launches nothing; deselecting
//!    releases the host.
//!
//! The check reports every failure by step. A seeded board is refused at its step, and
//! the steps after it are not run.
use super::*;
use exact_session_host::{About, Answer as Answered_, Applied, CapabilityInfo, Work};
use std::sync::Mutex;
use std::time::Instant;

const TOKEN: &str = "note.ink";
const VALUE: &str = "#B91C1C";
/// The value as hosts present it.
const EDITED: &str = "#b91c1cff";
const DRAFT: &str = "Ideas, draft";

fn notes() -> PathBuf {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes");
    app.canonicalize().expect("the notes app")
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Counts {
    launches: usize,
    /// Hosts launching or launched and not yet closed.
    open: usize,
    peak: usize,
}

type Launch = fn(&Path, &Path) -> Result<Copy, String>;

/// A launcher that counts, and keeps a handle on every host it launched so the check reads
/// each one itself rather than through the board.
struct Counted {
    launch: Launch,
    counts: Arc<Mutex<Counts>>,
    copies: Mutex<Vec<Arc<Mutex<Copy>>>>,
}

impl Counted {
    fn new(_host: &'static str, launch: Launch) -> Arc<Counted> {
        let (counts, copies) = (Default::default(), Default::default());
        Arc::new(Counted {
            launch,
            counts,
            copies,
        })
    }

    fn counts(&self) -> Counts {
        *self.counts.lock().unwrap()
    }

    fn copy(&self, n: usize) -> Arc<Mutex<Copy>> {
        self.copies.lock().unwrap()[n].clone()
    }
}

impl Counted {
    fn launch(&self, _: &str, app: &Path, dir: &Path) -> Result<Copy, String> {
        {
            let mut c = self.counts.lock().unwrap();
            (c.launches, c.open) = (c.launches + 1, c.open + 1);
            c.peak = c.peak.max(c.open);
        }
        let launched = (self.launch)(app, dir);
        let copy = launched.inspect_err(|_| self.counts.lock().unwrap().open -= 1)?;
        let about = copy.about().clone();
        let inner = Arc::new(Mutex::new(copy));
        self.copies.lock().unwrap().push(inner.clone());
        let counts = self.counts.clone();
        Ok(Box::new(Tap {
            about,
            inner,
            counts,
            closed: false,
        }))
    }
}

/// A launched host, counted closed when it answers a close or is dropped.
struct Tap {
    about: About,
    inner: Arc<Mutex<Copy>>,
    counts: Arc<Mutex<Counts>>,
    closed: bool,
}

impl Host for Tap {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answered_ {
        let mut inner = self.inner.lock().unwrap();
        let answer = inner.send(record);
        self.about = inner.about().clone();
        if matches!(answer.result, Ok(Answered::Closed)) && !self.closed {
            self.closed = true;
            self.counts.lock().unwrap().open -= 1;
        }
        answer
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        if !self.closed {
            self.counts.lock().unwrap().open -= 1;
        }
    }
}

fn ask(copy: &Arc<Mutex<Copy>>, record: Record) -> Answered {
    let answer = copy.lock().unwrap().send(record.clone());
    answer
        .result
        .unwrap_or_else(|d| panic!("{record:?} refused: {}", d.message))
}

fn engine(app: &Path, dir: &Path) -> Result<Copy, String> {
    let host = exact_session_host_engine::Interim::launch(app, dir)?;
    Ok(Box::new(host))
}

fn web(app: &Path, dir: &Path) -> Result<Copy, String> {
    let (scratch, id) = (
        dir.parent().unwrap(),
        dir.file_name().unwrap().to_string_lossy(),
    );
    Ok(Box::new(exact_session_web::Web::launch(app, scratch, &id)?))
}

const LIST: &str = "https://notes.example/notes";
const NOTE: &str = "https://notes.example/notes/2";
const MISSING: &str = "https://notes.example/notes/9";

fn body(file: &str) -> Reply {
    let body = std::fs::read_to_string(notes().join("data").join(file)).unwrap();
    Reply::Response { status: 200, body }
}

fn answer(url: &str, reply: Reply) -> api::Answer {
    let (method, url) = ("GET".into(), url.into());
    api::Answer { method, url, reply }
}

/// The five scenarios, and for each the records that reach it by hand.
fn scenarios(host: &str) -> Vec<(Scenario, Vec<Hand>)> {
    let row = || Input::Press("row-2".into());
    let colour = Read::Style {
        test_id: "title-1".into(),
        property: "text_color".into(),
    };
    let list = vec![Read::Texts("list".into()), colour.clone()];
    let detail = vec![
        Read::Texts("title".into()),
        Read::Texts("error".into()),
        colour,
    ];
    let missing = answer(
        MISSING,
        Reply::Response {
            status: 404,
            body: String::new(),
        },
    );
    let failed = answer(NOTE, Reply::Failed("offline".into()));
    let rows = [
        (
            "list",
            "/",
            vec![],
            vec![answer(LIST, body("notes.json"))],
            list.clone(),
        ),
        (
            "detail",
            "/",
            vec![row()],
            vec![
                answer(LIST, body("notes.json")),
                answer(NOTE, body("note-2.json")),
            ],
            detail.clone(),
        ),
        (
            "missing",
            "/notes/9",
            vec![],
            vec![answer(LIST, body("notes.json")), missing],
            detail.clone(),
        ),
        (
            "outstanding",
            "/",
            vec![row()],
            vec![answer(LIST, body("notes.json"))],
            detail.clone(),
        ),
        (
            "failed",
            "/",
            vec![row()],
            vec![answer(LIST, body("notes.json")), failed],
            detail,
        ),
    ];
    let by_hand: [Vec<Hand>; 5] = [
        vec![Hand::Open("/"), Hand::Reply(LIST, body("notes.json"))],
        vec![
            Hand::Open("/"),
            Hand::Reply(LIST, body("notes.json")),
            Hand::Press("row-2"),
            Hand::Reply(NOTE, body("note-2.json")),
        ],
        vec![
            Hand::Open("/notes/9"),
            Hand::Reply(LIST, body("notes.json")),
            Hand::Reply(
                MISSING,
                Reply::Response {
                    status: 404,
                    body: String::new(),
                },
            ),
        ],
        vec![
            Hand::Open("/"),
            Hand::Reply(LIST, body("notes.json")),
            Hand::Press("row-2"),
        ],
        vec![
            Hand::Open("/"),
            Hand::Reply(LIST, body("notes.json")),
            Hand::Press("row-2"),
            Hand::Reply(NOTE, Reply::Failed("offline".into())),
        ],
    ];
    let scenario = |(name, url, prefix, fixture, reads): (&str, &str, _, _, _)| Scenario {
        name: name.into(),
        host: host.into(),
        url: url.into(),
        prefix,
        fixture,
        reads,
        cached: None,
    };
    rows.into_iter().map(scenario).zip(by_hand).collect()
}

/// A record sent by hand: a reply answers the outstanding request with this URL.
enum Hand {
    Open(&'static str),
    Press(&'static str),
    Reply(&'static str, Reply),
}

/// What a copy opened and replayed by hand presents, read as the scenario's preview reads.
fn by_hand(launch: Launch, app: &Path, dir: &Path, s: &Scenario, hand: &[Hand]) -> Preview {
    let copy = Arc::new(Mutex::new(
        launch(app, dir).expect("a copy by hand launches"),
    ));
    for step in hand {
        match step {
            Hand::Open(url) => drop(ask(&copy, Record::Open(url.to_string()))),
            Hand::Press(id) => drop(ask(&copy, Record::Press(id.to_string()))),
            Hand::Reply(url, reply) => {
                let Answered::Requests(work) = ask(&copy, Record::Requests) else {
                    panic!()
                };
                let w = work
                    .iter()
                    .find(|w| w.url == *url)
                    .expect("the request by hand");
                let reply = match reply.clone() {
                    Reply::Response { status, body } => Completion::Response {
                        status,
                        headers: vec![],
                        body: body.into_bytes(),
                    },
                    Reply::Failed(message) => Completion::Failed {
                        kind: FailureKind::Network,
                        message,
                    },
                };
                ask(
                    &copy,
                    Record::Reply {
                        capability: w.capability.clone(),
                        reply,
                    },
                );
            }
        }
    }
    let made = preview(&mut **copy.lock().unwrap(), s).expect("read by hand");
    ask(&copy, Record::Close);
    made.preview
}

fn style(made: &Option<Made>) -> Option<String> {
    let seen = &made.as_ref()?.preview.seen;
    seen.iter().find_map(|s| match s {
        Seen::Style { value, .. } => value.clone(),
        _ => None,
    })
}

fn board_of(said: Result<Said, Refused>) -> Shown {
    match said {
        Ok(Said::Board(board)) => board,
        other => panic!("a board, not {other:?}"),
    }
}

/// A directory under /tmp, short enough for a socket's path, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = PathBuf::from(format!("/tmp/exs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What the check measured, for the report.
#[derive(Debug, Default)]
pub(crate) struct Cost {
    steps: Duration,
    launches: usize,
    peak: usize,
    edit: Duration,
    eager: Duration,
}

/// Every failure, by step.
struct Found(Vec<(&'static str, String)>);

impl Found {
    fn fail(&mut self, step: &'static str, what: impl Into<String>) {
        let what = what.into();
        eprintln!("refused at {step}: {what}");
        self.0.push((step, what));
    }

    fn holds(&mut self, step: &'static str, ok: bool, what: impl FnOnce() -> String) {
        if !ok {
            self.fail(step, what());
        }
    }
}

/// The check on `host`, of a board seeded with `fault`; every failure, and the cost.
fn check(
    host: &'static str,
    launch: Launch,
    fault: Fault,
    name: &str,
) -> (Vec<(&'static str, String)>, Cost) {
    let scratch = Scratch::new(name);
    let app = scratch.0.join("app");
    exact_session::copy_app(&notes(), &app).unwrap();
    let (mut found, mut cost) = (Found(vec![]), Cost::default());
    // A seeded board is judged by the step that first refuses it; the rest is not run.
    let seeded = fault != Fault::None;
    let scenarios = scenarios(host);
    let bounds = Bounds {
        live: 2,
        refreshes: 2,
    };
    let mut hand = 0;
    let mut by_hand = |s: &Scenario, steps: &[Hand]| {
        hand += 1;
        by_hand(launch, &app, &scratch.0.join(format!("h{hand}")), s, steps)
    };

    // The cache, and what launching all five eagerly costs: each scenario launched, opened
    // and replayed by hand, read, and closed, in turn.
    let clock = Instant::now();
    let old = exact_session_host::revision(&app).unwrap();
    let cache: Vec<Made> = (scenarios.iter())
        .map(|(s, steps)| Made {
            preview: by_hand(s, steps),
            design: old.clone(),
        })
        .collect();
    cost.eager = clock.elapsed();
    let old_colour = style(&Some(cache[0].clone()));
    // The cold missing-note page has never mounted the list.
    let mounts_list = |name: &str| host != "web" || name != "missing";
    found.holds("cache", old_colour.is_some(), || {
        "the list presents no colour".into()
    });

    // 1. Declaring starts nothing.
    let counted = Counted::new(host, launch);
    let launches = counted.clone();
    let hosts = Hosts::default().carrier(
        host,
        Arc::new(move |app, dir| launches.launch(host, app, dir)),
    );
    let mut board = Board::new(&app, &scratch.0.join("b"), Arc::new(hosts), bounds).unwrap();
    board.fault = fault;
    let clock = Instant::now();
    let steps = std::cell::Cell::new(Duration::ZERO);
    let timed = |board: &mut Board, op: Op| {
        let start = Instant::now();
        let said = board.call(op);
        steps.set(steps.get() + start.elapsed());
        said
    };
    let declared = (scenarios.iter().zip(&cache))
        .map(|((s, _), c)| Scenario {
            cached: Some(c.clone()),
            ..s.clone()
        })
        .collect();
    let shown = board_of(timed(&mut board, Op::Declare(declared)));
    let c = counted.counts();
    found.holds("1 declare", c.launches == 0 && c.open == 0, || {
        format!("declaring launched: {c:?}")
    });
    let all_current = shown.cards.iter().all(|c| c.current && !c.live);
    found.holds("1 declare", all_current, || {
        format!("cached previews not shown current: {shown:?}")
    });

    if seeded && !found.0.is_empty() {
        return (found.0, cost);
    }

    // 2. Two selected: two live, each as by hand. The detail takes a typed draft.
    for name in ["detail", "outstanding"] {
        timed(&mut board, Op::Select(name.into())).expect("selects");
    }
    let input = Input::Type {
        test_id: "title".into(),
        text: DRAFT.into(),
    };
    let shown = board_of(timed(
        &mut board,
        Op::Input {
            scenario: "detail".into(),
            input,
        },
    ));
    let c = counted.counts();
    found.holds("2 select", c.launches == 2 && c.open == 2, || {
        format!("two selected: {c:?}")
    });
    let live: Vec<_> = shown
        .cards
        .iter()
        .filter(|c| c.live)
        .map(|c| c.name.as_str())
        .collect();
    found.holds("2 select", live == ["detail", "outstanding"], || {
        format!("live: {live:?}")
    });
    for (n, name) in ["detail", "outstanding"].into_iter().enumerate() {
        let at = scenarios.iter().position(|s| s.0.name == name).unwrap();
        let (s, mut want) = (&scenarios[at].0, cache[at].preview.clone());
        let copy = counted.copy(n);
        let mut held = preview(&mut **copy.lock().unwrap(), s).unwrap().preview;
        if name == "detail" {
            let draft = Seen::Texts {
                test_id: "title".into(),
                texts: vec![DRAFT.into()],
            };
            want.seen[0] = draft;
            let typed = &held.seen[0];
            found.holds("2 select", *typed == want.seen[0], || {
                format!("the draft: {typed:?}")
            });
            held.seen[0] = want.seen[0].clone();
        }
        let card = shown.cards.iter().find(|c| c.name == name).unwrap();
        let shows = card.preview.as_ref().map(|m| &m.preview);
        found.holds("2 select", shows == Some(&want) && held == want, || {
            format!("`{name}` shows {shows:?}, its host {held:?}, by hand {want:?}")
        });
    }

    if seeded && !found.0.is_empty() {
        return (found.0, cost);
    }

    // 3. The edit lands on both live copies, each keeping its state as its answer says.
    let state = |n: usize| {
        let copy = counted.copy(n);
        let Answered::Url(url) = ask(&copy, Record::Url) else {
            panic!()
        };
        let Answered::Texts(texts) = ask(&copy, Record::Texts("title".into())) else {
            panic!()
        };
        let Answered::Requests(work) = ask(&copy, Record::Requests) else {
            panic!()
        };
        (url, texts, work)
    };
    let before = [state(0), state(1)];
    found.holds("3 edit", !before[1].2.iter().all(|w| w.url != NOTE), || {
        "no outstanding detail".into()
    });
    let start = Instant::now();
    let edited = timed(
        &mut board,
        Op::Edit {
            token: TOKEN.into(),
            value: VALUE.into(),
        },
    );
    cost.edit = start.elapsed();
    let Ok(Said::Edited { design, copies }) = edited else {
        panic!("the edit: {edited:?}")
    };
    let new = exact_session_host::revision(&app).unwrap();
    found.holds("3 edit", design == new && new != old, || {
        format!("revision {design} after {old}")
    });
    for (n, name) in ["detail", "outstanding"].into_iter().enumerate() {
        let copy = counted.copy(n);
        let presented = ask(&copy, round_trip_style());
        found.holds(
            "3 edit",
            matches!(&presented, Answered::Style(Some(v)) if v == EDITED),
            || format!("`{name}` presents {presented:?}"),
        );
        let Some((_, applied)) = copies.iter().find(|c| c.0 == name) else {
            found.fail(
                "3 edit",
                format!("`{name}` did not take the edit: {copies:?}"),
            );
            continue;
        };
        let (url, texts, work) = state(n);
        let (was_url, was_texts, was_work) = &before[n];
        found.holds("3 edit", url == *was_url && texts == *was_texts, || {
            format!("`{name}` was {was_url} {was_texts:?}, is {url} {texts:?}")
        });
        let fields = |w: &[Work<CapabilityInfo>]| -> Vec<_> {
            w.iter()
                .map(|w| {
                    (
                        w.target.clone(),
                        w.method.clone(),
                        w.url.clone(),
                        w.body.clone(),
                    )
                })
                .collect()
        };
        let caps = |w: &[Work<CapabilityInfo>]| -> Vec<_> {
            w.iter().map(|w| w.capability.clone()).collect()
        };
        found.holds("3 edit", fields(&work) == fields(was_work), || {
            format!("`{name}` requests {work:?}")
        });
        let kept = caps(&work) == caps(was_work);
        match applied {
            Applied::Kept => found.holds("3 edit", kept, || {
                format!("`{name}` kept, but minted {work:?}")
            }),
            Applied::Reopen => found.holds("3 edit", false, || {
                format!("`{name}` returned reopen for a board edit")
            }),
            Applied::Replayed => {
                found.holds("3 edit", !kept || work.is_empty(), || {
                    format!("`{name}` replayed, kept capabilities")
                });
                for w in was_work {
                    let reply = Completion::Failed {
                        kind: FailureKind::Network,
                        message: "old".into(),
                    };
                    let old = Record::Reply {
                        capability: w.capability.clone(),
                        reply,
                    };
                    let verdict = copy.lock().unwrap().send(old).result;
                    let refused = !matches!(verdict, Ok(Answered::Replied(Verdict::Accepted)));
                    found.holds("3 edit", refused, || {
                        format!("`{name}` took an old capability")
                    });
                }
            }
        }
    }

    if seeded && !found.0.is_empty() {
        return (found.0, cost);
    }

    // 4. The three others are stale; ticking refreshes them within the bound.
    let shown = board_of(board.call(Op::Read));
    for card in shown.cards.iter().filter(|c| !c.live) {
        let made = card.preview.as_ref();
        let stale = !card.current
            && made.is_some_and(|m| m.design == old)
            && style(&card.preview).as_deref()
                == old_colour.as_deref().filter(|_| mounts_list(&card.name));
        found.holds("4 stale", stale, || {
            format!("`{}` after the edit: {card:?}", card.name)
        });
    }
    let at_edit = counted.counts();
    counted.counts.lock().unwrap().peak = at_edit.open;
    settle(&mut board, &mut found, &mut |b: &mut Board, op| {
        timed(b, op)
    });
    let c = counted.counts();
    let refreshed = c.launches - at_edit.launches;
    found.holds("4 refresh", refreshed == 3, || {
        format!("{refreshed} refreshes launched, not 3")
    });
    found.holds("4 refresh", c.open == 2, || {
        format!("{} hosts open after the refreshes, not the 2 live", c.open)
    });
    let over = c.peak.saturating_sub(at_edit.open);
    found.holds("4 refresh", over <= shown.bounds.refreshes, || {
        format!(
            "{over} refreshes at once past the bound {}",
            shown.bounds.refreshes
        )
    });
    let shown = board_of(board.call(Op::Read));
    for (card, (s, steps)) in shown.cards.iter().zip(&scenarios) {
        let made = card.preview.as_ref();
        let current = card.current && made.is_some_and(|m| m.design == new);
        let edited = style(&card.preview).as_deref() == mounts_list(&card.name).then_some(EDITED);
        found.holds("4 refresh", current && edited, || {
            format!("`{}` after ticking: {card:?}", card.name)
        });
        if !card.live {
            let want = by_hand(s, steps);
            found.holds("4 refresh", made.map(|m| &m.preview) == Some(&want), || {
                format!("`{}` shows {made:?}, by hand {want:?}", card.name)
            });
        }
    }
    let live: Vec<_> = shown
        .cards
        .iter()
        .filter(|c| c.live)
        .map(|c| c.name.as_str())
        .collect();
    found.holds("4 refresh", live == ["detail", "outstanding"], || {
        format!("live: {live:?}")
    });
    cost.launches = c.launches;
    cost.peak = c.peak;
    cost.steps = steps.get();
    let _ = clock;

    if seeded && !found.0.is_empty() {
        return (found.0, cost);
    }

    // 5. Past the live bound, refused by name; deselecting releases the host.
    let launches = counted.counts().launches;
    let past = board.call(Op::Select("list".into()));
    let named = matches!(&past, Err(r) if r.code == Code::LiveBound && r.fix.contains("Deselect"));
    found.holds(
        "5 bound",
        named && counted.counts().launches == launches,
        || format!("past the bound: {past:?}"),
    );
    let shown = board_of(board.call(Op::Deselect("outstanding".into())));
    let card = shown
        .cards
        .iter()
        .find(|c| c.name == "outstanding")
        .unwrap();
    let c = counted.counts();
    found.holds(
        "5 deselect",
        c.open == 1 && !card.live && card.current,
        || format!("deselected: {c:?} {card:?}"),
    );
    found.holds(
        "5 deselect",
        board.call(Op::Select("list".into())).is_ok(),
        || "a select under the bound".into(),
    );
    drop(board);
    let c = counted.counts();
    found.holds("5 deselect", c.open == 0, || {
        format!("{} hosts open after the board closed", c.open)
    });

    (found.0, cost)
}

fn round_trip_style() -> Record {
    Record::Style {
        test_id: "title-1".into(),
        property: "text_color".into(),
    }
}

/// Tick until no card is stale or refreshing.
fn settle(
    board: &mut Board,
    found: &mut Found,
    call: &mut dyn FnMut(&mut Board, Op) -> Result<Said, Refused>,
) {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        let ticked = call(board, Op::Tick { wait_ms: 60_000 });
        let Ok(Said::Ticked {
            started, running, ..
        }) = ticked
        else {
            panic!("{ticked:?}")
        };
        let shown = board_of(board.call(Op::Read));
        let refused: Vec<_> = shown
            .cards
            .iter()
            .filter_map(|c| c.refused.clone())
            .collect();
        if !refused.is_empty() {
            found.fail("refresh", format!("{refused:?}"));
            return;
        }
        if started.is_empty() && running == 0 {
            return;
        }
        if Instant::now() > deadline {
            found.fail("refresh", "the scheduler did not settle in 300 s");
            return;
        }
    }
}

fn report(cost: &Cost, host: &str) {
    eprintln!(
        "{host}: steps 1-4 {:?}, {} launches, peak {} hosts; edit {:?}; five eagerly, in turn {:?}",
        cost.steps, cost.launches, cost.peak, cost.edit, cost.eager
    );
}

#[test]
fn the_board_on_the_engine() {
    let (found, cost) = check("engine", engine, Fault::None, "engine");
    report(&cost, "engine");
    assert_eq!(found, []);
}

#[test]
fn hourly_the_board_on_the_web() {
    let (found, cost) = check("web", web, Fault::None, "web");
    report(&cost, "web");
    assert_eq!(found, []);
}

/// The check refuses a board seeded with `fault` first at `step`, seeing `what`.
fn refused(fault: Fault, name: &str, step: &str, what: &str) {
    let (found, _) = check("engine", engine, fault, name);
    let first = found.first().map(|f| (f.0, f.1.as_str()));
    assert!(
        first.is_some_and(|f| f.0 == step && f.1.contains(what)),
        "{first:?}"
    );
}

#[test]
fn seeded_a_board_that_launches_every_scenario_when_declared() {
    refused(
        Fault::EagerDeclare,
        "eager",
        "1 declare",
        "declaring launched",
    );
}

#[test]
fn seeded_a_preview_marked_current_that_was_made_before_the_edit() {
    refused(
        Fault::StaleMarkedCurrent,
        "current",
        "4 stale",
        "after the edit",
    );
}

#[test]
fn seeded_an_edit_that_reaches_one_of_two_live_copies() {
    refused(
        Fault::EditOneCopy,
        "one",
        "3 edit",
        "`outstanding` presents",
    );
}

#[test]
fn seeded_a_scheduler_that_runs_past_its_bound() {
    refused(Fault::PastBound, "past", "4 refresh", "past the bound");
}

#[test]
fn seeded_a_refresh_that_leaves_its_copy_live() {
    refused(
        Fault::RefreshStaysLive,
        "stays",
        "4 refresh",
        "hosts open after the refreshes",
    );
}

struct MockHost {
    about: About,
    text: String,
}

impl Host for MockHost {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answered_ {
        let result = Ok(match record {
            Record::Open(_) => Answered::Opened(Ok("/".into())),
            Record::Requests => Answered::Requests(vec![]),
            Record::Url => Answered::Url("/".into()),
            Record::Texts(_) => Answered::Texts(vec![self.text.clone()]),
            Record::Type { text, .. } => {
                self.text = text;
                Answered::Input {
                    verdict: Verdict::Accepted,
                    through: exact_session_host::Through::Engine("mock".into()),
                }
            }
            Record::SetToken { .. } => Answered::TokenSet(Applied::Kept),
            Record::Close => Answered::Closed,
            other => panic!("unexpected mock record: {other:?}"),
        });
        Answered_ {
            at: Default::default(),
            result,
        }
    }
}

fn mock_scenario(name: &str) -> Scenario {
    Scenario {
        name: name.into(),
        host: "mock".into(),
        url: "/".into(),
        prefix: vec![],
        fixture: vec![],
        reads: vec![Read::Texts("title".into())],
        cached: None,
    }
}

fn first_texts(card: &Card) -> &[String] {
    match &card.preview.as_ref().expect("preview").preview.seen[0] {
        Seen::Texts { texts, .. } => texts,
        other => panic!("expected texts, got {other:?}"),
    }
}

#[test]
fn stale_refresh_failure_does_not_poison_newer_revision_or_live_card() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    let scratch = Scratch::new("refresh-failure-identity");
    let app = scratch.0.join("app");
    exact_session::copy_app(&notes(), &app).unwrap();

    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let launches = Arc::new(AtomicUsize::new(0));
    let launch_count = launches.clone();
    let hosts = Hosts::default().carrier(
        "mock",
        Arc::new(move |app, _| {
            let n = launch_count.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                started_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv().unwrap();
                return Err("r1 transient failure".into());
            }
            let design = exact_session_host::revision(app)?;
            Ok(Box::new(MockHost {
                about: About {
                    host: "mock".into(),
                    design,
                    platform: None,
                    refuses: vec![],
                },
                text: "ok".into(),
            }))
        }),
    );

    let bounds = Bounds {
        live: 2,
        refreshes: 1,
    };
    let mut board = Board::new(&app, &scratch.0.join("b"), Arc::new(hosts), bounds).unwrap();
    board.call(Op::Declare(vec![mock_scenario("s")])).unwrap();

    // Start refresh at R1; wait until its worker has entered launch.
    let Ok(Said::Ticked { started, .. }) = board.call(Op::Tick { wait_ms: 0 }) else {
        panic!("expected ticked");
    };
    assert_eq!(started, ["s"]);
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    // Advance design revision to R2 while R1 refresh is in flight.
    let Ok(Said::Edited { design: r2, .. }) = board.call(Op::Edit {
        token: TOKEN.into(),
        value: VALUE.into(),
    }) else {
        panic!("expected edited");
    };

    // If R1 has already finished when this tick starts, the same tick can launch R2.
    release_tx.send(()).unwrap();
    let Ok(Said::Ticked { mut started, .. }) = board.call(Op::Tick { wait_ms: 5_000 }) else {
        panic!("expected ticked");
    };
    let shown = board_of(board.call(Op::Read));
    assert!(
        shown.cards[0].refused.is_none(),
        "R1 failure must not poison R2: {:?}",
        shown.cards[0]
    );

    let Ok(Said::Ticked { started: next, .. }) = board.call(Op::Tick { wait_ms: 5_000 }) else {
        panic!("expected ticked");
    };
    started.extend(next);
    assert_eq!(started, ["s"]);
    let shown = board_of(board.call(Op::Read));
    assert!(shown.cards[0].current, "{:?}", shown.cards[0]);
    assert!(shown.cards[0].refused.is_none());
    assert_eq!(shown.cards[0].preview.as_ref().unwrap().design, r2);
    assert_eq!(launches.load(Ordering::SeqCst), 2);
}

#[test]
fn stale_refresh_does_not_overwrite_live_or_newer_preview() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    // Part 1: R1 refresh completes Ok after Edit(R2) + Select + Deselect.
    {
        let scratch = Scratch::new("refresh-stale-ok-edit");
        let app = scratch.0.join("app");
        exact_session::copy_app(&notes(), &app).unwrap();
        let r1 = exact_session_host::revision(&app).unwrap();

        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let launches = Arc::new(AtomicUsize::new(0));
        let r1_for_launch = r1.clone();
        let hosts = Hosts::default().carrier(
            "mock",
            Arc::new(move |app, _| {
                let n = launches.fetch_add(1, Ordering::SeqCst);
                let design = if n == 0 {
                    started_tx.send(()).unwrap();
                    release_rx.lock().unwrap().recv().unwrap();
                    r1_for_launch.clone()
                } else {
                    exact_session_host::revision(app)?
                };
                Ok(Box::new(MockHost {
                    about: About {
                        host: "mock".into(),
                        design,
                        platform: None,
                        refuses: vec![],
                    },
                    text: format!("launch-{n}"),
                }))
            }),
        );

        let bounds = Bounds {
            live: 2,
            refreshes: 2,
        };
        let mut board = Board::new(&app, &scratch.0.join("b"), Arc::new(hosts), bounds).unwrap();
        board.call(Op::Declare(vec![mock_scenario("s")])).unwrap();
        let _ = board.call(Op::Tick { wait_ms: 0 }).unwrap();
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let Ok(Said::Edited { design: r2, .. }) = board.call(Op::Edit {
            token: TOKEN.into(),
            value: VALUE.into(),
        }) else {
            panic!("expected edited");
        };
        assert_ne!(r1, r2);
        board.call(Op::Select("s".into())).unwrap();
        board.call(Op::Deselect("s".into())).unwrap();

        release_tx.send(()).unwrap();
        let _ = board.call(Op::Tick { wait_ms: 5_000 }).unwrap();
        let shown = board_of(board.call(Op::Read));
        assert!(shown.cards[0].current, "{:?}", shown.cards[0]);
        assert_eq!(shown.cards[0].preview.as_ref().unwrap().design, r2);
        assert_eq!(first_texts(&shown.cards[0]), ["launch-1"]);
    }

    // Part 2: Same-revision refresh completes Ok after Select + Input + Deselect,
    // and live() clears any earlier refusal at the same revision.
    {
        let scratch = Scratch::new("refresh-stale-ok-input");
        let app = scratch.0.join("app");
        exact_session::copy_app(&notes(), &app).unwrap();

        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let launches = Arc::new(AtomicUsize::new(0));
        let hosts = Hosts::default().carrier(
            "mock",
            Arc::new(move |app, _| {
                let n = launches.fetch_add(1, Ordering::SeqCst);
                let design = exact_session_host::revision(app)?;
                if n == 0 {
                    started_tx.send(()).unwrap();
                    release_rx.lock().unwrap().recv().unwrap();
                } else if n == 2 {
                    return Err("transient fail".into());
                }
                Ok(Box::new(MockHost {
                    about: About {
                        host: "mock".into(),
                        design,
                        platform: None,
                        refuses: vec![],
                    },
                    text: "initial".into(),
                }))
            }),
        );

        let bounds = Bounds {
            live: 2,
            refreshes: 2,
        };
        let mut board = Board::new(&app, &scratch.0.join("b"), Arc::new(hosts), bounds).unwrap();
        board.call(Op::Declare(vec![mock_scenario("s")])).unwrap();
        let _ = board.call(Op::Tick { wait_ms: 0 }).unwrap();
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        board.call(Op::Select("s".into())).unwrap();
        board
            .call(Op::Input {
                scenario: "s".into(),
                input: Input::Type {
                    test_id: "title".into(),
                    text: "user-typed".into(),
                },
            })
            .unwrap();
        board.call(Op::Deselect("s".into())).unwrap();

        release_tx.send(()).unwrap();
        let _ = board.call(Op::Tick { wait_ms: 5_000 }).unwrap();
        let shown = board_of(board.call(Op::Read));
        assert_eq!(first_texts(&shown.cards[0]), ["user-typed"]);

        // Edit to a new revision where refresh fails, then select succeeds and clears refused.
        let _ = board
            .call(Op::Edit {
                token: TOKEN.into(),
                value: VALUE.into(),
            })
            .unwrap();
        let _ = board.call(Op::Tick { wait_ms: 5_000 }).unwrap();
        let shown = board_of(board.call(Op::Read));
        assert!(shown.cards[0].refused.is_some());
        let shown = board_of(board.call(Op::Select("s".into())));
        assert!(shown.cards[0].live && shown.cards[0].refused.is_none());
    }
}
