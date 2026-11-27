#![cfg(debug_assertions)]

#[path = "../../core/tests/support/notes.rs"]
mod notes;

use exact_core::{
    codec::{FieldDesc, TypeDesc, WireKind},
    door::{CapabilityClass, CapabilityRecord, Completion},
    keyed::{KeyedEdit, KeyedReceipt, RowBinding, RowSchema},
    layout_seam::{Constraints, LayoutKind},
    scene_delta::CoreCounters,
    CoreSession, SlotId,
};
use exact_core_http::{IngestionCounters, StreamingJsonDecoder};
use std::{fmt::Write, hint::black_box, time::Instant};
const SIZES: [usize; 4] = [10, 100, 1000, 10000];
const FIELDS: &[FieldDesc] = &[
    FieldDesc {
        id: 0,
        wire_kind: WireKind::U32,
        offset: 0,
        max_len: 4,
    },
    FieldDesc {
        id: 1,
        wire_kind: WireKind::Utf8,
        offset: 4,
        max_len: 2048,
    },
];
const SPACE: Constraints = Constraints::new(64000, 64000);
fn decoder() -> StreamingJsonDecoder<'static> {
    StreamingJsonDecoder::new(&["id", "title"], 20_000)
}
fn body(n: usize, changed: Option<usize>, reverse: bool) -> Vec<u8> {
    let mut b = String::from("[");
    for i in 0..n {
        if i > 0 {
            b.push(',')
        }
        let id = i + 1;
        let x = if Some(i) == changed { "x" } else { "" };
        if reverse {
            write!(b, r#"{{"title":"Note {id}{x}","id":{id}}}"#).unwrap()
        } else {
            write!(b, r#"{{"id":{id},"title":"Note {id}{x}"}}"#).unwrap()
        }
    }
    b.push(']');
    b.into_bytes()
}
struct App {
    session: CoreSession,
    parent: SlotId,
    notes: notes::Notes,
}
impl App {
    fn new(n: usize, rows: bool) -> Self {
        let mut session = CoreSession::new(199);
        let parent = session
            .turn(|t| {
                let p =
                    t.layout_node("", None, LayoutKind::Container, SPACE, Default::default())?;
                t.mount_collection(
                    p,
                    RowSchema {
                        desc: TypeDesc {
                            tag: if rows { 2 } else { 1 },
                            version: 1,
                            fields: FIELDS,
                        },
                        key_field: 0,
                    },
                    if rows {
                        RowBinding::positioned(1, |title, count, position| {
                            Ok(format!("{title} {count} 1 {position}"))
                        })
                    } else {
                        RowBinding::text(1)
                    },
                )?;
                Ok(p)
            })
            .unwrap();
        let mut a = Self {
            session,
            parent,
            notes: notes::Notes::default(),
        };
        let cap = a.issue();
        a.reply(cap, &body(n, None, false));
        a.present();
        a
    }
    fn issue(&mut self) -> CapabilityRecord {
        let door = self.session.door();
        door.issue(door.ui_scope(), CapabilityClass::Resource)
            .unwrap()
    }
    fn reply(&mut self, cap: CapabilityRecord, b: &[u8]) -> IngestionCounters {
        let base = self.session.collection(self.parent).unwrap().base();
        decoder().deliver(&mut self.session, cap, base, b).unwrap()
    }
    fn present(&mut self) -> usize {
        let Some(r) = self.session.take_revision() else {
            return 0;
        };
        let bytes = black_box(r.delta.encode().unwrap()).len();
        self.session.acknowledge(r.epoch).unwrap();
        bytes
    }
    fn detail(&mut self) -> SlotId {
        let id = self
            .session
            .collection(self.parent)
            .unwrap()
            .order()
            .select_logical(0)
            .unwrap();
        let d = self
            .notes
            .turn(&mut self.session, |notes, t| {
                notes.open_note(t, self.parent, id, SPACE)
            })
            .unwrap();
        let cap = self.issue();
        self.session
            .deliver(
                cap,
                Completion {
                    class: CapabilityClass::Resource,
                    seq: None,
                },
                |t| self.notes.note_reply(t, d.frame, "Note 1"),
            )
            .unwrap();
        self.present();
        d.frame
    }
    fn refresh(&mut self, rows: bool) -> CapabilityRecord {
        let frame = (!rows).then(|| self.detail());
        let patch = self.issue();
        self.session
            .deliver(
                patch,
                Completion {
                    class: CapabilityClass::Resource,
                    seq: None,
                },
                |t| t.propose_effect(1),
            )
            .unwrap();
        assert_eq!(self.session.drain_effects(), [1]);
        let cap = self.issue();
        if let Some(frame) = frame {
            self.notes
                .turn(&mut self.session, |notes, t| notes.back_from_note(t, frame))
                .unwrap();
            self.present();
        }
        cap
    }
    fn snapshot(&self) -> (CoreCounters, u64, u64, u64) {
        let c = self.session.collection(self.parent).unwrap();
        (
            self.session.counters(),
            c.visits(),
            c.row_reads(),
            c.order().counters().tree_steps,
        )
    }
    fn measure(&mut self, action: impl FnOnce(&mut Self) -> IngestionCounters) -> Sample {
        let (before, visits, reads, steps) = self.snapshot();
        let start = Instant::now();
        let input = action(self);
        let bytes = self.present();
        let ns = start.elapsed().as_nanos() as i64;
        let (end, visits_after, reads_after, end_steps) = self.snapshot();
        let l = self.session.layout_counters();
        let post = reads_after - reads - input.old_rows;
        let work = end.arena_row_visits - before.arena_row_visits + end.settlement_row_visits
            - before.settlement_row_visits
            + end.directory_visits
            - before.directory_visits
            + end.reader_row_reads
            - before.reader_row_reads
            + end.delta_row_reads
            - before.delta_row_reads
            + l.nodes_measured
            + l.child_visits
            + post
            + (end_steps - steps - input.order_steps);
        Sample {
            ns,
            input,
            gross: (input.operations() + work) as i64,
            post,
            visits: visits_after - visits,
            measured: l.nodes_measured,
            containers: l.containers_laid_out,
            children: l.child_visits,
            bytes,
            wakes: end.wakes - before.wakes,
        }
    }
}
struct Sample {
    ns: i64,
    input: IngestionCounters,
    gross: i64,
    post: u64,
    visits: u64,
    measured: u64,
    containers: u64,
    children: u64,
    bytes: usize,
    wakes: u64,
}
struct Calibration {
    bytes: i64,
    ops: i64,
    ns: i64,
}
fn calibrate(a: &App, b: &[u8]) -> Calibration {
    let mut times = Vec::new();
    let mut ops = 0;
    for i in 0..9 {
        let start = Instant::now();
        let c = decoder()
            .ingest_body(b, a.session.collection(a.parent).unwrap(), &mut |edit| {
                black_box(edit);
                Ok(())
            })
            .unwrap();
        let ns = start.elapsed().as_nanos() as i64;
        if i >= 2 {
            times.push(ns)
        }
        ops = c.operations() as i64;
    }
    times.sort_unstable();
    Calibration {
        bytes: b.len() as i64,
        ops,
        ns: times[0],
    }
}
fn minimum(mut turn: impl FnMut() -> Sample) -> Sample {
    for _ in 0..2 {
        turn();
    }
    (0..7).map(|_| turn()).min_by_key(|s| s.ns).unwrap()
}
fn report(table: &mut String, name: &str, n: usize, s: &Sample, c: &Calibration, rate: (i64, i64)) {
    let residual = if s.input.bytes == 0 {
        String::from("—")
    } else {
        (s.gross - rate.0 * s.input.bytes as i64 / rate.1).to_string()
    };
    let above = if s.input.bytes == 0 {
        String::from("—")
    } else {
        (s.gross - c.ops).to_string()
    };
    writeln!(
        table,
        "| {name} | {n} | {:.1} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
        s.ns as f64 / 1000.,
        s.visits,
        s.post,
        s.measured,
        s.containers,
        s.children,
        s.bytes,
        s.gross,
        residual,
        above
    )
    .unwrap()
}
#[test]
fn extra_linear_row_work() {
    let mut table=String::from("| Workload | Rows | µs | Row updates | Source reads after decode | Measured | Containers | Layout child visits | Scene B | Gross ops | Unclamped ops | Ops above sink |\n|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    let mut calibration = String::from(
        "| Schema | Rows | Body B | Sink ns/B | Sink ops/B |\n|---|---:|---:|---:|---:|\n",
    );
    for rows in [false, true] {
        let name = if rows { "Rows" } else { "Notes" };
        let mut apps: Vec<_> = SIZES.map(|n| App::new(n, rows)).into();
        // Freeze both the per-size raw envelopes and the largest per-byte rate
        // before any measured product turn or mutation.
        let fits: Vec<_> = apps
            .iter()
            .zip(SIZES)
            .map(|(a, n)| calibrate(a, &body(n, None, true)))
            .collect();
        let rate = fits
            .iter()
            .map(|f| (f.ops, f.bytes))
            .max_by(|a, b| (a.0 * b.1).cmp(&(b.0 * a.1)))
            .unwrap();
        let mut fixed = [0; 2];
        let mut baseline = [0; 2];

        for ((a, c), n) in apps.iter_mut().zip(fits).zip(SIZES) {
            writeln!(
                calibration,
                "| {name} | {n} | {} | {:.2} | {:.3} |",
                c.bytes,
                c.ns as f64 / c.bytes as f64,
                c.ops as f64 / c.bytes as f64
            )
            .unwrap();
            let b = body(n, None, true);
            for target in [None, Some(0), Some(n / 2), Some(n - 1)] {
                let changed = usize::from(target.is_some());
                let reply = body(n, target, true);
                let s = minimum(|| {
                    let cap = a.refresh(rows);
                    let sample = a.measure(|a| a.reply(cap, &reply));
                    if changed == 1 {
                        let cap = a.issue();
                        a.reply(cap, &b);
                        a.present();
                    }
                    sample
                });
                assert_eq!(s.visits, changed as u64);
                assert_eq!(
                    (s.measured, s.containers, s.children),
                    (changed as u64, 0, 0)
                );
                assert_eq!(s.wakes, changed as u64);
                assert_eq!(s.bytes == 0, changed == 0);
                assert_eq!(s.post, 2 * changed as u64);
                let residual = (s.gross - rate.0 * s.input.bytes as i64 / rate.1).max(4);
                if n == 10 {
                    fixed[changed] = fixed[changed].max(s.gross - c.ops);

                    baseline[changed] = baseline[changed].max(residual);
                }
                assert!(s.gross <= c.ops + fixed[changed], "gross envelope at {n}");
                assert!(
                    4 * residual <= 5 * baseline[changed],
                    "calibrated residual at {n}"
                );
                let turn = match (rows, target) {
                    (true, None) => "Rows 2 equal",
                    (false, None) => "Notes 3 equal",
                    (true, _) => "Rows 3 label",
                    (false, _) => "Notes 2 title",
                };
                let pos = match target {
                    None => "",
                    Some(0) => " first",
                    Some(i) if i == n / 2 => " middle",
                    _ => " last",
                };
                report(&mut table, &format!("{turn}{pos}"), n, &s, &c, rate);
            }
            if rows {
                for i in [n / 2, n - 1] {
                    let c0 = a.session.collection(a.parent).unwrap();
                    let id = c0.order().select_logical(i as u32).unwrap();
                    let r = KeyedReceipt {
                        base: c0.base(),
                        edits: vec![KeyedEdit::Move {
                            id,
                            dest_after_removal: i as u32 - 1,
                        }],
                    };
                    let s = a.measure(|a| {
                        a.session.turn(|t| t.apply_keyed(r)).unwrap();
                        Default::default()
                    });
                    assert_eq!((s.visits, s.children, s.containers), (2, 2, 0));
                    assert_eq!(
                        a.session.reader().child_order(a.parent).get(i as u32 - 1),
                        Some(id)
                    );
                    report(
                        &mut table,
                        if i == n / 2 {
                            "Rows move middle"
                        } else {
                            "Rows move last"
                        },
                        n,
                        &s,
                        &c,
                        rate,
                    );
                }
            } else {
                let frame = a.detail();
                let s = a.measure(|a| {
                    a.notes
                        .turn(&mut a.session, |notes, t| {
                            notes.type_note(t, frame, "Note 1x")
                        })
                        .unwrap();
                    Default::default()
                });
                assert_eq!(
                    (s.visits, s.post, s.measured, s.containers, s.children),
                    (0, 0, 1, 0, 0)
                );
                assert_eq!(
                    a.session
                        .reader()
                        .get(a.notes.detail().unwrap().input)
                        .unwrap()
                        .text,
                    "Note 1x"
                );
                report(&mut table, "Notes 5 type", n, &s, &c, rate);
                let s = a.measure(|a| {
                    a.notes
                        .turn(&mut a.session, |notes, t| notes.back_from_note(t, frame))
                        .unwrap();
                    Default::default()
                });
                assert!(a.notes.detail().is_none());
                assert_eq!((s.visits, s.post, s.children), (0, 0, 0));
                report(&mut table, "Notes 6 Back", n, &s, &c, rate);
            }
            if n == 10_000 {
                let mut mutant_ns = i64::MAX;
                let mut mutant_ops = 0;
                for _ in 0..7 {
                    let cap = a.issue();
                    let mutant = a.measure(|a| {
                        let counts = a.reply(cap, &b);
                        let source = a.session.collection(a.parent).unwrap();
                        for id in source.iter() {
                            black_box(source.row(id).unwrap().fields());
                        }
                        counts
                    });
                    mutant_ns = mutant_ns.min(mutant.ns);
                    mutant_ops = mutant.gross;
                    // Apply exactly the clean gross-ops envelope, even if the
                    // per-byte residual still clamps to its floor.
                    assert!(mutant.gross > c.ops + fixed[0]);
                    let clamped = (mutant.gross - rate.0 * c.bytes / rate.1).max(1);
                    assert_eq!(
                        clamped, 1,
                        "the gross check must catch work hidden by clamping"
                    );
                }
                writeln!(table,"| {name} linear mutant | {n} | {:.1} | 0 | {n} | 0 | 0 | 0 | 0 | {mutant_ops} | {} | {} |",mutant_ns as f64/1000.,mutant_ops-rate.0*c.bytes/rate.1,mutant_ops-c.ops).unwrap();
                writeln!(
                    calibration,
                    "| {name} + linear walk | {n} | {} | {:.2} | {:.3} |",
                    c.bytes,
                    mutant_ns as f64 / c.bytes as f64,
                    mutant_ops as f64 / c.bytes as f64
                )
                .unwrap();
            }
        }
    }
    println!("\n{calibration}\n{table}");
}
