use super::*;

pub(super) mod window_tests;

#[test]
fn seeded_middle_and_acknowledgement_are_measured() {
    let cells: Vec<_> = [10, 100, 1000, 10000]
        .into_iter()
        .map(|n| Cell {
            n,
            body: 0,
            publications: vec![1],
            phases: vec![
                ("press".into(), if n == 1000 { 1000. } else { 100. }),
                ("layout+scene".into(), 100.),
                ("acknowledge".into(), n as f64),
            ],
        })
        .collect();
    let failures: Vec<_> = assess(&cells, false, false, 0.)
        .into_iter()
        .filter(|(_, r, b)| r > b)
        .map(|(k, _, _)| k)
        .collect();
    assert!(
        failures.iter().any(|k| k == "press.10-1000"),
        "{failures:?}"
    );
    assert!(
        failures.iter().any(|k| k == "acknowledge-0.10-10000"),
        "{failures:?}"
    );
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "requires macOS instruction counters"
)]
fn complete_frames_agree() {
    for (family, plan, turns) in [("notes", notes(), 7), ("rows", rows_plan(), 4)] {
        for turn in 1..=turns {
            let a = if family == "notes" {
                run(shell(&plan), 10, turn)
            } else {
                rows_run(shell(&plan), 10, turn)
            };
            let b = if family == "notes" {
                run(interim(&plan), 10, turn)
            } else {
                rows_run(interim(&plan), 10, turn)
            };
            same(&a, &b).unwrap_or_else(|why| panic!("{family} {turn}: {why}"));
        }
    }
}

