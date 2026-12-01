use super::*;

const DEPENDENT: &str = r#"source read(id: string) as shape string
  url "https://items.example/{id}"
component App
  state ids = ["p"]
  state others = ["o"]
  resource a = read(x) for x in ids as shape string
  resource b = read(y) for y in a as shape string
  resource c = read(z) for z in others as shape string
  view
    column
      text `${a.join(",")}|${b.join(",")}|${c.join(",")}` height=24
"#;

#[test]
fn a_resource_dependent_list_releases_work_in_member_row_order() {
    let mut f = fixture(DEPENDENT);
    f.kind = plans::Kind::Fetch;
    let mut reference = current(&f.plan);
    let opened = step(&mut reference, Input::Open("/"));
    let ordered: Vec<_> = opened
        .releases
        .iter()
        .map(|r| {
            let Release::Http(w) = r else {
                panic!("expected HTTP work")
            };
            (
                w.target.as_str(),
                w.url.strip_prefix("https://items.example").unwrap(),
            )
        })
        .collect();
    assert_eq!(ordered, [("a", "/p"), ("c", "/o"), ("b", "/")]);
    let landed = step(&mut reference, Input::Reply(1, Answer::Bytes(br#""X""#)));
    assert_eq!(landed.outcome, Outcome::Delivery(Verdict::Accepted));
    assert!(landed
        .texts
        .values()
        .any(|text| *text == Ok(Answered::Texts(vec!["||X".into()]))));
    compare(
        &f,
        &[Input::Reply(1, Answer::Bytes(br#""X""#))],
        strict::Seed::None,
    )
    .unwrap();
}

#[test]
fn forward_derive_releases_members_in_settlement_order() {
    let f = fixture(
        r#"source read(id: string) as shape string
  url "https://items.example/{id}"
component App
  state ids = ["p"]
  state others = ["o"]
  derive listed = copied
  derive copied = ids
  resource a = read(x) for x in listed as shape string
  resource c = read(z) for z in others as shape string
  view
    column
      text `${a.join(",")}|${c.join(",")}` height=24
"#,
    );
    let (core, reference) = hosts(&f.plan, false).unwrap();
    fn observe<E: Engine + Deadlines>(
        mut host: Carrier<E>,
    ) -> (Vec<(String, String)>, Vec<String>) {
        let open = step(&mut host, Input::Open("/"));
        let work = open
            .releases
            .iter()
            .map(|r| {
                let Release::Http(w) = r else {
                    panic!("expected HTTP work")
                };
                (w.target.clone(), w.url.clone())
            })
            .collect();
        let reply = step(&mut host, Input::Reply(0, Answer::Bytes(br#""X""#)));
        assert_eq!(reply.outcome, Outcome::Delivery(Verdict::Accepted));
        let frames = [open, reply]
            .iter()
            .map(|r| {
                r.texts
                    .values()
                    .find_map(|v| match v {
                        Ok(Answered::Texts(t)) if t.iter().any(|s| s.contains('|')) => {
                            Some(t.concat())
                        }
                        _ => None,
                    })
                    .unwrap()
            })
            .collect();
        (work, frames)
    }
    let current = observe(Carrier::new(reference, |_| Vec::new()));
    let core = observe(Carrier::new(core, Calls::take_calls));
    assert_eq!(
        current.0,
        [
            ("c".into(), "https://items.example/o".into()),
            ("a".into(), "https://items.example/p".into())
        ]
    );
    assert_eq!(current.1, ["|", "|X"]);
    println!("current {current:?} core {core:?}");
    assert_eq!(core, current);
}

#[test]
fn an_index_reply_opens_one_request_per_id() {
    let source = r#"source list() as shape string[]
  url "https://items.example/index"
source get(id: string) as shape string
  url "https://items.example/{id}"
component App
  resource index = list() as shape string[]
  resource items = get(id) for id in index as shape string
  view
    column
      text items.join(",") height=24
"#;
    let mut f = fixture(source);
    f.kind = plans::Kind::Fetch;
    let ids = Answer::Bytes(br#"["a","b"]"#);
    let mut reference = current(&f.plan);
    step(&mut reference, Input::Open("/"));
    let joined = step(&mut reference, Input::Reply(0, ids));
    let urls: Vec<_> = joined
        .releases
        .iter()
        .map(|r| match r {
            Release::Http(w) => (w.target.as_str(), w.url.as_str()),
            _ => panic!("expected index members"),
        })
        .collect();
    assert_eq!(
        urls,
        [
            ("items", "https://items.example/a"),
            ("items", "https://items.example/b")
        ]
    );
    compare(
        &f,
        &[
            Input::Reply(0, ids),
            Input::Drain(true, Answer::Bytes(br#""X""#)),
        ],
        strict::Seed::None,
    )
    .unwrap();
}

#[test]
fn joins_follow_the_current_branch_and_the_rows_available_in_this_turn() {
    let source = r#"source read(id: string) as shape string
  url "https://items.example/{id}"
component App
  state ids = ["a"]
  state producers = ["p"]
  state late = false
  derive delayed = middle
  derive middle = copied
  derive copied = ids
  resource first = read(x) for x in producers as shape string
  resource timed = read(x) for x in delayed as shape string
  resource dependent = read(x) for x in (first.length > 0 ? ids : producers) as shape string
  resource either = read(x) for x in (late ? delayed : ids) key=(late ? x + first.join(",") : x) as shape string
  action extend
    ids = ["a", "b"]
    late = true
  action clear
    producers = []
    ids = []
  action refill
    producers = ["q", "r"]
    ids = ["c", "d", "e"]
    late = false
  view
    column
      text `${first.join(",")}|${timed.join(",")}|${dependent.join(",")}|${either.join(",")}` height=24
      button "Extend" press=extend testId="extend" width=96 height=32
      button "Clear" press=clear testId="clear" width=96 height=32
      button "Refill" press=refill testId="refill" width=96 height=32
"#;
    let mut f = fixture(source);
    f.kind = plans::Kind::Fetch;
    let ok = Answer::Bytes(br#""X""#);
    let steps = [
        Input::Drain(false, ok),
        Input::Press("extend"),
        Input::Drain(true, ok),
        Input::Press("clear"),
        Input::Press("refill"),
        Input::Drain(false, ok),
    ];
    compare(&f, &steps, strict::Seed::None).unwrap();
}

#[test]
fn a_member_argument_delays_the_aggregate_and_preserves_the_join_sweep() {
    let source = r#"source read(id: string) as shape string
  url "https://items.example/{id}"
component App
  state suffix = "s"
  state ids = ["p"]
  derive late = middle
  derive middle = copied
  derive copied = base
  derive base = suffix
  resource first = read(x + late) for x in ids as shape string
  resource follower = read(x) for x in first as shape string
  resource rival = read(x) for x in [late] as shape string
  resource immediate = read(x) for x in ids as shape string
  view
    column
      text `${first.join(",")}|${follower.join(",")}|${rival.join(",")}|${immediate.join(",")}` height=24
"#;
    let mut f = fixture(source);
    f.kind = plans::Kind::Fetch;
    let opened = step(&mut current(&f.plan), Input::Open("/"));
    let targets: Vec<_> = opened
        .releases
        .iter()
        .map(|r| match r {
            Release::Http(w) => &*w.target,
            _ => panic!("expected member request"),
        })
        .collect();
    assert_eq!(targets, ["first", "immediate", "rival", "follower"]);
    compare(
        &f,
        &[Input::Drain(false, Answer::Bytes(br#""X""#))],
        strict::Seed::None,
    )
    .unwrap();
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Read {
    State,
    Route,
    Plain,
    Family,
}

const NAMES: [&str; 4] = ["first", "second", "third", "fourth"];

fn program(
    order: &[usize],
    read: Read,
    key: bool,
    depth: usize,
    plain_at: usize,
) -> plans::Fixture {
    let source = r#"routes nav
  home "/"
  item "/b"
source read(id: string) as shape string
  url "https://items.example/{id}"
component App
  state ids = ["p"]
  state wide = false
"#;
    let expr = match (read, key) {
        (Read::State, false) => "ids",
        (Read::State, true) => "wide.toString()",
        (Read::Route, false) => r#"(top(nav).name == "home" ? ids : ["item"])"#,
        (Read::Route, true) => "top(nav).name",
        (Read::Plain, false) => r#"(wide ? [plain, "q"] : [plain])"#,
        (Read::Plain, true) => "plain",
        (Read::Family, false) => "first",
        (Read::Family, true) => r#"first.join(",")"#,
    };
    let mut body = source.to_string();
    for i in 0..depth {
        let rhs = if i + 1 == depth {
            expr.into()
        } else {
            format!("d{}", i + 1)
        };
        body.push_str(&format!("  derive d{i} = {rhs}\n"));
    }
    let operand = if depth == 0 { expr } else { "d0" };
    let (list, key_clause) = if key {
        ("ids", format!(" key=(x + {operand})"))
    } else {
        (operand, String::new())
    };
    let plain = "  resource plain = read(\"index\") as shape string\n";
    for (position, &i) in order.iter().enumerate() {
        if read == Read::Plain && position == plain_at {
            body.push_str(plain);
        }
        let name = NAMES[i];
        if i == 1 {
            body.push_str(&format!(
                "  resource {name} = read(x) for x in {list}{key_clause} as shape string\n"
            ));
        } else {
            body.push_str(&format!(
                "  resource {name} = read(x) for x in ids as shape string\n"
            ));
        }
    }
    if read == Read::Plain && plain_at == order.len() {
        body.push_str(plain);
    }
    body.push_str(
        r#"  action add
    ids = ["p", "q"]
    wide = true
  action retry
    refresh second
  view
    column
"#,
    );
    for name in &NAMES[..order.len()] {
        body.push_str(&format!("      text {name}.join(\",\") height=24\n"));
    }
    body.push_str(
        r#"      button "Add" press=add testId="add" width=96 height=32
      button "Retry" press=retry testId="retry" width=96 height=32
"#,
    );
    plans::Fixture {
        name: format!("{order:?} {read:?} key={key} depth={depth} plain_at={plain_at}"),
        plan: contract::compile(&body).unwrap_or_else(|e| panic!("{e:?}\n{body}")),
        kind: plans::Kind::Fetch,
    }
}

fn orders(prefix: &mut Vec<usize>, n: usize, draw: &mut impl FnMut(&[usize])) {
    if prefix.len() == n {
        draw(prefix);
    } else {
        for i in 0..n {
            if !prefix.contains(&i) {
                prefix.push(i);
                orders(prefix, n, draw);
                prefix.pop();
            }
        }
    }
}

// A stock typography baseline can fall between grid points. Repeat a unit case
// with only that metric rounded, so every request frame must then be bit-equal.
fn member_schedule(f: &plans::Fixture, steps: &[Input]) -> Ran {
    let stock = run_named(f, "members", steps, true, strict::Seed::None);
    if !cfg!(exact_typography) || !matches!(stock, Ran::Class("unit", None)) {
        return stock;
    }
    run_schedule(
        f,
        "members",
        steps,
        || {
            Carrier::new(
                reference_measured(&f.plan, VIEWPORT, Box::new(GridBaseline)).unwrap(),
                |_| Vec::new(),
            )
        },
        grid_baseline_inputs(),
        true,
        strict::Seed::None,
    )
}

#[test]
fn drawn_member_dependencies_agree_in_work_frames_and_verdicts() {
    let mut totals = BTreeMap::new();
    let mut shortest = BTreeMap::new();
    for n in 2..=4 {
        orders(&mut Vec::new(), n, &mut |order| {
            for read in [Read::State, Read::Route, Read::Plain, Read::Family] {
                for key in [false, true] {
                    for depth in 0..=4 {
                        for position in 0..=if read == Read::Plain { n } else { 0 } {
                            let f = program(order, read, key, depth, position);
                            let answer = Answer::Bytes(br#""X""#);
                            let steps = [
                                Input::Drain(false, answer),
                                Input::Press("add"),
                                Input::Drain(true, Answer::Bytes(br#""Y""#)),
                                Input::Press("retry"),
                                Input::Drain(false, answer),
                                Input::Open("/b"),
                                Input::Drain(false, answer),
                            ];
                            let class = match member_schedule(&f, &steps) {
                                Ran::Class("equal", None) => "equal".into(),
                                Ran::Refused(keys) => format!("refused {keys:?}"),
                                Ran::Class(_, Some(detail)) => {
                                    let class = format!("{read:?} key={key}");
                                    shortest.entry(class.clone()).or_insert((f.name, detail));
                                    class
                                }
                                _ => panic!("{}", f.name),
                            };
                            *totals.entry(class).or_insert(0) += 1;
                        }
                    }
                }
            }
        });
    }
    println!("totals {totals:?}; first difference in each family {shortest:#?}");
    assert_eq!(totals, BTreeMap::from([("equal".into(), 2460)]));
}
