use super::*;
use app_sources_catalogue::AppSources;
#[path = "../../../api/tests/completions/private_fields.rs"]
mod fields;

fn alter(field: fields::Field, cap: &mut Capability) {
    match field {
        fields::Field::Session => cap.session += 1,
        fields::Field::Generation => cap.generation += 1,
        fields::Field::Owner => cap.owner += 1,
    }
}

#[test]
fn completion_capability_fields_match_the_inventory() {
    let mut plan =
        contract::compile(include_str!("../../../api/tests/completions/app.contract")).unwrap();
    let mut failures = fields::run(
        &["q-http", "x-executor", "j-reply"],
        || {
            Interim::from_plan(
                &plan.encode(),
                7,
                Box::new(fields::Fixed),
                DEFAULT_VIEWPORT,
                Links::ALL,
            )
            .unwrap()
        },
        |engine| engine.take_work().remove(0).capability,
        alter,
        fields::http,
    );
    plan.fetches.clear();
    failures.extend(fields::run(
        &["q-call"],
        || {
            Calling::<AppSources>::new(
                &plan.encode(),
                7,
                Box::new(fields::Fixed),
                DEFAULT_VIEWPORT,
                Links::ALL,
            )
            .unwrap()
        },
        |engine| engine.take_calls().remove(0).capability,
        alter,
        || {
            Reply::Called(Ok(exact_plan::Value::record(vec![
                exact_plan::Value::Number(9.),
            ])
            .to_bytes()))
        },
    ));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn completion_capability_replaced_owner_with_reused_ticket() {
    let mut plan = contract::compile(include_str!(
        "../../../api/tests/completions/keyed.contract"
    ))
    .unwrap();
    let engine = Interim::from_plan(
        &plan.encode(),
        7,
        Box::new(fields::Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    fields::replaced(
        engine,
        |e| e.take_work().remove(0).capability,
        |cap, ticket| cap.ticket = ticket,
        fields::number,
    );
    plan.fetches.clear();
    let calling = Calling::<AppSources>::new(
        &plan.encode(),
        7,
        Box::new(fields::Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    fields::replaced(
        calling,
        |e| e.take_calls().remove(0).capability,
        |cap, ticket| cap.ticket = ticket,
        || Reply::Called(Ok(exact_plan::Value::Number(9.).to_bytes())),
    );
}

pub(super) fn resource_plan(retained: usize) -> Plan {
    use std::fmt::Write;

    let mut source = String::from(
        "source read(id: number) as shape number\n  url \"https://fixture.example/{id}\"\ncomponent App\n",
    );
    for i in 0..retained {
        writeln!(source, "  resource answer{i} = read({i}) as shape number").unwrap();
    }
    source.push_str("  view\n    column\n");
    for i in 0..retained {
        writeln!(source, "      text `${{answer{i}}}`").unwrap();
    }
    contract::compile(&source).unwrap()
}

#[test]
fn a_reply_counts_retained_effects_and_a_refusal_only_its_trace() {
    use std::time::Instant;

    for retained in [8, 64] {
        let bytes = resource_plan(retained).encode();
        let mut engine = Interim::from_plan(
            &bytes,
            7,
            Box::new(fields::Fixed),
            DEFAULT_VIEWPORT,
            Links::ALL,
        )
        .unwrap();
        engine.open("/").unwrap();
        let work = engine.take_work();
        assert_eq!(work.len(), retained);
        let valid = &work[0].capability;
        let mut invalid = valid.clone();
        invalid.owner += 1;

        for (capability, expected, counts) in [
            (&invalid, Verdict::OwnerGone, [0, 1, 1]),
            (valid, Verdict::Accepted, [retained, 0, 0]),
            (valid, Verdict::Consumed, [0, 1, 1]),
        ] {
            engine.at.reply_cost = [0; 3];
            let start = Instant::now();
            assert_eq!(engine.deliver(capability, fields::number()), expected);
            let observed = engine.at.reply_cost;
            println!("interim {retained} releases: {expected:?}, ticket visits / trace rows / URL bytes {observed:?}, {:?}", start.elapsed());
            assert_eq!(observed, counts);
        }
        // The session admission path has neither a trace nor a body copy on refusal.
        engine.at.reply_cost = [0; 3];
        let refused = engine.deliver_recorded(valid, fields::number(), |_| {
            panic!("a duplicate was copied for replay");
        });
        assert_eq!(refused, Err(Verdict::Consumed));
        assert_eq!(engine.at.reply_cost, [0; 3]);
    }
}

#[test]
fn a_plan_without_requests_skips_ticket_collection() {
    use std::fmt::Write;
    use std::time::Instant;

    for labels in [8, 64] {
        let mut source = String::from("component App\n  view\n    column\n");
        for label in 0..labels {
            writeln!(source, "      text \"Label {label}\"").unwrap();
        }
        let bytes = contract::compile(&source).unwrap().encode();
        let check = |seed| {
            let mut engine = Interim::from_plan_inputs::<false>(
                &bytes,
                7,
                Box::new(fields::Fixed),
                DEFAULT_VIEWPORT,
                Links::CORE,
            )
            .unwrap();
            if seed {
                engine.reply_links = Some(ReplyLinks::LINKED);
            }
            let start = Instant::now();
            engine.open("/").unwrap();
            let revision = engine.take_revision().unwrap().unwrap();
            assert_eq!(revision.nodes.len(), labels + 1);
            let collections = engine.at.request_collections;
            println!(
                "{labels} retained labels: {collections} request collections, {:?}",
                start.elapsed()
            );
            if collections == 0 {
                Ok(())
            } else {
                Err(collections)
            }
        };
        assert_eq!(check(false), Ok(()));
        assert_eq!(check(true), Err(2));
    }
}
