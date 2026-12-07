mod apply;
mod platform;
mod stats;

use apply::{run_apply_reading, CapturedDelta, CapturedScroll};
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;
use exact_plan::Plan;
use exact_scene::{Observation, Observed, Phase, Revision, Snapshot, Table};
use platform::{current_cpu, pin_cpu, thread_cpu_ns, InstrCounter, StandInFont};
use serde::Serialize;
use stats::{
    round3, summarize_counts, summarize_ns_as_us, summarize_per_row_us, CountSummary, TimeSummaryUs,
};
use std::{cell::Cell, collections::HashSet, env, process::ExitCode, rc::Rc, time::Instant};

const PLAN_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/apple-list.plan"));
const SESSION_ID: u64 = 1;
const ROW_HEIGHT_PX: f64 = 44.0;
const MIN_TOTAL_ROWS: usize = 4_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Fill,
    Apply,
    All,
}

#[derive(Clone, Debug)]
struct Args {
    pin: Option<usize>,
    rows_per_step: usize,
    steps: usize,
    warm: usize,
    mode: Mode,
    retained: Vec<usize>,
    viewport: Viewport,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            pin: None,
            rows_per_step: 10,
            steps: 200,
            warm: 20,
            mode: Mode::Fill,
            retained: vec![100, 1_000, 8_000],
            viewport: DEFAULT_VIEWPORT,
        }
    }
}

fn usage() -> &'static str {
    "usage: android-fill [options]\n\
     \n\
     Options:\n\
       --pin <cpu>            Pin thread to CPU core (Linux/Android via sched_setaffinity; refused on macOS)\n\
       --rows-per-step <N>    Rows crossed per scroll report (default: 10)\n\
       --steps <N>            Measured scroll steps (default: 200)\n\
       --warm <N>             Warm-up scroll steps before measurement (default: 20)\n\
       --mode <fill|apply|all> Reading mode (default: fill)\n\
       --retained <N1,N2,...> Retained node counts for apply mode (default: 100,1000,8000)\n\
       --viewport <WxH>       Logical viewport in dp/pt (default: 390x844)\n\
       --help                 Show this message"
}

fn parse_args<I: IntoIterator<Item = String>>(iter: I) -> Result<Option<Args>, String> {
    let mut args = Args::default();
    let mut it = iter.into_iter();
    let _program = it.next();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--help" | "-h" => return Ok(None),
            "--pin" => {
                let v = it.next().ok_or("--pin requires a CPU index")?;
                let cpu: usize = v.parse().map_err(|_| {
                    format!("invalid --pin value `{v}`: expected non-negative integer")
                })?;
                args.pin = Some(cpu);
            }
            "--rows-per-step" => {
                let v = it
                    .next()
                    .ok_or("--rows-per-step requires a positive integer")?;
                let n: usize = v
                    .parse()
                    .map_err(|_| format!("invalid --rows-per-step value `{v}`"))?;
                if n == 0 {
                    return Err("--rows-per-step must be at least 1".into());
                }
                args.rows_per_step = n;
            }
            "--steps" => {
                let v = it.next().ok_or("--steps requires a positive integer")?;
                let n: usize = v
                    .parse()
                    .map_err(|_| format!("invalid --steps value `{v}`"))?;
                if n == 0 {
                    return Err("--steps must be at least 1".into());
                }
                args.steps = n;
            }
            "--warm" => {
                let v = it.next().ok_or("--warm requires a non-negative integer")?;
                args.warm = v
                    .parse()
                    .map_err(|_| format!("invalid --warm value `{v}`"))?;
            }
            "--mode" => {
                let v = it.next().ok_or("--mode requires fill, apply, or all")?;
                args.mode = match v.as_str() {
                    "fill" => Mode::Fill,
                    "apply" => Mode::Apply,
                    "all" => Mode::All,
                    _ => {
                        return Err(format!(
                            "unknown --mode `{v}`; expected fill, apply, or all"
                        ))
                    }
                };
            }
            "--apply" => {
                args.mode = Mode::Apply;
            }
            "--retained" => {
                let v = it
                    .next()
                    .ok_or("--retained requires a comma-separated list of counts")?;
                let mut list = Vec::new();
                for part in v.split(',') {
                    let n: usize = part
                        .trim()
                        .parse()
                        .map_err(|_| format!("invalid --retained entry `{part}`"))?;
                    if n == 0 {
                        return Err("--retained entries must be positive".into());
                    }
                    list.push(n);
                }
                if list.is_empty() {
                    return Err("--retained list cannot be empty".into());
                }
                args.retained = list;
            }
            "--viewport" => {
                let v = it
                    .next()
                    .ok_or("--viewport requires WxH (for example 390x844)")?;
                let (w, h) = v
                    .split_once('x')
                    .ok_or_else(|| format!("invalid --viewport `{v}`; expected WxH"))?;
                let width: f32 = w
                    .parse()
                    .map_err(|_| format!("invalid viewport width `{w}`"))?;
                let height: f32 = h
                    .parse()
                    .map_err(|_| format!("invalid viewport height `{h}`"))?;
                if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
                    return Err("--viewport dimensions must be positive finite numbers".into());
                }
                args.viewport = Viewport {
                    width,
                    height,
                    font: DEFAULT_VIEWPORT.font,
                };
            }
            other => {
                return Err(format!("unknown argument `{other}`\n\n{}", usage()));
            }
        }
    }
    Ok(Some(args))
}

