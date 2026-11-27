use super::*;
use exact_engine_api::{Acknowledgement, Engine, Metrics, Platform, Reply, Verdict};
use exact_engine_interim::{Interim, Links, DEFAULT_VIEWPORT};

const ONE_REPLY: &str = include_str!("../fixtures/one_reply.contract");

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

#[test]
fn a_plan_without_reply_sources_refuses_delivery_without_publishing() {
    let open = |source, session, links| {
        let bytes = contract::compile(source).unwrap().encode();
        let mut engine = Interim::from_plan_inputs::<false>(
            &bytes,
            session,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            links,
        )
        .unwrap();
        engine.open("/").unwrap();
        let first = engine.take_revision().unwrap().unwrap().header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(
                first.session,
                first.revision,
                first.generation
            )),
            Verdict::Accepted
        );
        engine
    };
    let mut source = open(ONE_REPLY, 7, Links::ALL);
    let [work] = source.take_work().try_into().unwrap();
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: b"42".to_vec(),
    };
    for (session, expected) in [(7, Verdict::StaleGeneration), (8, Verdict::WrongSession)] {
        let mut core = open(
            include_str!("../../../../apps/hello/app.contract"),
            session,
            Links::CORE,
        );
        let before = core.walk().unwrap();
        assert_eq!(core.deliver(&work.capability, reply.clone()), expected);
        assert_eq!(core.walk().unwrap(), before);
        assert!(core.take_revision().unwrap().is_none());
        assert!(core.take_work().is_empty());
        assert!(core.take_cancelled().is_empty());
    }
    assert_eq!(source.deliver(&work.capability, reply), Verdict::Accepted);
}

fn check_reply_driver(symbols: &str, selected: bool, clock: bool) -> Result<(), String> {
    let fulfilment: Vec<_> = symbols
        .lines()
        .filter(|line| {
            let driver = [
                "::fulfill_reported",
                "::fulfill_now",
                "::fulfill_inner",
                "::collect_replies",
                "::take_reply_work",
                "::admit_reply",
                "::land_observed_reply",
                "::land_reply",
                "::replay_delivery",
                "::take_requests::{closure",
                "IntoIter<exact_runner::request::RequestOut> as core::ops::drop::Drop",
                "RawVec<exact_engine_api::Work<exact_engine_interim::Capability>>",
                "reply_authority::ReplyEpoch>::admit",
            ]
            .iter()
            .any(|name| line.contains(name));
            let book = line.contains("ReplyBook<")
                && ["::admit", "::issue", "::forget"]
                    .iter()
                    .any(|name| line.trim_end().ends_with(name));
            // Clock advancement independently checks whether a delayed ticket is still held.
            let holds = !clock
                && line.contains("exact_runner::runner::Runner<")
                && line.trim_end().ends_with("::holds");
            let tickets = line.contains("u64, exact_model::protocol::Verdict")
                || line.contains("move_to_slice::<exact_model::protocol::Verdict>")
                || holds;
            (driver || book || tickets) && !line.contains("drop_in_place")
        })
        .collect();
    let entries = fulfilment
        .iter()
        .filter(|line| line.trim_end().ends_with("::fulfill_reported"))
        .count();
    if (selected && entries == 1) || (!selected && fulfilment.is_empty()) {
        Ok(())
    } else {
        Err(format!(
            "expected selected = {selected}, found {entries} entries: {fulfilment:?}"
        ))
    }
}

#[test]
fn the_reply_link_check_refuses_an_unselected_body_and_missing_or_duplicate_entries() {
    let entry = "1000 t <exact_runner::runner::Runner<D>>::fulfill_reported";
    let body = "1001 t <exact_runner::runner::Runner<D>>::fulfill_now";
    let tickets = "1002 t <alloc::collections::btree::node::LeafNode<u64, exact_model::protocol::Verdict>>::new";
    assert!(check_reply_driver(body, false, false).is_err());
    assert!(check_reply_driver(tickets, false, false).is_err());
    assert!(check_reply_driver(body, true, false).is_err());
    assert!(check_reply_driver(&format!("{entry}\n{entry}"), true, false).is_err());
    assert!(check_reply_driver(&format!("{entry}\n{body}"), true, false).is_ok());
    assert!(check_reply_driver("", false, false).is_ok());
}

#[test]
#[ignore = "links matched optimized reply products"]
fn reply_products_link_fulfilment_only_by_use() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let mut build = cargo_at(&root, &scratch_parent(&root), false);
    build.args([
        "build",
        "--locked",
        "-p",
        "exact-engine-interim",
        "--release",
        "--config",
        "profile.release.lto=\"fat\"",
        "--config",
        "profile.release.opt-level=\"z\"",
        "--config",
        "profile.release.strip=false",
        "--example",
        "core-host",
        "--example",
        "reply-host",
        "--example",
        "opaque-core",
        "--example",
        "clock-host",
    ]);
    for package in ["exact-kernel", "exact-runner", "taffy"] {
        build.args([
            "--config",
            &format!("profile.release.package.{package}.opt-level=3"),
        ]);
    }
    let binaries = tools::artifacts(&mut build);
    let hello = contract::compile_path_mapped(&root.join("apps/hello/app.contract"))
        .unwrap()
        .0;
    let reply = contract::compile(ONE_REPLY).unwrap();
    let opaque = contract::compile(include_str!("../fixtures/opaque_core.contract")).unwrap();
    let clock = contract::compile(
        "component App\n  state count = 0\n  action add\n    count = count + 1\n  task tick mount\n    after(10, add)\n  view\n    text `${count}`\n",
    )
    .unwrap();
    let output = tempfile::tempdir().unwrap();
    let mut failures = Vec::new();
    for (name, plan, selected, clock) in [
        ("core-host", hello, false, false),
        ("opaque-core", opaque, false, false),
        ("clock-host", clock, false, true),
        ("reply-host", reply, true, false),
    ] {
        let delivered = output.path().join(format!("{name}.plan"));
        let plan = plan.encode();
        let links = exact_engine_interim::Interim::required_links(&plan).unwrap();
        assert_eq!(links.requests.is_some(), selected, "{name} registry");
        std::fs::write(&delivered, plan).unwrap();
        let binary = &binaries[name];
        let result = Command::new(binary).arg(&delivered).output().unwrap();
        if !result.status.success() {
            failures.push(format!(
                "{name}: {}",
                String::from_utf8_lossy(&result.stderr)
            ));
        }
        println!("{name}: {} B .text", text_bytes(binary));
        let symbols = demangled_symbols(binary);
        match check_reply_driver(&symbols, selected, clock) {
            Ok(()) => println!("{name}: {} fulfilment entries", usize::from(selected)),
            Err(error) => failures.push(format!("{name}: {error}")),
        }
        if selected {
            if check_reply_driver(&symbols, false, false).is_ok() {
                failures
                    .push("a product with a selected reply source passed the core check".into());
            }
            let result = Command::new(&binaries["core-host"])
                .arg(&delivered)
                .output()
                .unwrap();
            let error = String::from_utf8_lossy(&result.stderr);
            let reason = "missing links: requests; supply these capability links";
            if result.status.success() || !error.contains(reason) {
                failures.push(format!(
                    "replacement plan: expected {reason}, found {error}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
