//! What the walk costs on each app, printed, not checked: `cargo test -p
//! exact-session-verify --release --test readings -- --ignored --nocapture`. A fork is a
//! replay: an engine built from the app compiled once, and its inputs replayed from launch.
use exact_core_engine::{Compiled, CoreEngine};
use exact_engine_api::{Engine, Event};
use exact_session_verify::api::{Evidence, Fact, Outcome};
use exact_session_verify::{verify, Answers, Options};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn tree() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

#[test]
#[ignore = "a reading"]
fn readings() {
    for name in ["hello", "notes", "web-fixture/routes", "caltrain"] {
        let app = tree().join("apps").join(name);
        let answers: Option<Box<dyn Answers>> = (name == "caltrain").then(|| {
            let mut adapter = exact_engine_carrier::Adapter(caltrain_data::Caltrain);
            Box::new(move |s: &str, a: &[u8]| adapter.answer(s, a)) as Box<dyn Answers>
        });
        let start = Instant::now();
        let r = verify(&app, &Options::default(), exact_session::built_carrier(), answers);
        let total = start.elapsed().as_secs_f64() * 1e3;
        let r = r.unwrap();
        let (Outcome::Held { evidence } | Outcome::False { evidence, .. }) =
            r.claim(Fact::NoRuntimeError).outcome()
        else {
            panic!("runtime errors are checked")
        };
        let (Evidence::Tested(w) | Evidence::Exhaustive(w)) = evidence else { panic!() };
        let forks = w.events + w.roots.len() as u64;
        // One fork's parts: the engine built from the app compiled once, its open, and one
        // input; and the compile the walk does once.
        let t = Instant::now();
        let compiled = Compiled::new(&app.join("app.contract")).unwrap();
        let compile = t.elapsed().as_secs_f64() * 1e3;
        let (mut built, mut opened, mut pressed, mut each) = (vec![], vec![], vec![], vec![]);
        for _ in 0..9 {
            // As a fork was built before the walk compiled once: the app compiled each time.
            let t = Instant::now();
            drop(CoreEngine::from_app(&app.join("app.contract"), 1));
            each.push(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            let mut e = match name {
                "caltrain" => None,
                _ => Some(CoreEngine::compiled(&compiled, 1).unwrap()),
            };
            built.push(t.elapsed().as_secs_f64() * 1e3);
            let Some(e) = e.as_mut() else { continue };
            let t = Instant::now();
            e.open("/").unwrap();
            opened.push(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            e.post(Event::Back);
            e.run();
            pressed.push(t.elapsed().as_secs_f64() * 1e3);
        }
        let parts = match name {
            "caltrain" => "built with its calls answered in the walk".to_string(),
            _ => format!(
                "compiled once {compile:.2} ms; engine built {:.2} ms (compiling each time {:.2} ms), open {:.2} ms, one input {:.2} ms",
                median(built),
                median(each),
                median(opened),
                median(pressed)
            ),
        };
        println!(
            "{name}: {} states, {} inputs, depth {} of {}, {} cut, {} ms walk, {total:.2} ms total, {:.1} states/s, {:.2} ms a fork ({parts}); {}",
            w.states,
            w.events,
            w.deepest,
            w.depth,
            w.cut,
            w.elapsed_ms,
            w.states as f64 * 1e3 / w.elapsed_ms.max(1) as f64,
            w.elapsed_ms as f64 / forks as f64,
            r.verdict()
        );
    }
}

/// Replay makes a fork cost in proportion to its depth: the same walk to growing depths on
/// the routes fixture, whose `increment` makes a new state at every depth. A fork's own
/// replay, apart from the walk, is timed at each depth: an open and `depth` presses.
#[test]
#[ignore = "a reading"]
fn depth_readings() {
    let app = tree().join("apps/web-fixture/routes");
    let compiled = Compiled::new(&app.join("app.contract")).unwrap();
    for depth in [1, 2, 3, 4, 5, 6, 8, 10, 12] {
        let mut replays = vec![];
        for _ in 0..9 {
            let t = Instant::now();
            let mut e = CoreEngine::compiled(&compiled, 1).unwrap();
            e.open("/items/1").unwrap();
            let find = exact_engine_api::Question::Find { test_id: "increment".into() };
            let Ok(exact_engine_api::Answered::Node(Some(node))) = e.sync(find) else { panic!() };
            for _ in 0..depth {
                e.post(Event::Press { node });
                e.run();
            }
            replays.push(t.elapsed().as_secs_f64() * 1e3);
        }
        let options = Options { depth, budget: 100_000, ..Options::default() };
        let r = verify(&app, &options, exact_session::built_carrier(), None).unwrap();
        let (Outcome::Held { evidence } | Outcome::False { evidence, .. }) =
            r.claim(Fact::Reachability).outcome()
        else {
            panic!()
        };
        let (Evidence::Tested(w) | Evidence::Exhaustive(w)) = evidence else { panic!() };
        println!(
            "depth {depth}: {} states, {} inputs, {} ms, {:.2} ms a fork; one fork to depth {depth} {:.3} ms; {}",
            w.states,
            w.events,
            w.elapsed_ms,
            w.elapsed_ms as f64 / (w.events + w.roots.len() as u64) as f64,
            median(replays),
            r.claim(Fact::NoRuntimeError).verdict(),
        );
    }
}

/// What a release `exact --session` binary costs, for choosing how its walk survives a panic:
/// `EXACT_SESSION_BINARY=<path> cargo test -p exact-session-verify --release --test readings
/// -- --ignored --nocapture session_binary`. Its start to `ready` (what a walk in a child
/// process pays once, and again after each panic), the median of 2,000 turns through its
/// client, and what journaling a fork before and after it runs costs (two appends).
#[test]
#[ignore = "a reading"]
fn session_binary() {
    use exact_session::api::{Answer, Op};
    use exact_session::client::Client;
    use std::io::{BufRead, BufReader, Write};
    let Some(binary) = std::env::var_os("EXACT_SESSION_BINARY") else {
        panic!("set EXACT_SESSION_BINARY to the combined exact binary to read");
    };
    let app = tree().join("apps/web-fixture/routes");
    let (mut starts, mut turns) = (vec![], vec![]);
    for run in 0..5 {
        let dir = std::env::temp_dir().join(format!("exact-reading-{}-{run}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = Instant::now();
        let mut child = std::process::Command::new(&binary)
            .arg("--session")
            .args([app.as_os_str(), dir.as_os_str()])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "ready");
        let client = Client::connect(&dir).unwrap();
        client.call(Op::Open("/items/1".into())).unwrap();
        starts.push(t.elapsed().as_secs_f64() * 1e3);
        let find = Op::Sync(exact_engine_api::Question::Find { test_id: "increment".into() });
        let Ok(Answer::Answered(exact_engine_api::Answered::Node(Some(node)))) = client.call(find)
        else {
            panic!("no increment")
        };
        for _ in 0..400 {
            let t = Instant::now();
            client.call(Op::Input(Event::Press { node })).unwrap();
            turns.push(t.elapsed().as_secs_f64() * 1e3);
        }
        exact_session::close(&dir).unwrap();
        child.wait().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
    let journal =
        std::env::temp_dir().join(format!("exact-reading-{}.journal", std::process::id()));
    let mut file = std::fs::File::create(&journal).unwrap();
    let t = Instant::now();
    for i in 0..10_000 {
        writeln!(file, "fork open /items/1; press node {i}; back").unwrap();
        writeln!(file, "done").unwrap();
    }
    let append = t.elapsed().as_secs_f64() * 1e3 / 10_000.;
    let _ = std::fs::remove_file(&journal);
    println!(
        "{}: start to ready and open {:.1} ms (median of 5); a turn {:.3} ms (median of 2,000); a fork's two journal appends {:.4} ms",
        Path::new(&binary).display(),
        median(starts),
        median(turns),
        append
    );
}

/// Each app's walk and what it read of each state's scene: the states, how deep the walk
/// went, and the controls and reachability claims as the receipt states them. `cargo test -p
/// exact-session-verify --release --test readings -- --ignored --nocapture scenes`.
#[test]
#[ignore = "a reading"]
fn scenes() {
    let apps = [
        "apps/hello",
        "apps/notes",
        "apps/web-fixture/routes",
        "apps/caltrain",
        "apps/duo-lab",
        "apps/web-fixture/products",
        "apps/web-fixture/feed",
        "apps/web-fixture/pages",
        "apps/web-fixture/events",
        "session/tests/scroll",
        "session/verify/tests/apps/edge",
    ];
    for name in apps {
        let app = tree().join(name);
        let answers: Option<Box<dyn Answers>> = (name == "apps/caltrain").then(|| {
            let mut adapter = exact_engine_carrier::Adapter(caltrain_data::Caltrain);
            Box::new(move |s: &str, a: &[u8]| adapter.answer(s, a)) as Box<dyn Answers>
        });
        let r = match verify(&app, &Options::default(), exact_session::built_carrier(), answers) {
            Ok(r) => r,
            Err(e) => {
                println!("{name}: no receipt: {e:?}");
                continue;
            }
        };
        let walked = r.claims().iter().find_map(|c| match c.outcome() {
            Outcome::Held { evidence } | Outcome::False { evidence, .. } => match evidence {
                Evidence::Tested(w) | Evidence::Exhaustive(w) => Some(w.clone()),
                _ => None,
            },
            _ => None,
        });
        let walked = walked.map_or("no walk evidence".into(), |w| {
            format!("{} states, deepest {} of {}, {} cut", w.states, w.deepest, w.depth, w.cut)
        });
        println!("{name}: {walked}");
        for fact in [Fact::Controls, Fact::Reachability] {
            let claim = serde_json::to_value(r.claim(fact)).unwrap();
            println!("  {claim}");
        }
    }
}