#[derive(Serialize)]
struct StepRow {
    kind: &'static str,
    step: usize,
    offset_px: f64,
    wall_ns: u64,
    cpu_ns: u64,
    instructions: Option<u64>,
    rows_created: usize,
    rows_destroyed: usize,
    mounted_rows: usize,
    nodes_created: usize,
    nodes_destroyed: usize,
    revision: u64,
    revision_bytes: usize,
    scene_nodes_sent: usize,
    scene_removals: usize,
    kernel_commits: usize,
    kernel_created: usize,
    kernel_destroyed: usize,
    kernel_touched: usize,
    layout_passes: u64,
    text_measures: u64,
    turn_reads: usize,
    turn_writes: usize,
    last_instance_update: LastInstanceUpdate,
}

#[derive(Serialize)]
struct LastInstanceUpdate {
    nodes_visited: usize,
    rows_keyed: usize,
    rows_reused: usize,
    regions_skipped: usize,
    bindings_evaluated: usize,
    rows_scanned: usize,
    derives_evaluated: usize,
    store_bytes_copied: usize,
    rows_rebound: usize,
}

#[derive(Serialize)]
struct FillSummary {
    kind: &'static str,
    mode: &'static str,
    app: &'static str,
    os: &'static str,
    arch: &'static str,
    pinned_cpu: Option<usize>,
    observed_cpu: Option<usize>,
    viewport: [f32; 2],
    list_port_px: f64,
    row_height_px: f64,
    total_rows: usize,
    mounted_rows_steady: usize,
    retained_nodes_steady: usize,
    rows_per_step: usize,
    warm: usize,
    steps: usize,
    text_cost_included: bool,
    turn_wall_us: TimeSummaryUs,
    per_row_wall_us: TimeSummaryUs,
    turn_cpu_us: TimeSummaryUs,
    instructions: Option<CountSummary>,
    rows_created_mean: f64,
    rows_destroyed_mean: f64,
    revision_bytes_mean: f64,
    kernel_created_mean: f64,
    kernel_destroyed_mean: f64,
    kernel_touched_mean: f64,
    layout_passes_mean: f64,
    text_measures_mean: f64,
}

/// Build a synthetic `Page` JSON payload in the exact schema of `apps/apple-list/data/page-1.json`,
/// with `count` rows and `last: true` so scrolling measures pure virtualized window fills.
fn build_page_json(count: usize) -> Vec<u8> {
    const WORDS: [&str; 10] = [
        "Amber", "Birch", "Cedar", "Dune", "Ember", "Fjord", "Grove", "Heath", "Inlet", "Juniper",
    ];
    let mut out = String::with_capacity(count * 44 + 32);
    out.push_str("{\"rows\":[");
    for i in 0..count {
        if i > 0 {
            out.push(',');
        }
        let word = WORDS[i % WORDS.len()];
        let page = i / 40 + 1;
        let slot = i % 40 + 1;
        out.push_str(&format!(
            "{{\"id\":\"1-{i}\",\"title\":\"{word} {page}.{slot}\"}}"
        ));
    }
    out.push_str("],\"last\":true}");
    out.into_bytes()
}

