//! Exact3 native Contract (`CoreEngine`) benchmark baseline for apples-to-apples comparison
//! against React Native compatibility mode on `ibex3`.

use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::StyleColumn;
use exact_engine_api::{
    Acknowledgement, Answered, Engine, Event, Measurement, Metrics, Question, Reply,
    StyledPlatform, Verdict, DEFAULT_VIEWPORT,
};
use exact_plan::Plan;
use exact_scene::Snapshot;
use std::time::Instant;

#[cfg(feature = "host-compilers")]
const CONTRACT_LIST_SRC: &str = r#"
shape RowItem
  id: number
  label: string

source initialRows() as shape RowItem[]
  url "https://bench.example/rows"

component BenchList
  resource items = initialRows() as shape RowItem[] else empty()
  state targetId = 42
  state count = 0
  action bump(id: number)
    targetId = id
    count = count + 1
  view
    column gap=4 padding=12 width="100%" testId="bench-root"
      for item in items key=item.id
        row justify-content="space-between" align-items="center" padding=8 testId=`row-${item.id}`
          text `${item.label}: ${item.id == targetId ? count : 0}` testId=`row-text-${item.id}`
          button press=bump(item.id) testId=`row-btn-${item.id}`
            text "+1"
"#;

struct GridPlatform;

impl StyledPlatform for GridPlatform {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let size = r.runs.first().map_or(16.0, |run| run.style.font_size);
        let chars: usize = r.runs.iter().map(|run| run.text.chars().count()).sum();
        let width = (chars as f32 * size * 0.55).max(1.0);
        Metrics {
            width,
            height: (size * 1.25).ceil(),
            baseline: (size * 0.85).ceil(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ContractBenchResult {
    pub row_count: usize,
    pub plan_bytes: usize,
    pub compile_ms: f64,
    pub mount_ms: f64,
    pub scene_nodes: usize,
    pub update_median_us: f64,
    pub update_p95_us: f64,
    pub last_delta_texts: usize,
    pub last_delta_nodes: usize,
}

fn flush(
    engine: &mut CoreEngine,
    snapshot: &mut Snapshot,
) -> Result<Option<exact_scene::Revision>, String> {
    let Some(rev) = engine.take_revision()? else {
        return Ok(None);
    };
    snapshot.apply(&rev)?;
    let ack = Acknowledgement {
        session: rev.header.session,
        generation: rev.header.generation,
        revision: rev.header.revision,
    };
    let verdict = engine.acknowledge(ack);
    if verdict != Verdict::Accepted {
        return Err(format!(
            "Contract CoreEngine acknowledge failed: {verdict:?}"
        ));
    }
    Ok(Some(rev))
}

#[cfg(feature = "host-compilers")]
pub fn compile_contract_list_plan() -> Result<Vec<u8>, String> {
    let compiled =
        contract::compile(CONTRACT_LIST_SRC).map_err(|e| format!("contract compile: {e:?}"))?;
    Ok(compiled.encode())
}

#[cfg(feature = "host-compilers")]
pub fn run_contract_list_bench(
    row_count: usize,
    iterations: usize,
) -> Result<ContractBenchResult, String> {
    let t_compile = Instant::now();
    let plan_bytes = compile_contract_list_plan()?;
    let compile_ms = t_compile.elapsed().as_secs_f64() * 1000.0;
    run_contract_list_plan(&plan_bytes, compile_ms, row_count, iterations)
}

pub fn run_contract_list_plan(
    plan_bytes: &[u8],
    compile_ms: f64,
    row_count: usize,
    iterations: usize,
) -> Result<ContractBenchResult, String> {
    let plan = Plan::decode(plan_bytes).map_err(|e| format!("plan decode: {e:?}"))?;

    // Build JSON reply body for initialRows().
    let mut rows_json = String::from("[");
    for i in 0..row_count {
        if i > 0 {
            rows_json.push(',');
        }
        rows_json.push_str(&format!("{{\"id\":{i},\"label\":\"Item {i}\"}}"));
    }
    rows_json.push(']');

    let t_mount = Instant::now();
    let mut engine = CoreEngine::new(
        &plan,
        100 + row_count as u64,
        HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(GridPlatform),
            column: StyleColumn::Web,
        },
    )
    .map_err(|e| format!("CoreEngine::new: {e:?}"))?;
    engine
        .open("/")
        .map_err(|e| format!("CoreEngine::open: {e:?}"))?;
    let mut snapshot = Snapshot::default();
    let _ = flush(&mut engine, &mut snapshot)?;

    let work = engine.take_work();
    let cap = work
        .into_iter()
        .next()
        .ok_or("expected initialRows() work item")?
        .capability;
    let verdict = engine.deliver(
        &cap,
        Reply::Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: rows_json.into_bytes(),
        },
    );
    if verdict != Verdict::Accepted {
        return Err(format!("deliver initialRows failed: {verdict:?}"));
    }
    let rev_rows = flush(&mut engine, &mut snapshot)?.ok_or("expected rows revision")?;
    let mount_ms = t_mount.elapsed().as_secs_f64() * 1000.0;
    let scene_nodes = rev_rows.nodes.len();

    let btn42 = match engine.sync(Question::Find {
        test_id: "row-btn-42".to_string(),
    }) {
        Ok(Answered::Node(Some(id))) => id,
        other => {
            return Err(format!(
                "row-btn-42 not found in Contract CoreEngine: {other:?}"
            ))
        }
    };

    let mut samples_us = Vec::with_capacity(iterations);
    let mut last_delta_texts = 0;
    let mut last_delta_nodes = 0;
    for _ in 0..iterations {
        let t = Instant::now();
        assert_eq!(engine.post(Event::Press { node: btn42 }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let rev = flush(&mut engine, &mut snapshot)?.ok_or("expected Contract update delta")?;
        let elapsed_us = t.elapsed().as_secs_f64() * 1e6;
        last_delta_texts = rev.texts.len();
        last_delta_nodes = rev.nodes.len();
        samples_us.push(elapsed_us);
    }
    samples_us.sort_by(|a, b| a.total_cmp(b));

    let text42 = match engine.sync(Question::Find {
        test_id: "row-text-42".to_string(),
    }) {
        Ok(Answered::Node(Some(id))) => id,
        other => return Err(format!("row-text-42 not found: {other:?}")),
    };
    let final_text = match engine.sync(Question::Text { node: text42 }) {
        Ok(Answered::Texts(v)) => v.join(" "),
        other => return Err(format!("row-text-42 text failed: {other:?}")),
    };
    if final_text != format!("Item 42: {iterations}") {
        return Err(format!(
            "Contract row-text-42 mismatch: expected 'Item 42: {iterations}', got {final_text:?}"
        ));
    }

    Ok(ContractBenchResult {
        row_count,
        plan_bytes: plan_bytes.len(),
        compile_ms,
        mount_ms,
        scene_nodes,
        update_median_us: samples_us[samples_us.len() / 2],
        update_p95_us: samples_us[(samples_us.len() * 95) / 100],
        last_delta_texts,
        last_delta_nodes,
    })
}
