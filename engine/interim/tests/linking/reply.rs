use super::*;
use exact_engine_api::{Acknowledgement, Cause, Engine, Metrics, Platform, Reply, Turn, Verdict};
use exact_engine_interim::{Interim, Links, ReplyEntry, SelectedLinks, DEFAULT_VIEWPORT};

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
    let open = |source, session, links: Links| {
        let bytes = contract::compile(source).unwrap().encode();
        let reply = links.requests.map(|_| ReplyEntry::LINKED);
        let lists = links.lists.map(|_| SelectedLinks::LIST_FEEDBACK);
        let selected = SelectedLinks::from_registry(links.into(), reply, None, lists);
        let mut engine = Interim::from_plan_selected::<false>(
            &bytes,
            session,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            selected,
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
    // A session whose registry selects no reply entry issued no ticket: it refuses the reply
    // by the verdict it gave before its fulfilment was linked only through that entry.
    for (session, expected) in [(7, Verdict::StaleGeneration), (8, Verdict::WrongSession)] {
        let mut core = open(
            include_str!("../../../../apps/hello/app.contract"),
            session,
            Links::CORE,
        );
        refuses_unissued(&mut core, &work.capability, reply.clone(), expected).unwrap();
    }
    // The seed: the issuing session selects the entry and lands the reply, which the check
    // refuses by its verdict.
    let seed = refuses_unissued(
        &mut source,
        &work.capability,
        reply,
        Verdict::StaleGeneration,
    );
    assert!(seed.unwrap_err().starts_with("verdict Accepted,"));
}

/// Whether `engine` refuses a reply for a ticket it never issued with `expected`, recorded as
/// the delivery's own turn that writes and releases nothing, and publishes nothing.
fn refuses_unissued(
    engine: &mut Interim,
    capability: &exact_engine_interim::Capability,
    reply: Reply,
    expected: Verdict,
) -> Result<(), String> {
    let before = engine.walk().unwrap();
    let recorded = engine.turns(0).len();
    let verdict = engine.deliver(capability, reply);
    if verdict != expected {
        return Err(format!("verdict {verdict:?}, expected {expected:?}"));
    }
    let ticket = <Interim as Engine>::info(capability).ticket;
    one_refused_delivery(&engine.turns(0), recorded, ticket, expected)?;
    let published = engine.take_revision().unwrap().is_some();
    let unchanged = engine.walk().unwrap() == before;
    let work = engine.take_work().len() + engine.take_cancelled().len();
    match (published, unchanged, work) {
        (false, true, 0) => Ok(()),
        found => Err(format!("published, unchanged, work: {found:?}")),
    }
}

/// Whether `turns`, read after a delivery that found `recorded` turns, adds exactly one: the
/// delivery of `ticket`, refused with `expected`, writing and releasing nothing.
fn one_refused_delivery(
    turns: &[Turn],
    recorded: usize,
    ticket: exact_engine_api::Ticket,
    expected: Verdict,
) -> Result<(), String> {
    let [turn] = turns.get(recorded..).unwrap_or_default() else {
        let added = turns.len() as i64 - recorded as i64;
        return Err(format!("{added} turns recorded, expected one"));
    };
    let found = (
        &turn.cause,
        turn.verdict,
        turn.writes.len(),
        turn.released.len(),
    );
    if found != (&Cause::Deliver(ticket), expected, 0, 0) {
        return Err(format!("recorded {found:?}"));
    }
    Ok(())
}

#[test]
fn the_refusal_check_requires_one_new_turn_with_the_capabilitys_ticket() {
    let delivered = |ticket| Turn {
        index: 1,
        cause: Cause::Deliver(ticket),
        reads: vec![],
        writes: vec![],
        verdict: Verdict::StaleGeneration,
        released: vec![],
        cancelled: vec![],
        url: "/".into(),
        arrival: None,
    };
    let open = Turn {
        index: 0,
        cause: Cause::Open("/".into()),
        verdict: Verdict::Accepted,
        ..delivered(0)
    };
    let check = |turns: &[Turn]| one_refused_delivery(turns, 1, 7, Verdict::StaleGeneration);
    assert_eq!(check(&[open.clone(), delivered(7)]), Ok(()));
    // Seeds: a recorder that records another ticket's delivery, one that records the refusal
    // twice, and one that records nothing new after an earlier refusal of the same ticket.
    let other = check(&[open.clone(), delivered(8)]);
    let twice = check(&[open.clone(), delivered(7), delivered(7)]);
    let none = one_refused_delivery(&[open, delivered(7)], 2, 7, Verdict::StaleGeneration);
    for (seed, refused) in [("another ticket", other), ("twice", twice), ("none", none)] {
        assert!(refused.is_err(), "the {seed} seed passed");
    }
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
    for package in ["exact-kernel", "exact-runner"] {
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