fn present_all(engine: &mut CoreEngine, shown: &mut Snapshot) -> Result<usize, String> {
    let mut count = 0;
    while let Some(rev) = engine.take_revision()? {
        let h = rev.header;
        shown.apply(&rev)?;
        let ack = Acknowledgement::new(h.session, h.revision, h.generation);
        if engine.acknowledge(ack) != Verdict::Accepted {
            return Err("acknowledge refused".into());
        }
        count += 1;
    }
    Ok(count)
}

fn mounted_row_ids(shown: &Snapshot, list: Node) -> HashSet<u32> {
    let Some(item) = shown.item(list) else {
        return HashSet::new();
    };
    item.children
        .iter()
        .copied()
        .filter(|&child| shown.item(child).is_some_and(|it| !it.children.is_empty()))
        .collect()
}

fn scroll_observation(
    shown: &Snapshot,
    list: Node,
    offset: f64,
    interaction: u32,
) -> Result<Event, String> {
    let generation = shown
        .item(list)
        .ok_or("list node absent from presented snapshot")?
        .node
        .generation;
    let value = format!("{offset:.1}").into_bytes();
    let record = Observation {
        session: shown.header.session,
        revision: shown.header.revision,
        generation: shown.header.generation,
        node: list,
        node_generation: generation,
        interaction,
        kind: Observed::Scroll as u32,
        phase: Phase::Changed as u32,
        value_offset: 0,
        value_count: value.len() as u32,
    };
    Ok(Event::Observed { record, value })
}

struct Session {
    viewport: Viewport,
    engine: CoreEngine,
    shown: Snapshot,
    list: Node,
    port_px: f64,
    total_rows: usize,
    offset_px: f64,
    interaction: u32,
    measures: Rc<Cell<u64>>,
}

impl Session {
    fn open(
        viewport: Viewport,
        rows_per_step: usize,
        warm: usize,
        steps: usize,
    ) -> Result<Self, String> {
        let measures = Rc::new(Cell::new(0));
        let plan = Plan::decode(PLAN_BYTES).map_err(|e| e.to_string())?;
        let mut engine = CoreEngine::new(
            &plan,
            SESSION_ID,
            HostInputs {
                viewport,
                platform: Box::new(StandInFont::new(measures.clone())),
                column: exact_kernel::style::metrics::column(),
            },
        )?;
        engine
            .open("/")
            .map_err(|e| format!("engine.open failed: {e:?}"))?;
        let mut work = engine.take_work();
        if work.len() != 1 || work[0].url != "https://list.example/rows/1" {
            return Err(format!(
                "unexpected initial work from apps/apple-list: {:?}",
                work.iter().map(|w| &w.url).collect::<Vec<_>>()
            ));
        }
        let first = work.remove(0);

        // Start well past the trailing overscan (2 viewports down) so every step crosses
        // both the leading and trailing edges of the mounted window without hitting row 0
        // or triggering `reachend`.
        let lead_rows = ((viewport.height as f64 * 2.5) / ROW_HEIGHT_PX).ceil() as usize + 10;
        let needed = lead_rows + (warm + steps + 10) * rows_per_step + 100;
        let total_rows = needed.max(MIN_TOTAL_ROWS);
        let body = build_page_json(total_rows);
        let verdict = engine.deliver(
            &first.capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body,
            },
        );
        if verdict != Verdict::Accepted {
            return Err(format!("page(1) delivery refused: {verdict:?}"));
        }

        let mut shown = Snapshot::default();
        present_all(&mut engine, &mut shown)?;

        let list = match engine.sync(Question::Find {
            test_id: "rows".into(),
        }) {
            Ok(Answered::Node(Some(n))) => n,
            other => return Err(format!("list testId `rows` not found: {other:?}")),
        };
        let port_px = shown
            .item(list)
            .ok_or("list node not presented")?
            .node
            .height as f64;
        if port_px <= 0.0 {
            return Err(format!("list port height is non-positive: {port_px}"));
        }

