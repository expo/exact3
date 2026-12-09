//! Cost of a development style observation beside the turn that mounted the rows.
#![cfg(target_os = "macos")]
use exact_core_engine::{Compiled, CoreEngine};
use exact_engine_api::{Answered, Engine, Question, Reply, Verdict};
use exact_style::StyleRead;
use serde_json::json;

fn instructions() -> u64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    assert_eq!(
        unsafe { libc::proc_pid_rusage(std::process::id() as i32, 4, usage.as_mut_ptr().cast()) },
        0
    );
    let count = unsafe { usage.assume_init() }.ri_instructions;
    assert!(count > 0, "use a host exposing retired instructions");
    count
}
#[test]
#[ignore = "release instruction reading runs alone on macOS"]
fn one_why_read_cost() {
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.contract");
    let compiled = Compiled::new(&app).unwrap();
    let mut samples = vec![];
    for _ in 0..7 {
        let mut engine = CoreEngine::compiled(&compiled, 1).unwrap();
        engine.open("/").unwrap();
        let node = engine.scene()[0].node.unwrap();
        let before = instructions();
        let trace = engine.style_trace(node, "row_gap").unwrap();
        let read = instructions() - before;
        assert!(!trace.is_empty());
        samples.push(read);
    }
    println!("WHY_READ notes row_gap instructions={}; minimum of seven single reads, including source compilation", samples.into_iter().min().unwrap());
}
#[test]
#[ignore = "release instruction reading runs alone on macOS"]
fn notes_origins_cost() {
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.contract");
    let compiled = Compiled::new(&app).unwrap();
    let (plan, map) = contract::compile_path_mapped(&app).unwrap();
    let encoded = map
        .development_table(&plan.encode(), app.parent().unwrap())
        .unwrap()
        .len();
    for n in [10, 100, 1000] {
        let mut samples = vec![];
        for _ in 0..7 {
            let mut engine = CoreEngine::compiled(&compiled, 1).unwrap();
            engine.open("/").unwrap();
            let work = engine.take_work();
            assert_eq!(work.len(), 1);
            let body = serde_json::to_vec(
                &(1..=n)
                    .map(|id| json!({"id":id,"title":format!("Note {id}")}))
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            let before = instructions();
            assert_eq!(
                engine.deliver(
                    &work[0].capability,
                    Reply::Response {
                        status: 200,
                        headers: vec![],
                        body
                    }
                ),
                Verdict::Accepted
            );
            let turn = instructions() - before;
            let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
                test_id: format!("row-{n}"),
            }) else {
                panic!("the load must mount every row")
            };
            let before = instructions();
            let traces =
                ["text_color", "row_gap", "opacity"].map(|p| engine.style_trace(node, p).unwrap());
            let read = instructions() - before;
            let bytes = serde_json::to_vec(&traces).unwrap().len();
            samples.push((read, turn, bytes, engine.scene().len()));
        }
        samples.sort_unstable();
        let (read, turn, bytes, nodes) = samples[0];
        println!("ORIGINS rows={n} nodes={nodes} table={encoded} table_bytes/node={:.2} observed_trace_bytes={bytes} read_instructions={read} turn_instructions={turn} ratio={:.4}; no per-turn style snapshot",encoded as f64/nodes as f64,read as f64/turn as f64);
        assert!(nodes > n, "every row must be mounted");
    }
}

#[test]
#[ignore = "release instruction reading runs alone on macOS"]
fn token_and_inheritance_changes_cost() {
    use exact_engine_api::Event;
    use exact_style_api::StyleOrigin;
    let app = std::env::temp_dir().join(format!("style-turns-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        include_str!("style_origins/turns.contract"),
    )
    .unwrap();
    let design = include_str!("style_origins/turns.forma");
    std::fs::write(app.join("app.forma"), design).unwrap();
    let compiled = Compiled::new(&app.join("app.contract")).unwrap();
    fn node(engine: &mut CoreEngine, id: String) -> u32 {
        let Answered::Node(Some(node)) = engine.sync(Question::Find { test_id: id }).unwrap()
        else {
            panic!("every generated row must mount")
        };
        node
    }
    for n in [10, 100, 1000] {
        let mut samples = vec![];
        for _ in 0..7 {
            std::fs::write(app.join("app.forma"), design).unwrap();
            let mut engine = CoreEngine::compiled(&compiled, 1).unwrap();
            engine.open("/").unwrap();
            let work = engine.take_work();
            assert_eq!(work.len(), 1);
            let body = serde_json::to_vec(
                &(1..=n)
                    .map(|id| json!({"id":id,"title":format!("Row {id}")}))
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            assert_eq!(
                engine.deliver(
                    &work[0].capability,
                    Reply::Response {
                        status: 200,
                        headers: vec![],
                        body
                    }
                ),
                Verdict::Accepted
            );
            let flip = node(&mut engine, "flip".into());
            let root = node(&mut engine, "root".into());
            let rows = (1..=n)
                .map(|id| node(&mut engine, format!("row-{id}")))
                .collect::<Vec<_>>();
            let turns = engine.turns(0).len();
            let before = instructions();
            assert_eq!(engine.post(Event::Press { node: flip }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
            let inherited = instructions() - before;
            assert_eq!(engine.turns(0).len(), turns + 1);
            let before = instructions();
            assert!(
                matches!(engine.sync(Question::SetToken { name: "base".into(), value: "#b91c1c".into() }), Ok(Answered::Texts(diff)) if !diff.is_empty())
            );
            let token = instructions() - before;
            assert_eq!(engine.turns(0).len(), turns + 1);
            let (plan, map) = contract::compile_path_mapped(&app.join("app.contract")).unwrap();
            let table = map.development_table(&plan.encode(), &app).unwrap();
            let before = instructions();
            for &row in &rows {
                let direction = engine.style_trace_from(row, "direction", &table).unwrap();
                assert_eq!(direction[0].value, "rtl");
                assert!(
                    matches!(direction[0].origin, StyleOrigin::Inherited { node, .. } if node == root)
                );
                let color = engine.style_trace_from(row, "text_color", &table).unwrap();
                assert_eq!(color[0].value, "#b91c1cff");
                assert!(
                    matches!(&color[0].origin, StyleOrigin::Token { links, .. } if links.len() == 2)
                );
            }
            let observation = instructions() - before;
            assert_eq!(rows.len(), n);
            samples.push((inherited, token, observation));
        }
        let inheritance = samples.iter().map(|s| s.0).min().unwrap();
        let token = samples.iter().map(|s| s.1).min().unwrap();
        let observation = samples.iter().map(|s| s.2).min().unwrap();
        println!("STYLE_TURNS rows={n} accepted_inherited={n} accepted_token={n} inheritance_turn_instructions={inheritance} token_edit_instructions={token} all_row_observation_instructions={observation}; minima of seven samples; token edit includes compiler and file writes");
    }
    std::fs::remove_dir_all(app).unwrap();
}
