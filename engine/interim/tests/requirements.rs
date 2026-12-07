use exact_engine_api::*;
use exact_engine_interim::{Interim, Links, DEFAULT_VIEWPORT};
use std::path::{Path, PathBuf};
struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}
fn construct(bytes: &[u8], links: Links) -> Result<Interim, String> {
    Interim::from_plan(bytes, 7, Box::new(Fixed), DEFAULT_VIEWPORT, links)
}
fn inputs(path: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            inputs(&path, out);
        } else if path.extension().is_some_and(|e| e == "contract") {
            out.push(path);
        }
    }
}
#[test]
fn requirements_refuse_seeded_router_omission() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let plan = contract::compile_path(&root.join("apps/notes/app.contract")).unwrap();
    let bytes = plan.encode();
    let mut links = Interim::required_links(&bytes).unwrap();
    assert!(construct(&bytes, links).is_ok());
    links.router = None;
    assert!(construct(&bytes, links).err().unwrap().contains("router"));
}

#[test]
fn requirements_refuse_a_router_without_either_binding_installer() {
    use exact_engine_interim::{checked_router, RouterSelection, SelectedRouter};

    fn without_installers(selection: &RouterSelection) -> SelectedRouter {
        SelectedRouter {
            input_bindings: None,
            mounted_scroll_bindings: None,
            ..checked_router(selection)
        }
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let plan = contract::compile_path(&root.join("apps/notes/app.contract")).unwrap();
    let bytes = plan.encode();
    let mut links = Interim::required_links(&bytes).unwrap();
    assert!(construct(&bytes, links).is_ok());
    links.router = Some(without_installers);
    assert_eq!(
        construct(&bytes, links).err().as_deref(),
        Some("missing links: router; supply these capability links")
    );
}
// A 65-deep derive chain in the corpus compiles in about 2 MiB of stack
// unoptimized, which a test thread does not have once this test's own frames
// are below it. The compiler's command runs on an 8 MiB thread, so this does.
#[test]
fn every_compiling_corpus_plan_admits_exactly_its_links_and_refuses_each_removal() {
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(corpus_plans_admit_their_links)
        .unwrap()
        .join()
        .unwrap();
}

fn corpus_plans_admit_their_links() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![];
    for directory in ["apps", "contract/corpus", "contract/reference"] {
        inputs(&root.join(directory), &mut files);
    }
    files.sort();
    let (mut compiled, mut refused, mut removals, mut completed, mut runtime_refused) =
        (0, 0, 0, 0, 0);
    let mut failures = vec![];
    let (mut interactions, mut ported) = (0, 0);
    let mut causes = std::collections::BTreeMap::new();
    for path in &files {
        let plan = match contract::compile_path(path) {
            Ok(p) => p,
            // An origin collection's links are its envelope's plan's: the inner engine the
            // origin engine runs is built over that plan.
            Err(e) if e.id == "lower-collection-port" => {
                match contract::compile_path_ported(path) {
                    // An account origin's engine opens only through the account link, which
                    // answers `exactAccount()`; this host refuses its plan by name.
                    Ok(contract::PortCompiled::Collection(app))
                        if app.plan.account_partition().is_some() =>
                    {
                        let bytes = app.plan.plan().encode();
                        let links = Interim::required_links(&bytes).unwrap();
                        match construct(&bytes, links).err() {
                            Some(error) if error.contains("cannot answer `exactAccount`") => {}
                            other => failures.push(format!(
                                "{}: an account plan was not refused by name: {other:?}",
                                path.display()
                            )),
                        }
                        refused += 1;
                        continue;
                    }
                    Ok(contract::PortCompiled::Collection(app)) => {
                        ported += 1;
                        app.plan.plan().clone()
                    }
                    other => {
                        let other = other.map(|_| "an ordinary plan");
                        failures.push(format!("{}: ported: {other:?}", path.display()));
                        refused += 1;
                        continue;
                    }
                }
            }
            Err(_) => {
                refused += 1;
                continue;
            }
        };
        let bytes = plan.encode();
        let links = Interim::required_links(&bytes).unwrap();
        compiled += 1;
        if let Err(error) = construct(&bytes, links) {
            failures.push(format!("{}: {error}", path.display()));
        }
        macro_rules! remove {
            ($($field:ident),* $(,)?) => {$(
                if links.$field.is_some() {
                    let mut subset = links;
                    subset.$field = None;
                    match construct(&bytes, subset) {
                        Err(error) if error.contains(stringify!($field)) => {},
                        _ => failures.push(format!("{}: removal of {} is not refused by name", path.display(), stringify!($field))),
                    }
                    removals += 1;
                }
            )*};
        }
        remove!(
            requests,
            transport,
            router,
            lists,
            canvas,
            format,
            geometry,
            keyframes,
            components,
            surface_answer,
            grants,
            text_axes
        );
        let url = plan
            .routes
            .iter()
            .map(|r| plan.str(r.pattern))
            .find(|r| !r.contains([':', '*']))
            .unwrap_or("/")
            .to_owned();
        let (driven, errors) = drive(plan, links, &url);
        interactions += driven;
        if errors.is_empty() {
            completed += 1;
        }
        for error in errors {
            let cause = cause(&error);
            *causes.entry(cause).or_insert(0) += 1;
            if missing(&error).is_some() {
                failures.push(format!("{}: {error:?}", path.display()));
            }
            runtime_refused += 1;
        }
    }
    println!("inputs {}, compiled {compiled} ({ported} ported), compile refusals {refused}, removals {removals}, completed {completed}, runtime refusals {runtime_refused}, interactions {interactions}, causes {causes:?}", files.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(compiled + refused, files.len());
    assert!(compiled > 0 && removals > 0);
}

#[test]
fn default_locale_time_runs_without_a_format_link() {
    let plan = contract::compile(
        "component App\n  view\n    text formatTime(0, 0, \"short\") testId=\"time\"\n",
    )
    .unwrap();
    let links = Interim::required_links(&plan.encode()).unwrap();
    assert!(links.format.is_none());
    let mut engine = construct(&plan.encode(), links).unwrap();
    engine.open("/").unwrap();
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "time".into(),
        })
        .unwrap()
    else {
        panic!("missing formatted text")
    };
    assert_eq!(
        engine.sync(Question::Text { node }),
        Ok(Answered::Texts(vec!["12:00 AM".into()]))
    );
}