        let mut session = Self {
            viewport,
            engine,
            shown,
            list,
            port_px,
            total_rows,
            offset_px: 0.0,
            interaction: 1,
            measures,
        };

        // Jump into steady state (past 2× list port) and settle before warm-up starts.
        let start_rows = ((port_px * 2.0) / ROW_HEIGHT_PX).ceil() as usize + 4;
        let start_offset = start_rows as f64 * ROW_HEIGHT_PX;
        session.step_unmeasured(start_offset)?;
        // One extra settle report so any initial measurement tokens are settled.
        session.step_unmeasured(start_offset + ROW_HEIGHT_PX)?;
        session
            .engine
            .forget_turns(session.engine.next_turn_index());
        Ok(session)
    }

    fn step_unmeasured(&mut self, offset_px: f64) -> Result<(Revision, usize, usize), String> {
        let prev_rows = mounted_row_ids(&self.shown, self.list);
        self.interaction += 1;
        let event = scroll_observation(&self.shown, self.list, offset_px, self.interaction)?;
        if self.engine.post(event) != Verdict::Queued {
            return Err("post(Observed::Scroll) was not Queued".into());
        }
        let verdict = self.engine.run();
        if verdict != Verdict::Accepted {
            return Err(format!(
                "run() for scroll offset {offset_px} returned {verdict:?}"
            ));
        }
        let rev = self
            .engine
            .take_revision()?
            .ok_or_else(|| format!("scroll to {offset_px} produced no revision"))?;
        let h = rev.header;
        self.shown.apply(&rev)?;
        if self
            .engine
            .acknowledge(Acknowledgement::new(h.session, h.revision, h.generation))
            != Verdict::Accepted
        {
            return Err("acknowledge refused".into());
        }
        let next_rows = mounted_row_ids(&self.shown, self.list);
        let created = next_rows.difference(&prev_rows).count();
        let destroyed = prev_rows.difference(&next_rows).count();
        self.offset_px = offset_px;
        Ok((rev, created, destroyed))
    }
}

fn require_exact_rows(
    step: usize,
    expected: usize,
    created: usize,
    destroyed: usize,
) -> Result<(), String> {
    if created != expected || destroyed != expected {
        return Err(format!("step {step} created {created} and destroyed {destroyed} rows; expected {expected} of each"));
    }
    Ok(())
}