struct Drive<E: Engine> {
    e: E,
    s: Snapshot,
    sample: Sample,
    requests: Vec<serde_json::Value>,
    cancellations: Vec<Ticket>,
    envelopes: u8,
}
impl<E: Engine> Drive<E> {
    fn new(e: E, envelopes: u8) -> Self {
        Self {
            e,
            s: Snapshot::default(),
            sample: Sample::default(),
            requests: vec![],
            cancellations: vec![],
            envelopes,
        }
    }
    fn clear(&mut self) {
        self.sample = Sample::default();
    }
    fn frame(&mut self) {
        present(&mut self.e, &mut self.s, &mut self.sample);
    }
    fn input(&mut self, label: &str, raw: Event, expected: Verdict) {
        let v = envelope(&self.s, raw, self.envelopes);
        self.sample.phase(label, || {
            assert_eq!(self.e.post(v), Verdict::Queued);
            assert_eq!(self.e.run(), expected);
            assert_eq!(self.e.run(), Verdict::Idle);
        });
    }
    fn tap(&mut self, id: &str, label: &str, expected: Verdict) {
        let node = self.sample.phase("find", || find(&mut self.e, id));
        self.input(label, Event::Press { node }, expected);
    }
    fn request(&mut self, method: &str, suffix: &str) -> E::Capability {
        let mut ws = self.e.take_work();
        assert_eq!(ws.len(), 1, "{ws:?}");
        let w = ws.pop().unwrap();
        // Capabilities are exercised through delivery and cancellation; other fields go to the server.
        let Work {
            capability: _,
            target: _,
            method: _,
            url: _,
            headers: _,
            body: _,
            forced: _,
        } = &w;
        assert_eq!(w.method, method);
        assert!(w.url.ends_with(suffix), "{}", w.url);
        self.requests.push(json!({"target":w.target,"method":w.method,"url":w.url,"headers":w.headers,"body":w.body,"forced":w.forced}));
        w.capability
    }
    fn reply(&mut self, label: &str, c: &E::Capability, body: &[u8], verdict: Verdict) {
        let reply = response(body);
        if ["list-reply", "refresh-reply"].contains(&label) {
            self.sample.body_bytes = body.len();
        }
        self.sample
            .phase(label, || assert_eq!(self.e.deliver(c, reply), verdict));
    }
    fn text(&mut self, id: &str) -> String {
        let node = find(&mut self.e, id);
        self.s
            .row::<exact_scene::Text>(node)
            .map(|(_, text)| text.clone())
            .unwrap_or_else(|| self.s.content_name(node).unwrap())
    }
    fn finish(mut self) -> Observation {
        self.sample.url = self.e.url();
        let extra = self.e.take_work();
        assert!(extra.is_empty(), "unexpected terminal request: {extra:?}");
        self.cancellations.extend(self.e.take_cancelled());
        Observation {
            sample: self.sample,
            requests: self.requests,
            cancellations: self.cancellations,
        }
    }
}
#[derive(Clone)]
struct Observation {
    sample: Sample,
    requests: Vec<Value>,
    cancellations: Vec<Ticket>,
}
fn envelope(s: &Snapshot, raw: Event, mode: u8) -> Event {
    if mode == 0 || matches!(raw, Event::Back) {
        return raw;
    }
    if mode == 1 || matches!(raw, Event::Press { .. }) {
        let node = match &raw {
            Event::Press { node } | Event::Text { node, .. } => *node,
            _ => unreachable!(),
        };
        return Event::Shown {
            revision: s.header.revision,
            generation: s.item(node).unwrap().node.generation,
            input: Box::new(raw),
        };
    }
    let Event::Text { node, text } = raw else {
        unreachable!()
    };
    Event::Observed {
        record: exact_scene::Observation {
            session: s.header.session,
            revision: s.header.revision,
            generation: s.header.generation,
            node,
            node_generation: s.item(node).unwrap().node.generation,
            interaction: 1,
            kind: exact_scene::Observed::Value as u32,
            phase: exact_scene::Phase::Completed as u32,
            value_offset: 0,
            value_count: text.len() as u32,
        },
        value: text.into_bytes(),
    }
}
fn wide_plan(virtualized: bool) -> Vec<u8> {
    contract::compile(&wide_source(virtualized))
        .unwrap()
        .encode()
}
pub(super) fn wide_source(virtualized: bool) -> String {
    let src = include_str!("../fixtures/rows.contract");
    if virtualized {
        let column = "      column\n        for";
        assert_eq!(src.matches(column).count(), 1);
        src.replace(column, "      list testId=\"window\" virtualized=true height=96 estimated-item-height=32 scrollTop=offset\n        for")
    } else {
        src.to_string()
    }
}
fn row_refusal_plan() -> Vec<u8> {
    let source=include_str!("../fixtures/rows.contract").replace("    button press=increment testId=`row-${position}` height=32\n      text `${item.title} ${count} 1 ${position}`", "    input press=increment input=refuse value=`${item.title} ${count} 1 ${position}` testId=`row-${position}` aria-label=`Row ${position}` height=32");
    contract::compile(&source).unwrap().encode()
}
fn clock_plan() -> Vec<u8> {
    contract::compile(&include_str!("../fixtures/rows.contract").replacen(
        "  view\n    column",
        "  derive tick = performanceNow()\n  view\n    column\n      text `${tick}`",
        1,
    ))
    .unwrap()
    .encode()
}
fn row_body(n: usize, target: usize, change: &str) -> Vec<u8> {
    let mut rows: Vec<_> = (0..n).map(|i| json!({"id": if change == "duplicate" && i == target {1} else {i+1}, "title":format!("Note {}{}",i+1,if (change == "one" && i == target) || change == "all" {"x"} else {""})})).collect();
    match change {
        "swap" => rows.swap(0, n - 1),
        "append" => rows.push(json!({"id":n+1,"title":format!("Note {}",n+1)})),
        "delete" => {
            rows.remove(target);
        }
        _ => {}
    }
    if change == "equal" {
        format!(
            "[{}]",
            rows.iter()
                .map(|r| format!("{{\"title\":{},\"id\":{}}}", r["title"], r["id"]))
                .collect::<Vec<_>>()
                .join(",")
        )
        .into_bytes()
    } else {
        serde_json::to_vec(&rows).unwrap()
    }
}
trait Schedule: Engine {
    fn drain(&mut self) -> Verdict;
    fn clock(&mut self);
}
impl Schedule for Shell {
    fn drain(&mut self) -> Verdict {
        self.land()
    }
    fn clock(&mut self) {
        self.advance_clock(10.).unwrap();
    }
}
impl Schedule for Interim {
    fn drain(&mut self) -> Verdict {
        Verdict::Accepted
    }
    fn clock(&mut self) {
        panic!("engine interface has no clock advance");
    }
}
fn rows_case<E: Schedule>(e: E, n: usize, target: usize, kind: &str) -> Observation {
    let mut d = Drive::new(e, 1);
    d.e.open("/").unwrap();
    let c = d.request("GET", "/notes");
    d.reply(
        "setup",
        &c,
        &row_body(
            n,
            target,
            if kind == "duplicate" {
                "duplicate"
            } else {
                "base"
            },
        ),
        Verdict::Accepted,
    );
    d.frame();
    let id = format!("row-{target}");
    if kind == "duplicate" {
        d.tap("row-0", "setup", Verdict::Accepted);
        d.frame();
        d.tap("row-0", "setup", Verdict::Accepted);
        d.frame();
    }
    d.clear();
    match kind {
        "press" | "duplicate" => {
            assert!(!d.text(&id).contains(" 1 1 "));
            d.tap(&id, "press-shown", Verdict::Accepted);
            d.frame();
            assert_eq!(d.text(&id), format!("Note {} 1 1 {target}", target + 1));
            if kind == "duplicate" {
                assert_eq!(d.text("row-0"), "Note 1 2 1 0");
            }
        }
        "refused" => {
            let from = d.e.next_turn_index();
            let node = d.sample.phase("find", || find(&mut d.e, &id));
            d.input(
                "refused-row",
                Event::Text {
                    node,
                    text: "refuse".into(),
                },
                Verdict::CommitRefused,
            );
            d.frame();
            assert_eq!(d.sample.revisions, 0);
            assert!(d
                .e
                .turns(from)
                .iter()
                .all(|t| t.writes.is_empty() && t.released.is_empty()));
            assert!(d.e.take_work().is_empty());
            let mut sample = std::mem::take(&mut d.sample);
            d.tap(&id, "probe", Verdict::Accepted);
            d.frame();
            assert_eq!(
                d.text(&id),
                format!("Note {} 1 1 {target}", target + 1),
                "refused row cells leaked"
            );
            sample.frames.append(&mut d.sample.frames);
            d.sample = sample;
        }
        "inflight" => {
            d.tap(&id, "first-edit", Verdict::Accepted);
            let r = d
                .sample
                .phase("layout+scene", || d.e.take_revision().unwrap().unwrap());
            d.sample.publications.push(r.nodes.len().max(r.texts.len()));
            d.s.apply(&r).unwrap();
            d.sample.frames.push((d.s.tables(), d.e.url()));
            let other = if target == 0 { n - 1 } else { 0 };
            d.tap(&format!("row-{other}"), "second-edit", Verdict::Accepted);
            let from = d.sample.phases.len();
            assert!(d
                .sample
                .phase("blocked-publication", || d.e.take_revision().unwrap())
                .is_none());
            assert_eq!(d.sample.phases.len(), from + 1);
            let h = r.header;
            d.sample.phase("acknowledge", || {
                accepted(d.e.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)))
            });
            d.frame();
            assert_eq!(d.text(&id), format!("Note {} 1 1 {target}", target + 1));
            assert_eq!(
                d.text(&format!("row-{other}")),
                format!("Note {} 1 1 {other}", other + 1)
            );
        }
        "queue-refused" => {
            d.tap("twice", "setup", Verdict::Accepted);
            d.frame();
            let c = d.request("PATCH", "/refresh");
            assert!(d.e.take_work().is_empty(), "successor must wait");
            d.clear();
            d.sample.phase("refused-head", || {
                let v = d.e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#));
                let drained = d.e.drain();
                assert!(
                    v == Verdict::CommitRefused || drained == Verdict::CommitRefused,
                    "queued ask must refuse"
                );
            });
            d.frame();
            assert!(
                d.e.take_work().is_empty(),
                "successor remains waiting after refusal"
            );
            assert!(
                d.s.tables().sides.texts.values().any(|(_, t)| t == "true"),
                "queue with successor remains pending"
            );
        }
        _ => {
            if kind == "state" {
                d.tap(&id, "press-before", Verdict::Accepted);
                d.frame();
                assert!(d.text(&id).contains(" 1 1 "));
            }
            d.tap("refresh", "setup", Verdict::Accepted);
            let c = d.request("PATCH", "/refresh");
            d.reply(
                "setup",
                &c,
                br#"{"id":1,"title":"Note 1"}"#,
                Verdict::Accepted,
            );
            let c = d.request("GET", "/notes");
            d.frame();
            if kind == "clock" {
                d.e.clock();
            }
            let body = row_body(
                n,
                target,
                if kind == "state" || kind == "outside" {
                    "one"
                } else {
                    kind
                },
            );
            let prior = d.s.tables();
            d.clear();
            d.reply("list-reply", &c, &body, Verdict::Accepted);
            d.frame();
            if kind == "clock" {
                assert!(d.s.tables().sides.texts.values().any(|(_, t)| t == "10"));
            }
            if kind == "outside" {
                assert_eq!(d.sample.revisions, 0);
            }
            if kind == "equal" {
                assert_eq!(d.sample.revisions, 0);
                assert_eq!(d.s.tables(), prior);
            }
            if kind == "one" || kind == "state" {
                assert_eq!(
                    d.text(&id),
                    format!(
                        "Note {}x {} 1 {target}",
                        target + 1,
                        if kind == "state" { 1 } else { 0 }
                    )
                );
                assert_ne!(d.s.tables(), prior);
            }
            if kind == "state" {
                d.tap(&id, "press-after", Verdict::Accepted);
                d.frame();
                assert_eq!(d.text(&id), format!("Note {}x 2 1 {target}", target + 1));
            }
        }
    }
    d.finish()
}
fn notes_case<E: Engine>(e: E, n: usize, target: usize, kind: &str, mode: u8) -> Observation {
    let mut d = Drive::new(e, mode);
    listed(&mut d.e, &mut d.s, &bodies(n, false));
    let row = format!("row-{}", target + 1);
    let retained_node = find(&mut d.e, &row);
    let retained = envelope(
        &d.s,
        Event::Press {
            node: retained_node,
        },
        mode,
    );
    let detail_body =
        serde_json::to_vec(&json!({"id":target+1,"title":format!("Detail {}",target+1)})).unwrap();
    d.clear();
    d.tap(&row, "press-shown", Verdict::Accepted);
    let c = d.request("GET", &format!("/notes/{}", target + 1));
    d.frame();
    assert_eq!(d.e.url(), format!("/notes/{}", target + 1));
    if kind == "covered" {
        d.clear();
        let from = d.e.next_turn_index();
        d.sample.phase("covered-shown", || {
            assert_eq!(d.e.post(retained), Verdict::Queued);
            assert_eq!(d.e.run(), Verdict::Dropped);
            assert_eq!(d.e.run(), Verdict::Idle);
        });
        d.frame();
        assert!(d
            .e
            .turns(from)
            .iter()
            .all(|t| t.writes.is_empty() && t.released.is_empty()));
        assert_eq!(d.sample.revisions, 0);
    } else if kind == "cancelled" {
        d.clear();
        d.input("back-pending", Event::Back, Verdict::Accepted);
        d.frame();
        assert_eq!(d.e.url(), "/");
        let cancelled = d.e.take_cancelled();
        assert_eq!(cancelled, vec![E::info(&c).ticket]);
        d.cancellations.extend(cancelled);
        let before = d.sample.revisions;
        d.reply("cancelled-reply", &c, &detail_body, Verdict::Cancelled);
        d.frame();
        assert_eq!(d.sample.revisions, before);
    } else {
        assert!(!d
            .s
            .tables()
            .sides
            .texts
            .values()
            .any(|(_, t)| t == &format!("Detail {}", target + 1)));
        d.reply("detail-reply", &c, &detail_body, Verdict::Accepted);
        d.frame();
        let node = find(&mut d.e, "title");
        assert_eq!(
            d.s.row::<exact_scene::Text>(node).unwrap().1,
            format!("Detail {}", target + 1)
        );
        if kind == "consumed" {
            d.clear();
            d.reply("consumed-reply", &c, &detail_body, Verdict::Consumed);
            d.frame();
            assert_eq!(d.sample.revisions, 0);
        } else if kind == "one" || kind == "equal" {
            d.tap("save", "setup", Verdict::Accepted);
            let c = d.request("PATCH", &format!("/notes/{}", target + 1));
            d.reply("setup", &c, &detail_body, Verdict::Accepted);
            let c = d.request("GET", "/notes");
            d.input("setup", Event::Back, Verdict::Accepted);
            d.frame();
            d.clear();
            let body = row_body(n, target, kind);
            d.reply("list-reply", &c, &body, Verdict::Accepted);
            d.frame();
            if kind == "equal" {
                assert_eq!(d.sample.revisions, 0);
            } else {
                assert_eq!(
                    d.text(&format!("title-{}", target + 1)),
                    format!("Note {}x", target + 1)
                );
            }
        } else if kind == "inflight" {
            d.clear();
            d.input(
                "first-edit",
                Event::Text {
                    node,
                    text: format!("Detail {}x", target + 1),
                },
                Verdict::Accepted,
            );
            let r = d.sample.phase("publication-per-node", || {
                d.e.take_revision().unwrap().unwrap()
            });
            d.s.apply(&r).unwrap();
            d.sample.frames.push((d.s.tables(), d.e.url()));
            d.input(
                "second-edit",
                Event::Text {
                    node,
                    text: format!("Detail {}xy", target + 1),
                },
                Verdict::Accepted,
            );
            assert!(d
                .sample
                .phase("blocked-publication", || d.e.take_revision().unwrap())
                .is_none());
            let h = r.header;
            d.sample.phase("acknowledge", || {
                accepted(d.e.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)))
            });
            d.frame();
            assert_eq!(
                d.s.row::<exact_scene::Text>(node).unwrap().1,
                format!("Detail {}xy", target + 1)
            );
        } else if kind == "edit" {
            d.clear();
            let node = d.sample.phase("find", || find(&mut d.e, "title"));
            d.input(
                "type-host",
                Event::Text {
                    node,
                    text: format!("Detail {}x", target + 1),
                },
                Verdict::Accepted,
            );
            d.frame();
            assert_eq!(
                d.s.row::<exact_scene::Text>(node).unwrap().1,
                format!("Detail {}x", target + 1)
            );
        } else if kind == "save" || kind == "refresh" {
            d.input(
                "setup",
                Event::Text {
                    node,
                    text: format!("Detail {}x", target + 1),
                },
                Verdict::Accepted,
            );
            d.frame();
            d.clear();
            d.tap("save", "save-shown", Verdict::Accepted);
            d.frame();
            let c = d.request("PATCH", &format!("/notes/{}", target + 1));
            let request = d.requests.last().unwrap();
            let body: Vec<u8> = serde_json::from_value(request["body"].clone()).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["title"], format!("Detail {}x", target + 1));
            if kind == "refresh" {
                let body = serde_json::to_vec(
                    &json!({"id":target+1,"title":format!("Detail {}x",target+1)}),
                )
                .unwrap();
                d.reply("mutation-reply", &c, &body, Verdict::Accepted);
                d.frame();
                let c = d.request("GET", "/notes");
                let mut body: Value = serde_json::from_slice(&bodies(n, false)).unwrap();
                body[target]["title"] = json!(format!("Detail {}x", target + 1));
                let body = serde_json::to_vec(&body).unwrap();
                d.reply("refresh-reply", &c, &body, Verdict::Accepted);
                d.frame();
                assert_eq!(
                    d.text(&format!("title-{}", target + 1)),
                    format!("Detail {}x", target + 1)
                );
            }
        }
    }
    d.finish()
}
fn compare(a: &Observation, b: &Observation) {
    assert_eq!(a.sample.url, b.sample.url, "terminal URL");
    assert_eq!(
        a.sample.publications, b.sample.publications,
        "changed nodes in each batch"
    );
    assert_eq!(a.sample.bytes, b.sample.bytes, "published bytes");
    assert_eq!(a.requests, b.requests, "server-visible requests");
    assert_eq!(a.cancellations, b.cancellations, "cancelled requests");
    assert_eq!(
        a.sample.frames, b.sample.frames,
        "complete applied frames and URLs"
    );
}
#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "requires macOS instruction counters"
)]
fn widened_shapes() {
    let rows = wide_plan(false);
    let refusal = row_refusal_plan();
    let notes = notes();
    let mut errors = vec![];
    let mut check = |label: String, f: &mut dyn FnMut()| {
        println!("SHAPE {label}");
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
            errors.push(label);
        }
    };
    for target in [0, 9] {
        for kind in [
            "press",
            "one",
            "equal",
            "state",
            "refused",
            "inflight",
            "swap",
            "append",
            "delete",
            "queue-refused",
        ] {
            check(format!("rows {target} {kind}"), &mut || {
                compare(
                    &rows_case(
                        shell(if kind == "refused" { &refusal } else { &rows }),
                        10,
                        target,
                        kind,
                    ),
                    &rows_case(
                        interim(if kind == "refused" { &refusal } else { &rows }),
                        10,
                        target,
                        kind,
                    ),
                )
            });
        }
        for kind in [
            "open",
            "edit",
            "covered",
            "cancelled",
            "consumed",
            "save",
            "one",
            "equal",
            "refresh",
            "inflight",
        ] {
            for mode in [1, 2] {
                check(format!("notes {target} {kind} {mode}"), &mut || {
                    compare(
                        &notes_case(shell(&notes), 10, target, kind, mode),
                        &notes_case(interim(&notes), 10, target, kind, mode),
                    )
                });
            }
        }
    }
    for target in [1, 9] {
        check(format!("duplicate {target}"), &mut || {
            let body: Value = serde_json::from_slice(&row_body(10, target, "duplicate")).unwrap();
            assert_eq!(
                body[0]["id"], body[target]["id"],
                "the target must be the second occurrence"
            );
            assert_eq!(
                body.as_array()
                    .unwrap()
                    .iter()
                    .filter(|r| r["id"] == body[0]["id"])
                    .count(),
                2
            );
            compare(
                &rows_case(shell(&rows), 10, target, "duplicate"),
                &rows_case(interim(&rows), 10, target, "duplicate"),
            )
        });
    }
    let virtualized = wide_plan(true);
    let pending = table("widened.toml");
    assert!(Shell::from_plan(
        &virtualized,
        7,
        Box::new(Font),
        DEFAULT_VIEWPORT,
        ShellLinks::ALL
    )
    .err()
    .unwrap()
    .contains(pending["construction"]["window.shell"].as_str().unwrap()));
    // The interim alone publishes the virtualized fixture and its listitem roles.
    check("window interim publication".into(), &mut || {
        let mut e = interim(&virtualized);
        e.open("/").unwrap();
        let c = work(&mut e, "GET", "/notes");
        accepted(e.deliver(&c, response(&bodies(10, false))));
        let r = e.take_revision().unwrap().unwrap();
        let items = r
            .roles
            .iter()
            .filter(|a| a.role == exact_scene::Role::Listitem as u32);
        assert!(items.count() > 0, "the rows publish their listitem role");
    });
    rows_case(shell(&clock_plan()), 10, 0, "clock");
    finish(errors);
}