fn missing(e: &exact_runner::RunnerError) -> Option<&'static str> {
    use exact_runner::{instance::InstanceError, vm::Trap, RunnerError};
    match e {
        RunnerError::Trap(Trap::MissingCapability { capability, .. }) => Some(capability),
        RunnerError::Instance(
            InstanceError::Trap(Trap::MissingCapability { capability, .. })
            | InstanceError::Evaluation {
                trap: Trap::MissingCapability { capability, .. },
                ..
            },
        ) => Some(capability),
        RunnerError::Evaluation { error, .. } | RunnerError::HandlerArguments { error, .. } => {
            missing(error)
        }
        _ => None,
    }
}
fn cause(e: &exact_runner::RunnerError) -> String {
    use exact_runner::RunnerError::*;
    match e {
        Evaluation { error, .. } | HandlerArguments { error, .. } => cause(error),
        other => format!("{other:?}")
            .split(['(', ' ', '{'])
            .next()
            .unwrap()
            .into(),
    }
}
fn drive(
    plan: exact_plan::Plan,
    links: Links,
    url: &str,
) -> (usize, Vec<exact_runner::RunnerError>) {
    let runner_links = exact_runner::RunnerLinks {
        router: links.router.map(|_| exact_runner::routing as _),
        ..links.runner
    };
    let boot = exact_runner::Runner::boot_with_delivery_linked(
        runner_links,
        plan,
        exact_engine_interim::Declared,
        exact_kernel::Kernel::with_monospace(),
        None,
        vec![],
        Default::default(),
        exact_runner::Viewport::sized(390., 844.),
        url,
    );
    let mut runner = match boot {
        Ok(r) => r,
        Err(e) => return (0, vec![e]),
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut driven = 0;
    for _ in 0..32 {
        let next = runner
            .kernel()
            .rows(None)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .find(|id| {
                !seen.contains(id)
                    && runner
                        .handlers_of(*id)
                        .contains(&exact_plan::EventKind::Press)
            });
        let Some(node) = next else { break };
        seen.insert(node);
        driven += 1;
        if let Err(e) = runner.dispatch(node, exact_runner::Event::Press) {
            return (driven, vec![e]);
        }
    }
    (driven, vec![])
}
#[test]
fn requirements_refuse_seeded_geometry_omission_through_a_press() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let plan = contract::compile_path(&root.join("contract/corpus/let.contract")).unwrap();
    let required = |p: &exact_plan::Plan| {
        let mut links = Links::required(p);
        links.geometry = None;
        links
    };
    let (driven, errors) = drive(plan.clone(), required(&plan), "/");
    assert_eq!(driven, 6);
    assert!(
        errors.iter().any(|e| missing(e) == Some("geometry")),
        "missing geometry escaped the check: {errors:?}"
    );
}

#[test]
fn requirements_refuse_seeded_format_omission_in_a_binding() {
    let plan = contract::compile("component App\n  view\n    text (1).toFixed(2)\n").unwrap();
    let mut links = Links::required(&plan);
    links.format = None;
    let (driven, errors) = drive(plan, links, "/");
    assert_eq!(driven, 0);
    assert!(
        errors.iter().any(|e| missing(e) == Some("format")),
        "missing format escaped the check: {errors:?}"
    );
}