fn run_fill(
    args: &Args,
    instr: &InstrCounter,
    emit_stdout: bool,
) -> Result<(FillSummary, Option<CapturedScroll>), String> {
    let capture_deltas = args.mode != Mode::Fill;
    let mut session = if capture_deltas {
        open_for_apply(args)?
    } else {
        Session::open(args.viewport, args.rows_per_step, args.warm, args.steps)?
    };
    let step_px = args.rows_per_step as f64 * ROW_HEIGHT_PX;
    let initial_tables = capture_deltas.then(|| session.shown.tables());
    let mut warm_deltas = Vec::with_capacity(if capture_deltas { args.warm } else { 0 });
    let mut timed_deltas = Vec::with_capacity(if capture_deltas { args.steps } else { 0 });

    for _ in 0..args.warm {
        let next_offset = session.offset_px + step_px;
        let (rev, created, destroyed) = session.step_unmeasured(next_offset)?;
        if capture_deltas {
            warm_deltas.push(CapturedDelta {
                revision: rev,
                rows_created: created,
                rows_destroyed: destroyed,
            });
        }
        session
            .engine
            .forget_turns(session.engine.next_turn_index());
    }

    let mut wall_ns_all = Vec::with_capacity(args.steps);
    let mut cpu_ns_all = Vec::with_capacity(args.steps);
    let mut instr_all = Vec::with_capacity(args.steps);
    let mut rows_created_all = Vec::with_capacity(args.steps);
    let mut rows_destroyed_all = Vec::with_capacity(args.steps);
    let mut rev_bytes_sum = 0usize;
    let mut kernel_created_sum = 0usize;
    let mut kernel_destroyed_sum = 0usize;
    let mut kernel_touched_sum = 0usize;
    let mut layout_passes_sum = 0u64;
    let mut text_measures_sum = 0u64;
    let mut mounted_rows_steady = 0usize;

    for step in 0..args.steps {
        let next_offset = session.offset_px + step_px;
        let prev_rows = mounted_row_ids(&session.shown, session.list);
        let prev_work = session.engine.work().ok_or("core counters unavailable")?;
        let prev_measures = session.measures.get();
        let turn_from = session.engine.next_turn_index();

        session.interaction += 1;
        let event = scroll_observation(
            &session.shown,
            session.list,
            next_offset,
            session.interaction,
        )?;

        // Timed turn bracket: from the scroll report entering the engine through
        // `take_revision` producing the revision ready for a host.
        let i0 = instr.read();
        let c0 = thread_cpu_ns();
        let t0 = Instant::now();
        let post_verdict = session.engine.post(event);
        let run_verdict = session.engine.run();
        let rev = session.engine.take_revision()?;
        let wall_ns = t0.elapsed().as_nanos() as u64;
        let cpu_ns = thread_cpu_ns().saturating_sub(c0);
        let instructions = instr.instructions_since(i0);

        if post_verdict != Verdict::Queued || run_verdict != Verdict::Accepted {
            return Err(format!(
                "step {step} failed: post={post_verdict:?}, run={run_verdict:?}"
            ));
        }
        let rev = rev.ok_or_else(|| format!("step {step}: scroll produced no revision"))?;
        let next_work = session.engine.work().ok_or("core counters unavailable")?;
        let text_measures = session.measures.get().saturating_sub(prev_measures);

        let (turn_reads, turn_writes) = session
            .engine
            .turns(turn_from)
            .last()
            .map_or((0, 0), |t| (t.reads.len(), t.writes.len()));
        session
            .engine
            .forget_turns(session.engine.next_turn_index());

        let revision_bytes = rev.size();
        let scene_nodes_sent = rev.nodes.len();
        let scene_removals = rev.removals.len();
        let nodes_created = rev
            .nodes
            .iter()
            .filter(|n| session.shown.item(n.node).is_none())
            .count();
        let nodes_destroyed = rev
            .removals
            .iter()
            .filter(|r| r.table == Table::Node as u32)
            .count();
        let (kernel_commits, kernel_created, kernel_destroyed, kernel_touched, layout_passes) = (
            1usize,
            nodes_created,
            nodes_destroyed,
            scene_nodes_sent,
            next_work.1.containers_laid_out,
        );
        let mut last_instance_update = LastInstanceUpdate {
            nodes_visited: next_work
                .0
                .arena_row_visits
                .saturating_sub(prev_work.0.arena_row_visits) as usize,
            rows_keyed: next_work
                .0
                .window_row_visits
                .saturating_sub(prev_work.0.window_row_visits) as usize,
            rows_reused: 0,
            regions_skipped: next_work
                .2
                .early_cutoffs
                .saturating_sub(prev_work.2.early_cutoffs) as usize,
            bindings_evaluated: next_work
                .2
                .bodies_executed
                .saturating_sub(prev_work.2.bodies_executed)
                as usize,
            rows_scanned: next_work
                .0
                .settlement_row_visits
                .saturating_sub(prev_work.0.settlement_row_visits)
                as usize,
            derives_evaluated: next_work
                .2
                .notifications
                .saturating_sub(prev_work.2.notifications) as usize,
            store_bytes_copied: next_work
                .0
                .published_bytes
                .saturating_sub(prev_work.0.published_bytes)
                as usize,
            rows_rebound: next_work.1.nodes_measured as usize,
        };

        // Advance presented snapshot and acknowledge outside the turn timer.
        let h = rev.header;
        session.shown.apply(&rev)?;
        if session
            .engine
            .acknowledge(Acknowledgement::new(h.session, h.revision, h.generation))
            != Verdict::Accepted
        {
            return Err(format!("step {step}: acknowledge refused"));
        }
        session.offset_px = next_offset;

        let next_rows = mounted_row_ids(&session.shown, session.list);
        let rows_created = next_rows.difference(&prev_rows).count();
        let rows_destroyed = prev_rows.difference(&next_rows).count();
        last_instance_update.rows_reused = prev_rows.intersection(&next_rows).count();
        mounted_rows_steady = next_rows.len();

        require_exact_rows(step, args.rows_per_step, rows_created, rows_destroyed)?;

        wall_ns_all.push(wall_ns);
        cpu_ns_all.push(cpu_ns);
        if let Some(i) = instructions {
            instr_all.push(i);
        }
        rows_created_all.push(rows_created);
        rows_destroyed_all.push(rows_destroyed);
        rev_bytes_sum += revision_bytes;
        kernel_created_sum += kernel_created;
        kernel_destroyed_sum += kernel_destroyed;
        kernel_touched_sum += kernel_touched;
        layout_passes_sum += layout_passes;
        text_measures_sum += text_measures;

        if capture_deltas {
            timed_deltas.push(CapturedDelta {
                revision: rev,
                rows_created,
                rows_destroyed,
            });
        }

        if emit_stdout {
            let row = StepRow {
                kind: "step",
                step,
                offset_px: round3(next_offset),
                wall_ns,
                cpu_ns,
                instructions,
                rows_created,
                rows_destroyed,
                mounted_rows: mounted_rows_steady,
                nodes_created,
                nodes_destroyed,
                revision: h.revision,
                revision_bytes,
                scene_nodes_sent,
                scene_removals,
                kernel_commits,
                kernel_created,
                kernel_destroyed,
                kernel_touched,
                layout_passes,
                text_measures,
                turn_reads,
                turn_writes,
                last_instance_update,
            };
            println!("{}", serde_json::to_string(&row).unwrap());
        }
    }

    let retained_nodes_steady = session.shown.tables().items.len();
    let n = args.steps as f64;
    let summary = FillSummary {
        kind: "summary",
        mode: "fill",
        app: "apps/apple-list",
        os: env::consts::OS,
        arch: env::consts::ARCH,
        pinned_cpu: args.pin,
        observed_cpu: current_cpu(),
        viewport: [session.viewport.width, session.viewport.height],
        list_port_px: round3(session.port_px),
        row_height_px: ROW_HEIGHT_PX,
        total_rows: session.total_rows,
        mounted_rows_steady,
        retained_nodes_steady,
        rows_per_step: args.rows_per_step,
        warm: args.warm,
        steps: args.steps,
        text_cost_included: false,
        turn_wall_us: summarize_ns_as_us(&wall_ns_all),
        per_row_wall_us: summarize_per_row_us(&wall_ns_all, &rows_created_all),
        turn_cpu_us: summarize_ns_as_us(&cpu_ns_all),
        instructions: summarize_counts(&instr_all),
        rows_created_mean: round3(rows_created_all.iter().sum::<usize>() as f64 / n),
        rows_destroyed_mean: round3(rows_destroyed_all.iter().sum::<usize>() as f64 / n),
        revision_bytes_mean: round3(rev_bytes_sum as f64 / n),
        kernel_created_mean: round3(kernel_created_sum as f64 / n),
        kernel_destroyed_mean: round3(kernel_destroyed_sum as f64 / n),
        kernel_touched_mean: round3(kernel_touched_sum as f64 / n),
        layout_passes_mean: round3(layout_passes_sum as f64 / n),
        text_measures_mean: round3(text_measures_sum as f64 / n),
    };
    if emit_stdout {
        println!("{}", serde_json::to_string(&summary).unwrap());
    }

    let captured = initial_tables.map(|tables| CapturedScroll {
        session: SESSION_ID,
        generation: session.shown.header.generation,
        capture_viewport: [session.viewport.width, session.viewport.height],
        initial_tables: tables,
        warm_deltas,
        timed_deltas,
        rows_per_step: args.rows_per_step,
    });
    Ok((summary, captured))
}

