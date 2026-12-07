use exact_engine_api::*;
use exact_scene::Snapshot;
use serde_json::{json, Value};
#[cfg(test)]
use std::time::Instant;

/// The cost fixtures' host font, shared by both engine drives.
pub struct Font;
impl Platform for Font {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let natural = text.chars().count() as f32 * size * 0.5;
        let lines = if width > 0. {
            (natural / width).ceil().max(1.)
        } else {
            text.len().max(1) as f32
        };
        Metrics {
            width: natural.min(width),
            height: size * lines,
            baseline: size * 0.8,
        }
    }
}
impl exact_scene::text::StyledPlatform for Font {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        Platform::measure(self, &text, r.runs[0].style.font_size, width)
    }
}

mod counter;
pub use counter::{measured, Cost};
/// The bracket a take before an acknowledgement is read in.
pub const BLOCKED: &str = "blocked-publication";
#[derive(Clone, Default)]
pub struct Sample {
    /// Take once more before each acknowledgement, in its own [`BLOCKED`] bracket.
    pub blocked: bool,
    pub publications: Vec<usize>,
    pub frames: Vec<(exact_scene::Tables, String)>,
    pub phases: Vec<(String, Cost)>,
    pub bytes: usize,
    pub body_bytes: usize,
    pub changed: usize,
    pub revisions: usize,
    pub reads: usize,
    pub writes: usize,
    pub read_names: Vec<String>,
    pub write_names: Vec<String>,
    pub texts: Vec<String>,
    pub url: String,
}
impl Sample {
    pub fn cost(&self) -> Cost {
        Cost {
            instructions: self.phases.iter().map(|p| p.1.instructions).sum(),
            ns: self.phases.iter().map(|p| p.1.ns).sum(),
        }
    }
    fn phase<T>(&mut self, label: &str, f: impl FnOnce() -> T) -> T {
        let (v, c) = measured(f);
        self.phases.push((label.into(), c));
        v
    }
}
fn accepted(v: Verdict) {
    assert_eq!(v, Verdict::Accepted);
}
fn find<E: Engine>(e: &mut E, id: &str) -> u32 {
    match e.sync(Question::Find { test_id: id.into() }).unwrap() {
        Answered::Node(Some(n)) => n,
        v => panic!("missing {id}: {v:?}"),
    }
}
fn event<E: Engine>(e: &mut E, v: Event) {
    assert_eq!(e.post(v), Verdict::Queued);
    accepted(e.run());
    assert_eq!(e.run(), Verdict::Idle);
}
fn work<E: Engine>(e: &mut E, method: &str, suffix: &str) -> E::Capability {
    let mut w = e.take_work();
    assert_eq!(w.len(), 1, "expected one {method} {suffix}: {w:?}");
    let w = w.pop().unwrap();
    assert_eq!(w.method, method);
    assert!(w.url.ends_with(suffix), "{}", w.url);
    w.capability
}
fn response(body: &[u8]) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body: body.to_vec(),
    }
}
fn present<E: Engine>(e: &mut E, snapshot: &mut Snapshot, sample: &mut Sample) {
    for _ in 0..64 {
        let before = sample.revisions;
        batch(e, snapshot, sample);
        if sample.revisions == before {
            return;
        }
    }
    panic!("publication never settles; bound the fill");
}
fn batch<E: Engine>(e: &mut E, snapshot: &mut Snapshot, sample: &mut Sample) {
    let r = sample.phase("layout+scene", || e.take_revision().unwrap());
    let before = sample.changed;
    if let Some(r) = r {
        sample.bytes += r.size();
        // Node identities affected by node records, side rows or removals; geometry-only
        // node records alone would miss a text-only delta.
        let mut ids = std::collections::BTreeSet::new();
        ids.extend(r.nodes.iter().map(|n| n.node));
        struct Changed<'a>(
            &'a exact_scene::Revision,
            &'a mut std::collections::BTreeSet<u32>,
        );
        impl exact_scene::Visit for Changed<'_> {
            fn side<R: exact_scene::Side>(&mut self) {
                if R::BY_NODE {
                    self.1
                        .extend(R::rows(self.0).iter().map(|r| r.key() as u32));
                }
            }
        }
        exact_scene::each_side(&mut Changed(&r, &mut ids));
        ids.extend(
            r.removals
                .iter()
                .filter(|r| r.table == exact_scene::Table::Node as u32)
                .map(|r| r.key as u32),
        );
        sample.changed += ids.len();
        sample.revisions += 1;
        snapshot.apply(&r).unwrap();
        sample.publications.push(sample.changed - before);
        if sample.blocked {
            let again = sample.phase(BLOCKED, || e.take_revision().unwrap());
            assert!(again.is_none(), "a take before its acknowledgement");
            sample.publications.push(0);
        }
        let h = r.header;
        sample.phase("acknowledge", || {
            accepted(e.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)))
        });
        sample.frames.push((snapshot.tables(), e.url()));
    } else {
        sample.publications.push(0);
    }
}
fn settle<E: Engine>(e: &mut E, s: &mut Snapshot) {
    present(e, s, &mut Sample::default());
}
fn press<E: Engine>(e: &mut E, id: &str) {
    let n = find(e, id);
    event(e, Event::Press { node: n });
}
fn listed<E: Engine>(e: &mut E, s: &mut Snapshot, body: &[u8]) {
    e.open("/").unwrap();
    let c = work(e, "GET", "/notes");
    accepted(e.deliver(&c, response(body)));
    settle(e, s);
}
fn detail<E: Engine>(e: &mut E, s: &mut Snapshot) {
    press(e, "row-1");
    let c = work(e, "GET", "/notes/1");
    accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
    settle(e, s);
}
fn bodies(n: usize, changed: bool) -> Vec<u8> {
    serde_json::to_vec(
        &(1..=n)
            .map(|id| {
                json!({"id":id,
        "title":format!("Note {id}{}", if changed && id == 1 { "x" } else { "" })})
            })
            .collect::<Vec<_>>(),
    )
    .unwrap()
}
pub fn run<E: Engine>(e: E, n: usize, turn: usize) -> Sample {
    run_with(e, n, turn, false)
}
/// [`run`], with a blocked take before each of the turn's acknowledgements.
pub fn run_with<E: Engine>(mut e: E, n: usize, turn: usize, blocked: bool) -> Sample {
    let body = bodies(n, false);
    let changed = bodies(n, true);
    let mut s = Snapshot::default();
    if turn != 1 {
        listed(&mut e, &mut s, &body);
    }
    if turn >= 5 || turn == 2 || turn == 3 {
        detail(&mut e, &mut s);
    }
    let mut pending = None;
    if turn == 2 || turn == 3 {
        press(&mut e, "save");
        let c = work(&mut e, "PATCH", "/notes/1");
        accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
        pending = Some(work(&mut e, "GET", "/notes"));
        event(&mut e, Event::Back);
        settle(&mut e, &mut s);
    }
    if turn == 6 || turn == 7 {
        let node = find(&mut e, "title");
        event(
            &mut e,
            Event::Text {
                node,
                text: "Note 1x".into(),
            },
        );
        settle(&mut e, &mut s);
    }
    let node = match turn {
        4 => find(&mut e, "row-1"),
        5 => find(&mut e, "title"),
        7 => find(&mut e, "save"),
        _ => 0,
    };
    let from = e.next_turn_index();
    let mut sample = Sample {
        blocked,
        ..Sample::default()
    };
    match turn {
        1 => {
            let reply = response(&body);
            sample.phase("open+list-reply", || {
                e.open("/").unwrap();
                let c = work(&mut e, "GET", "/notes");
                accepted(e.deliver(&c, reply));
            });
        }
        2 | 3 => {
            let reply = response(if turn == 2 { &changed } else { &body });
            sample.phase("list-reply", || {
                accepted(e.deliver(pending.as_ref().unwrap(), reply))
            });
        }
        4 => {
            let c = sample.phase("press", || {
                event(&mut e, Event::Press { node });
                work(&mut e, "GET", "/notes/1")
            });
            present(&mut e, &mut s, &mut sample);
            let reply = response(br#"{"id":1,"title":"Note 1"}"#);
            sample.phase("detail-reply", || accepted(e.deliver(&c, reply)));
        }
        5 => sample.phase("type", || {
            event(
                &mut e,
                Event::Text {
                    node,
                    text: "Note 1x".into(),
                },
            )
        }),
        6 => sample.phase("back", || event(&mut e, Event::Back)),
        7 => {
            let c = sample.phase("send", || {
                event(&mut e, Event::Press { node });
                work(&mut e, "PATCH", "/notes/1")
            });
            present(&mut e, &mut s, &mut sample);
            let reply = response(br#"{"id":1,"title":"Note 1x"}"#);
            let c = sample.phase("mutation-reply", || {
                accepted(e.deliver(&c, reply));
                work(&mut e, "GET", "/notes")
            });
            present(&mut e, &mut s, &mut sample);
            let reply = response(&changed);
            sample.phase("refresh-reply", || accepted(e.deliver(&c, reply)));
        }
        _ => unreachable!(),
    }
    present(&mut e, &mut s, &mut sample);
    for t in e.turns(from) {
        sample.reads += t.reads.len();
        sample.writes += t.writes.len();
        sample
            .read_names
            .extend(t.reads.iter().map(|r| format!("{:?}:{}", r.kind, r.name)));
        sample
            .write_names
            .extend(t.writes.iter().map(|w| w.slot.clone()));
    }
    sample.texts = s
        .tables()
        .sides
        .texts
        .values()
        .map(|(_, t)| t.clone())
        .collect();
    sample.url = e.url();
    sample
}
#[cfg(test)]
pub(crate) fn core_engine(plan: &[u8]) -> exact_core_engine::CoreEngine {
    let plan = exact_plan::Plan::decode(plan).unwrap();
    exact_core_engine::CoreEngine::new(
        &plan,
        7,
        exact_core_engine::HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(Font),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap()
}
pub fn same(a: &Sample, b: &Sample) -> Result<(), String> {
    if a.frames != b.frames || a.texts != b.texts || a.url != b.url {
        return Err("published texts or URL differ".into());
    }
    Ok(())
}
pub fn median(mut v: Vec<u64>) -> u64 {
    v.sort_unstable();
    v[v.len() / 2]
}
pub fn summary(v: &[Sample]) -> Value {
    let first = &v[0];
    let phases: Vec<_> = first
        .phases
        .iter()
        .enumerate()
        .map(|(i, (name, _))| {
            json!({
        "name":name, "instructions":median(v.iter().map(|s| s.phases[i].1.instructions).collect()),
        "wall_ns_min":v.iter().map(|s| s.phases[i].1.ns).min(),
        "wall_ns_median":median(v.iter().map(|s| s.phases[i].1.ns).collect())})
        })
        .collect();
    json!({"repetitions":v.len(), "instructions":median(v.iter().map(|s| s.cost().instructions).collect()),
        "wall_ns_min":v.iter().map(|s| s.cost().ns).min(),
        "wall_ns_median":median(v.iter().map(|s| s.cost().ns).collect()),
        "revision_bytes":first.bytes,"changed_nodes":first.changed,"revisions":first.revisions,
        "reads":first.reads,"writes":first.writes,"read_names":first.read_names,
        "write_names":first.write_names,"phases":phases,"publication_changed_nodes":first.publications})
}

#[cfg(test)]
mod resident;
mod rows;
pub use rows::{rows_plan, rows_run};
pub fn ceiling(count: u64, limit: u64) -> Result<(), String> {
    if count > limit {
        Err(format!("{count} exceeds {limit}; reduce instructions"))
    } else {
        Ok(())
    }
}
pub const RATIO_NOISE: f64 = 0.05;
pub fn law(ratio: f64, bound: f64, awaited: Option<f64>) -> Result<(), String> {
    obligation(ratio, bound, awaited)?;
    if awaited.is_some_and(|old| ratio > old * (1. + RATIO_NOISE)) {
        Err(format!(
            "ratio {ratio} exceeds recorded {} plus {}% replay noise; reduce work",
            awaited.unwrap(),
            RATIO_NOISE * 100.
        ))
    } else {
        Ok(())
    }
}
fn obligation(ratio: f64, bound: f64, awaited: Option<f64>) -> Result<(), String> {
    if !ratio.is_finite() || ratio <= 0. {
        return Err("invalid ratio; qualify the instrument".into());
    }
    if awaited.is_some_and(|old| !old.is_finite() || old <= bound) {
        return Err("invalid awaited bound; record a finite failing ratio".into());
    }
    match awaited {
        // Within replay noise of its bound an awaited law would hold in one run and fail in the next.
        Some(_) if ratio <= bound * (1. - RATIO_NOISE) => {
            Err("law now holds; remove its awaited entry".into())
        }
        None if ratio > bound => Err(format!("ratio {ratio} exceeds law {bound}; fix the engine")),
        _ => Ok(()),
    }
}

pub fn calibration(empty: u64, a: u64, b: u64) -> Result<(), String> {
    let low = a.min(b);
    if low == 0
        || a.abs_diff(b) as f64 / low as f64 > 0.02
        || empty > 25_000
        || empty.saturating_mul(20) > low
    {
        Err("qualify the counter: repeats must agree within 2%; empty must be at most 25000 and below 5%".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
fn run_refused<E: Engine>(mut e: E, n: usize) -> Sample {
    let mut snapshot = Snapshot::default();
    listed(&mut e, &mut snapshot, &bodies(n, false));
    let node = find(&mut e, "refuse");
    let mut sample = Sample::default();
    sample.phase("refused", || {
        assert_eq!(e.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(e.run(), Verdict::CommitRefused);
        assert_eq!(e.run(), Verdict::Idle);
    });
    present(&mut e, &mut snapshot, &mut sample);
    assert_eq!(sample.revisions, 0, "a refused action publishes nothing");
    press(&mut e, "row-1");
    settle(&mut e, &mut snapshot);

    sample
}

#[cfg(test)]
mod tests;