fn measurements(o: &[Observation], n: usize, bytes: usize) -> Cell {
    let v = &o[0].sample;
    let mut groups = std::collections::BTreeMap::<String, Vec<f64>>::new();
    for o in o {
        let mut totals = std::collections::BTreeMap::<String, f64>::new();
        let mut p = 0;
        for (label, cost) in &o.sample.phases {
            let (key, denom) = if label == "layout+scene" {
                let k = o.sample.publications[p];
                p += 1;
                (
                    if k == 0 {
                        "publication-empty"
                    } else {
                        "publication-per-node"
                    },
                    k.max(1) as f64,
                )
            } else {
                (label.as_str(), 1.)
            };
            *totals.entry(key.into()).or_default() += cost.instructions as f64 / denom;
        }
        for (k, v) in totals {
            groups.entry(k).or_default().push(v);
        }
    }
    Cell {
        n,
        body: bytes,
        publications: v.publications.clone(),
        phases: groups
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().fold(f64::INFINITY, f64::min)))
            .collect(),
    }
}
fn wide_laws(cells: &[Cell], control: bool, slope: f64) -> Vec<(String, f64, f64)> {
    let mut out = vec![];
    for (label, _) in &cells[0].phases {
        let cost = |c: &Cell| {
            let value = c.phases.iter().find(|p| &p.0 == label).unwrap().1;
            if ["list-reply", "refresh-reply"].contains(&label.as_str()) && !control {
                residual(value, c.body, slope)
            } else {
                value
            }
        };
        if control && !["acknowledge", "find", "publication-empty"].contains(&label.as_str()) {
            // Key rebuild sorts identities; the control bound is 12 per measured tenfold.
            for pair in cells.windows(2) {
                out.push((
                    format!("{label}.{}-{}", pair[0].n, pair[1].n),
                    cost(&pair[1]) / cost(&pair[0]),
                    12.,
                ));
            }
        } else {
            for c in &cells[1..] {
                out.push((
                    format!("{label}.10-{}", c.n),
                    cost(c) / cost(&cells[0]),
                    1.25,
                ));
            }
        }
    }
    out
}
pub(super) fn replay() -> Reading {
    let start = std::time::Instant::now();
    let (rows, notes, clock, refusal) =
        (wide_plan(false), notes(), clock_plan(), row_refusal_plan());
    let mut facts = vec![];
    let mut work = vec![];
    for family in ["rows", "notes"] {
        let kinds: &[&str] = match family {
            "notes" => &[
                "open",
                "edit",
                "save",
                "covered",
                "cancelled",
                "consumed",
                "one",
                "equal",
                "refresh",
                "inflight",
            ],
            _ => &[
                "press",
                "one",
                "equal",
                "state",
                "refused",
                "inflight",
                "duplicate",
                "swap",
                "append",
                "delete",
                "queue-refused",
                "clock",
            ],
        };
        for &kind in kinds {
            for position in ["first", "last"] {
                if (["equal", "queue-refused", "clock", "swap", "append"].contains(&kind))
                    && position == "last"
                {
                    continue;
                }
                let modes: &[u8] = if family == "notes" && kind == "edit" {
                    &[1, 2]
                } else {
                    &[1]
                };
                for &mode in modes {
                    let mut reference = std::collections::BTreeMap::new();
                    for engine in ["shell", "interim"] {
                        if kind == "clock" && engine == "interim" {
                            continue;
                        }
                        let mut cells = vec![];
                        for n in [10, 100, 1000, 10000] {
                            let target = if kind == "duplicate" && position == "first" {
                                1
                            } else if kind == "outside" || position == "last" {
                                n - 1
                            } else {
                                0
                            };
                            let p = if kind == "refused" {
                                &refusal
                            } else if kind == "clock" {
                                &clock
                            } else if family == "notes" {
                                &notes
                            } else {
                                &rows
                            };
                            let effective = kind;
                            let mut observations = vec![];
                            let (warm, repeats) = if kind == "queue-refused" {
                                (2, 7)
                            } else {
                                (0, 3)
                            };
                            for i in 0..warm + repeats {
                                let o = match (engine, family) {
                                    ("shell", "notes") => {
                                        notes_case(shell(p), n, target, effective, mode)
                                    }
                                    ("interim", "notes") => {
                                        notes_case(interim(p), n, target, effective, mode)
                                    }
                                    ("shell", _) => rows_case(shell(p), n, target, effective),
                                    _ => rows_case(interim(p), n, target, effective),
                                };
                                if i >= warm {
                                    observations.push(o);
                                }
                            }
                            if engine == "shell" {
                                reference.insert(n, observations[0].clone());
                            } else if let Some(expected) = reference.remove(&n) {
                                compare(&expected, &observations[0]);
                            }
                            let bytes = observations[0].sample.body_bytes;
                            let c = measurements(&observations, n, bytes);
                            let record = json!({"family":family,"engine":engine,"kind":kind,"position":position,"mode":mode,"n":n,"body":bytes,"phases":c.phases,"publications":c.publications});
                            work.extend(record_work(&record, "widened"));
                            println!("WIDE {record}");
                            cells.push(c);
                        }
                        for (metric, ratio, bound) in wide_laws(
                            &cells,
                            ["swap", "append", "delete"].contains(&kind),
                            decoder_allowance(family),
                        ) {
                            let key =
                                format!("{family}.{engine}.{kind}.{position}.{mode}.{metric}");
                            println!("LAW {}", json!({"key":key,"ratio":ratio,"bound":bound}));
                            facts.push((key, ratio, bound));
                        }
                    }
                }
            }
        }
    }
    println!("WIDENED_SECONDS {}", start.elapsed().as_secs_f64());
    (facts, work)
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "requires macOS instruction counters"
)]
fn seeded_observation_corruptions_are_refused() {
    let plan = notes();
    let reference = notes_case(interim(&plan), 10, 0, "open", 1);
    for seed in 0..14 {
        let mut wrong = reference.clone();
        match seed {
            0 => wrong.sample.frames[0]
                .0
                .sides
                .texts
                .values_mut()
                .next()
                .unwrap()
                .1
                .push('!'),
            1 => wrong.sample.frames[0].0.items[0].node.width += 1.,
            2 => wrong.sample.frames[0].1.push('!'),
            3 => {
                wrong.sample.frames.remove(0);
            }
            4 => wrong.requests[0]["body"] = json!([0]),
            5 => wrong.requests[0]["headers"] = json!([]),
            6 => wrong.requests[0]["target"] = json!("wrong"),
            7 => {
                wrong.requests[0]["forced"] =
                    json!(!reference.requests[0]["forced"].as_bool().unwrap())
            }
            8 => wrong.requests[0]["url"] = json!("https://cost.example/wrong"),
            9 => wrong.requests[0]["method"] = json!("DELETE"),
            10 => wrong.cancellations.push(999),
            11 => wrong.sample.url.push('!'),
            12 => wrong.sample.bytes += 1,
            _ => wrong.sample.publications[0] += 1,
        }
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compare(&reference, &wrong)))
                .is_err(),
            "observation seed {seed}"
        );
    }
    compare(&reference, &reference);
}
struct Leaking<E: Engine> {
    inner: E,
    row: u32,
    hidden: bool,
    ignore_text: bool,
    follow: bool,
    twice: bool,
}
impl<E: Engine> Engine for Leaking<E> {
    type Capability = E::Capability;
    fn info(c: &Self::Capability) -> CapabilityInfo {
        E::info(c)
    }
    fn post(&mut self, mut v: Event) -> Verdict {
        fn unchanged(v: &mut Event) {
            match v {
                Event::Text { text, .. } => {
                    text.pop();
                }
                Event::Shown { input, .. } => unchanged(input),
                _ => {}
            }
        }
        if self.ignore_text {
            unchanged(&mut v);
        }
        fn node(v: &Event) -> u32 {
            match v {
                Event::Press { node } => *node,
                Event::Shown { input, .. } => node(input),
                _ => 0,
            }
        }
        if node(&v) == self.row {
            self.hidden = false;
        }
        self.inner.post(v)
    }
    fn run(&mut self) -> Verdict {
        let v = self.inner.run();
        if v == Verdict::CommitRefused {
            assert_eq!(
                self.inner.post(Event::Press { node: self.row }),
                Verdict::Queued
            );
            accepted(self.inner.run());
            self.hidden = true;
        }
        v
    }
    fn sync(&mut self, q: Question) -> Result<Answered, Verdict> {
        let answer = self.inner.sync(q.clone());
        if let Question::Find { test_id } = q {
            if let Some(position) = test_id.strip_prefix("row-") {
                self.row = find(&mut self.inner, &format!("row-{position}"));
            }
        }
        answer
    }
    fn deliver(&mut self, c: &Self::Capability, r: Reply) -> Verdict {
        self.inner.deliver(c, r)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        if self.hidden {
            return Ok(None);
        }
        let r = self.inner.take_revision();
        if self.twice && matches!(r, Ok(None)) {
            return self.inner.take_revision();
        }
        r
    }
    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        self.inner.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.inner.take_cancelled()
    }
    fn resize(&mut self, v: Viewport) -> Verdict {
        self.inner.resize(v)
    }
    fn acknowledge(&mut self, v: Acknowledgement) -> Verdict {
        let verdict = self.inner.acknowledge(v);
        if self.follow {
            self.follow = false;
            assert_eq!(
                self.inner.post(Event::Press { node: self.row }),
                Verdict::Queued
            );
            accepted(self.inner.run());
        }
        verdict
    }
    fn refuse(&mut self, v: Acknowledgement) -> Verdict {
        self.inner.refuse(v)
    }
    fn open(&mut self, v: &str) -> Result<String, Refusal> {
        self.inner.open(v)
    }
    fn url(&self) -> String {
        self.inner.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.inner
            .turns(from)
            .into_iter()
            .filter(|t| !self.hidden || t.verdict == Verdict::CommitRefused)
            .collect()
    }
}
impl<E: Schedule> Schedule for Leaking<E> {
    fn drain(&mut self) -> Verdict {
        self.inner.drain()
    }
    fn clock(&mut self) {
        self.inner.clock()
    }
}
#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "requires macOS instruction counters"
)]
fn seeded_hidden_row_write_is_refused_by_following_action() {
    let plan = row_refusal_plan();
    rows_case(interim(&plan), 10, 9, "refused");
    let seed = Leaking {
        inner: interim(&plan),
        row: 0,
        hidden: false,
        ignore_text: false,
        follow: false,
        twice: false,
    };
    let refusal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rows_case(seed, 10, 9, "refused")
    }));
    assert!(
        refusal.is_err(),
        "the probe must expose the hidden row write"
    );
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "requires macOS instruction counters"
)]
fn seeded_doubled_empty_publication_fails_its_flat_law() {
    // Engine work that doubles in a flat phase at the larger size fails through the replay's
    // own measurement and law, with the measured process on its resident allocator.
    let plan = notes();
    let law = |twice: bool| {
        let cells: Vec<_> = [10, 100]
            .into_iter()
            .map(|n| {
                let o: Vec<_> = (0..3)
                    .map(|_| {
                        let seed = Leaking {
                            inner: interim(&plan),
                            row: 0,
                            hidden: false,
                            ignore_text: false,
                            follow: false,
                            twice: twice && n == 100,
                        };
                        notes_case(seed, n, 0, "save", 1)
                    })
                    .collect();
                measurements(&o, n, o[0].sample.body_bytes)
            })
            .collect();
        let laws = wide_laws(&cells, false, decoder_allowance("notes"));
        let (_, ratio, bound) = laws
            .into_iter()
            .find(|l| l.0 == "publication-empty.10-100")
            .unwrap();
        (ratio, bound)
    };
    let (ratio, bound) = law(false);
    assert!(
        ratio <= bound,
        "the unseeded empty publication fails at {ratio}"
    );
    let (ratio, bound) = law(true);
    assert!(
        ratio > bound,
        "a doubled empty publication passes at {ratio}"
    );
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "requires macOS instruction counters"
)]
fn seeded_unchanged_field_is_refused_by_the_text_witness() {
    let plan = notes();
    let seed = Leaking {
        inner: interim(&plan),
        row: 0,
        hidden: false,
        ignore_text: true,
        follow: false,
        twice: false,
    };
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| notes_case(
            seed, 10, 9, "edit", 1
        )))
        .is_err()
    );
    notes_case(interim(&plan), 10, 9, "edit", 1);
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "requires macOS instruction counters"
)]
fn seeded_deferred_publication_is_observed() {
    let plan = wide_plan(false);
    let mut e = Leaking {
        inner: interim(&plan),
        row: 0,
        hidden: false,
        ignore_text: false,
        follow: false,
        twice: false,
    };
    let mut snapshot = Snapshot::default();
    listed(&mut e, &mut snapshot, &bodies(10, false));
    let row = find(&mut e, "row-9");
    e.row = row;
    event(&mut e, Event::Press { node: row });
    e.follow = true;
    let mut sample = Sample::default();
    present(&mut e, &mut snapshot, &mut sample);
    assert_eq!(
        sample.revisions, 2,
        "both publication batches must be measured"
    );
    assert_eq!(sample.frames.len(), 2);
    let labels: Vec<_> = sample
        .frames
        .iter()
        .map(|(tables, _)| {
            tables
                .sides
                .texts
                .values()
                .map(|(_, t)| t.clone())
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(labels[0].iter().any(|t| t == "Note 10 1 1 9"));
    assert!(labels[1].iter().any(|t| t == "Note 10 2 1 9"));
}