fn run(args: Args) -> Result<(), String> {
    if let Some(cpu) = args.pin {
        pin_cpu(cpu)?;
    }
    let instr = InstrCounter::new();
    let (_, captured) = run_fill(&args, &instr, args.mode != Mode::Apply)?;
    if let Some(captured) = captured {
        for &target in &args.retained {
            run_apply_reading(&captured, target, args.pin, &instr, true)?;
        }
    }
    Ok(())
}

/// Choose the capture viewport before measuring any turn. Keep the requested
/// width, and try smaller heights only when the settled list is too large.
fn open_for_apply(args: &Args) -> Result<Session, String> {
    let min_target = args
        .retained
        .iter()
        .copied()
        .min()
        .ok_or("no --retained target")?;
    let smaller = [620.0, 520.0, 420.0, 320.0]
        .into_iter()
        .filter(|&height| height < args.viewport.height);
    for height in std::iter::once(args.viewport.height).chain(smaller) {
        let viewport = Viewport {
            height,
            ..args.viewport
        };
        let session = Session::open(viewport, args.rows_per_step, args.warm, args.steps)?;
        if session.shown.tables().items.len() <= min_target {
            return Ok(session);
        }
    }
    Err(format!(
        "could not fit base list within minimum --retained target {min_target}; increase --retained or reduce --viewport"
    ))
}

