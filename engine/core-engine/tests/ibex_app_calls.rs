#![cfg(feature = "ibex-carrier")]

use exact_core_engine::ibex_carrier::drive_ibex_calls;
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{
    Acknowledgement, Engine, Event, Metrics, StyledPlatform, Verdict, Viewport,
};
use exact_js_api::EngineConfig;
use exact_js_ibex_compile::compile_module;
use exact_scene::{Kind, Snapshot, Target, Text};

struct FixedMeasure;
impl StyledPlatform for FixedMeasure {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs[0].style.font_size;
        Metrics::new(text.chars().count() as f32 * size * 0.5, size, size * 0.8)
    }
}

const NOTES_CONTRACT: &str = r#"
type Summary = {
  title: string,
  words: number,
}

component NotesApp:
  state query = "roadmap"
  resource summary = summarizeNote(query) as shape Summary else empty()
  action switchQuery:
    query = query == "roadmap" ? "shipping notes ok" : "roadmap"
  view:
    column:
      button press=switchQuery testId="switch":
        text "Switch"
      text `Title: ${summary.title}`
      text `Words: ${summary.words}`
"#;

const NOTES_TS: &str = r#"
let turnLeak = 0;
export function summarizeNote(query: string): { title: string; words: number } {
  turnLeak += 1;
  const parts = query.trim().split(/\s+/).filter((w) => w.length > 0);
  return {
    title: `${query.toUpperCase()}#${turnLeak}`,
    words: parts.length,
  };
}
"#;

fn scene_texts(snapshot: &Snapshot) -> Vec<String> {
    snapshot
        .reading_order()
        .into_iter()
        .filter_map(|id| snapshot.row::<Text>(id).map(|(_, text)| text.clone()))
        .collect()
}

fn button_target(snapshot: &Snapshot) -> Target {
    let id = snapshot
        .reading_order()
        .into_iter()
        .find(|&id| {
            snapshot
                .item(id)
                .is_some_and(|item| item.node.kind == Kind::Button as u32)
        })
        .expect("switch button in snapshot");
    let item = snapshot.item(id).unwrap();
    Target::new(snapshot.header.revision, id, item.node.generation)
}

#[test]
fn core_engine_drives_precompiled_ibex_app_calls_end_to_end() {
    let plan = contract::compile(NOTES_CONTRACT).expect("compile notes contract");
    let ibc = compile_module("app.ts", NOTES_TS).expect("compile app.ts to .ibc");
    assert!(ibc.bytes.starts_with(b"IBC0"));

    let mut engine = CoreEngine::new(
        plan,
        1,
        HostInputs {
            viewport: Viewport {
                width: 390.0,
                height: 844.0,
                font: 17.0,
            },
            platform: Box::new(FixedMeasure),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .expect("boot core engine");
    let mut carrier = engine
        .open_ibex_carrier(ibc.bytes, EngineConfig::default())
        .expect("open ibex carrier");

    engine.open("/").expect("open root route");
    let verdicts = drive_ibex_calls(&mut engine, &mut carrier);
    assert_eq!(verdicts, vec![Verdict::Accepted]);

    let mut snapshot = Snapshot::default();
    let rev1 = engine
        .take_revision()
        .expect("take initial revision")
        .expect("initial revision present");
    snapshot.apply(&rev1).expect("apply initial revision");
    assert_eq!(
        engine.acknowledge(Acknowledgement {
            session: rev1.header.session,
            revision: rev1.header.revision,
            generation: rev1.header.generation,
        }),
        Verdict::Accepted
    );
    let texts1 = scene_texts(&snapshot);
    assert!(
        texts1.iter().any(|t| t == "Title: ROADMAP#1"),
        "expected initial ibex call title in {texts1:?}"
    );
    assert!(
        texts1.iter().any(|t| t == "Words: 1"),
        "expected initial word count in {texts1:?}"
    );

    // Press the switch button -> CoreEngine issues a second app call -> IbexAppCarrier resets
    // via Pair C RealmTemplate (so `turnLeak` is strictly isolated and resets to 1!).
    let target = button_target(&snapshot);
    assert_eq!(
        engine.post(Event::Shown {
            revision: target.revision,
            generation: target.generation,
            input: Box::new(Event::Press { node: target.node }),
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let verdicts2 = drive_ibex_calls(&mut engine, &mut carrier);
    assert_eq!(verdicts2, vec![Verdict::Accepted]);
    assert_eq!(carrier.engine().template_resets(), 2);

    let rev2 = engine
        .take_revision()
        .expect("take updated revision")
        .expect("updated revision present");
    snapshot.apply(&rev2).expect("apply updated revision");
    let texts2 = scene_texts(&snapshot);
    assert!(
        texts2.iter().any(|t| t == "Title: SHIPPING NOTES OK#1"),
        "expected stateless Pair C isolation (#1) in {texts2:?}"
    );
    assert!(
        texts2.iter().any(|t| t == "Words: 3"),
        "expected updated word count in {texts2:?}"
    );
}
