use super::*;
use exact_plan::builder::PlanBuilder;

/// Checking one declared refresh reads one count, independent of the number
/// of retained writers (`LLP 1229.002` D2.4: only succeeded last writer refreshes;
/// failed last writer fires zero refreshes). The seed searches all counts before the same check.
#[test]
fn failed_reply_reads_only_its_refresh_targets() {
    for n in [8, 64] {
        let mut builder = PlanBuilder::default();
        let ids: Vec<_> = (0..n)
            .map(|i| builder.resource(&format!("r{i}"), "read", &[], TypesId(0), None))
            .collect();
        let mutation = builder.mutation("save", SlotsId(0), TypesId(0));
        builder.mutation_refreshes(mutation, &ids[..1]);
        let data: Data = Data {
            refresh_writers: vec![1; n],
            ..Data::default()
        };
        for seed in [false, true] {
            data.refresh_reads.set(0);
            let mut changes = MutationChanges::default();
            let start = std::time::Instant::now();
            if seed {
                for id in &ids[1..] {
                    assert_eq!(data.refresh_count(id.0 as usize), 1);
                }
            }
            changes
                .adjust_refreshes(&data, builder.plan(), 0, -1, Some(true))
                .unwrap();
            let elapsed = start.elapsed();
            let reads = data.refresh_reads.get();
            let bound = |reads| (reads == 1).then_some(()).ok_or(reads);
            assert_eq!(changes.refresh, [0]);
            assert_eq!(bound(reads), if seed { Err(n) } else { Ok(()) });
            println!("{n} retained writers, seed={seed}: {reads} refresh reads in {elapsed:?}");

            // Failed last writer fires ZERO refreshes (`LLP 1229.002` D2.4 / S0(e)).
            let mut failed_changes = MutationChanges::default();
            failed_changes
                .adjust_refreshes(&data, builder.plan(), 0, -1, Some(false))
                .unwrap();
            assert!(
                failed_changes.refresh.is_empty(),
                "failed last writer must fire zero refreshes"
            );
        }
    }
}

/// `LLP 1229.002` D2.4 / S0(e): late superseded parallel reply fires zero `then` or refreshes,
/// and `MutationMode::Newest` coalesces strictly on the single waiting slot without client-side
/// cancellation of an already in-flight write.
#[test]
fn parallel_late_reply_and_newest_waiting_coalesce() {
    let mut builder = PlanBuilder::default();
    let feed = builder.resource("feed", "read", &[], TypesId(0), None);
    let m_par = builder.mutation("par", SlotsId(0), TypesId(0));
    builder.set_mutation_mode(m_par, exact_plan::MutationMode::Parallel);
    builder.mutation_refreshes(m_par, &[feed]);
    let m_new = builder.mutation("newest", SlotsId(1), TypesId(0));
    builder.set_mutation_mode(m_new, exact_plan::MutationMode::Newest);
    builder.mutation_refreshes(m_new, &[feed]);
    let plan = builder.plan();
    let source = plan.mutations[0].name;

    let mut core = exact_core::CoreSession::new(7);
    let mut data: Data = Data {
        resources: vec![Resource {
            name: "feed".into(),
            source: "read".into(),
            ty: TypesId(0),
            context: 0,
            placeholder: Value::NONE,
            args: vec![],
            gate: None,
            mount: None,
            held: Default::default(),
            family: None,
            binding: 0,
            fetch: None,
        }],
        mutations: vec![Mutation::default(), Mutation::default()],
        refresh_writers: vec![0],
        next: 1,
        ..Data::default()
    };

    // 1. Open TWO parallel sends (`seq = 1`, `seq = 2`), settle #2 first, then deliver late #1:
    //    late #1 must fire ZERO refreshes, ZERO value overwrite, and ZERO follow/then!
    let open_par = data
        .mutations(
            plan,
            vec![
                Send {
                    pc: 0,
                    index: 0,
                    source,
                    args: vec![Value::Int(1)],
                    key: None,
                },
                Send {
                    pc: 0,
                    index: 0,
                    source,
                    args: vec![Value::Int(2)],
                    key: None,
                },
            ],
            BTreeSet::new(),
            None,
            None,
        )
        .unwrap();
    let prep = core
        .turn(|t| data.prepare(plan, t, Default::default(), open_par, &|_| unreachable!()))
        .unwrap();
    data.install(prep, 0.);
    let cap1 = data.mutations[0].active[0].0;
    let cap2 = data.mutations[0].active[1].0;

    // Settle #2 first (succeeds -> newest == true -> refreshes feed!).
    let settle2 = data
        .mutations(
            plan,
            vec![],
            BTreeSet::new(),
            None,
            Some((cap2, Ok(Value::Int(200)))),
        )
        .unwrap();
    assert_eq!(settle2.refresh, vec![0]);
    assert_eq!(
        settle2.value,
        Some((SlotsId(0), Value::some(Value::Int(200))))
    );
    let prep2 = core
        .turn(|t| data.prepare(plan, t, Default::default(), settle2, &|_| unreachable!()))
        .unwrap();
    data.install(prep2, 1.);

    // Now deliver late #1 (`seq = 1 < concluded = 2`): conclude() == false -> 0 refreshes, 0 value, 0 follow!
    let late1 = data
        .mutations(
            plan,
            vec![],
            BTreeSet::new(),
            None,
            Some((cap1, Ok(Value::Int(100)))),
        )
        .unwrap();
    assert!(
        late1.refresh.is_empty(),
        "late parallel reply must fire 0 refreshes"
    );
    assert!(
        late1.value.is_none(),
        "late parallel reply must not overwrite value"
    );
    assert!(
        !late1.rows[&0].follow,
        "late parallel reply must not arm follow/then"
    );

    // 2. `MutationMode::Newest`: 1st send opens; 2nd + 3rd coalesce strictly on the waiting slot
    //    WITHOUT cancelling the in-flight 1st send on the client!
    let new_src = plan.mutations[1].name;
    let first_new = data
        .mutations(
            plan,
            vec![Send {
                pc: 0,
                index: 1,
                source: new_src,
                args: vec![Value::Int(1)],
                key: None,
            }],
            BTreeSet::new(),
            None,
            None,
        )
        .unwrap();
    let prep_n1 = core
        .turn(|t| data.prepare(plan, t, Default::default(), first_new, &|_| unreachable!()))
        .unwrap();
    data.install(prep_n1, 2.);

    let next_two = data
        .mutations(
            plan,
            vec![
                Send {
                    pc: 0,
                    index: 1,
                    source: new_src,
                    args: vec![Value::Int(2)],
                    key: None,
                },
                Send {
                    pc: 0,
                    index: 1,
                    source: new_src,
                    args: vec![Value::Int(3)],
                    key: None,
                },
            ],
            BTreeSet::new(),
            None,
            None,
        )
        .unwrap();
    assert!(
        next_two.drops.is_empty(),
        "newest mode must NOT cancel an already in-flight write on the client"
    );
    assert!(
        next_two.opens.is_empty(),
        "waiting sends must not open concurrently while #1 is in flight"
    );
    let row = next_two.rows.get(&1).expect("newest row updated");
    assert_eq!(row.active.len(), 1, "in-flight #1 stays active");
    assert_eq!(row.waiting.len(), 1, "waiting slot coalesces #2 -> #3");
    assert_eq!(
        row.waiting[0].seq, next_two.sent,
        "latest waiting entry is #3"
    );
}