fn main() -> ExitCode {
    let args = match parse_args(env::args()) {
        Ok(Some(a)) => a,
        Ok(None) => {
            eprintln!("{}", usage());
            return ExitCode::SUCCESS;
        }
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    if let Err(err) = run(args) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_steps_cross_window_edges_by_exact_row_count() {
        let args = Args {
            pin: None,
            rows_per_step: 10,
            steps: 12,
            warm: 4,
            mode: Mode::Fill,
            retained: vec![100],
            viewport: DEFAULT_VIEWPORT,
        };
        let instr = InstrCounter::new();
        let (summary, _) = run_fill(&args, &instr, false).unwrap();
        assert_eq!(summary.rows_created_mean, 10.0);
        assert_eq!(summary.rows_destroyed_mean, 10.0);
        assert!(summary.mounted_rows_steady >= 30);
        assert!(summary.revision_bytes_mean > 0.0);
        assert!(summary.turn_wall_us.p50 > 0.0);
    }

    #[test]
    fn apply_mode_replays_real_deltas_at_exact_retained_counts() {
        let args = Args {
            pin: None,
            rows_per_step: 10,
            steps: 8,
            warm: 2,
            mode: Mode::Apply,
            retained: vec![100, 1_000, 8_000],
            viewport: DEFAULT_VIEWPORT,
        };
        let instr = InstrCounter::new();
        let (_, captured) = run_fill(&args, &instr, false).unwrap();
        let captured = captured.unwrap();
        for target in [100, 1_000, 8_000] {
            let summary = run_apply_reading(&captured, target, None, &instr, false).unwrap();
            assert_eq!(summary.retained_nodes, target);
            assert!(summary.retained_sides.total > 0);
            assert!(summary.apply_wall_us.p50 > 0.0);
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn seeded_pin_is_refused_on_macos() {
        let err = pin_cpu(0).unwrap_err();
        assert!(err.contains("not supported on macos"), "{err}");
    }

    #[test]
    fn seeded_zero_rows_per_step_and_unknown_flags_are_refused() {
        let err = parse_args(["bin", "--rows-per-step", "0"].map(String::from)).unwrap_err();
        assert!(err.contains("at least 1"), "{err}");
        let err = parse_args(["bin", "--bogus"].map(String::from)).unwrap_err();
        assert!(err.contains("unknown argument"), "{err}");
    }

    #[test]
    fn seeded_compensating_row_counts_are_refused() {
        let pairs = [(7, 7), (13, 13), (10, 7), (7, 10)];
        let denied = pairs
            .map(|(created, destroyed)| require_exact_rows(0, 10, created, destroyed).unwrap_err());
        for ((created, destroyed), message) in pairs.into_iter().zip(denied) {
            assert_eq!(
                message,
                format!(
                    "step 0 created {created} and destroyed {destroyed} rows; expected 10 of each"
                )
            );
        }
        require_exact_rows(0, 10, 10, 10).unwrap();
    }
}