/// Five repeated refreshes and five sends all install into the same two outboxes.
#[test]
fn prepare_reserves_the_entire_release_and_cancellation_batch() {
    let mut builder = PlanBuilder::default();
    let feed = builder.resource("feed", "read", &[], TypesId(0), None);
    let m = builder.mutation("save", SlotsId(0), TypesId(0));
    builder.mutation_refreshes(m, &[feed]);
    let plan = builder.plan();
    let call = || {
        Work::Call(Call {
            target: "save".into(),
            source: "read".into(),
            args: vec![],
        })
    };
    let mut data: Data = Data {
        resources: vec![Resource {
            name: "feed".into(),
            source: "read".into(),
            ty: TypesId(0),
            context: 0,
            placeholder: Value::NONE,
            args: vec![],
            gate: None,
            mount: None,
            held: Default::default(),
            family: None,
            binding: 0,
            fetch: None,
        }],
        mutations: vec![Mutation::default()],
        next: 1,
        ..Data::default()
    };
    let mut changes = MutationChanges {
        refresh: vec![0; 5],
        ..MutationChanges::default()
    };
    changes.rows.insert(0, Mutation::default());
    for seq in 1..=5 {
        changes.opens.push((
            0,
            Pending {
                source: exact_plan::StrId(0),
                fetch: None,
                work: Ok(call()),
                args: Vec::new(),
                key: None,
                seq,
            },
        ));
    }
    let mut core = exact_core::CoreSession::new(7);
    let questions = [(
        0,
        Question::Ask {
            args: vec![],
            work: call(),
        },
    )]
    .into();
    let prepared = core
        .turn(|t| data.prepare(plan, t, questions, changes, &|_| unreachable!()))
        .unwrap();
    assert!(
        data.issued.capacity() >= 10,
        "only {} of ten releases reserved",
        data.issued.capacity()
    );
    assert!(data.events.released.capacity() >= 10);
    assert!(data.cancelled.capacity() >= prepared.cancelled.len());
    assert!(data.events.cancelled.capacity() >= prepared.cancelled.len());
    data.install(prepared, 0.);
    assert_eq!(data.issued.len(), 10);
}
