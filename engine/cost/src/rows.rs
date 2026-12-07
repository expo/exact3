use super::*;
pub fn rows_plan() -> Vec<u8> {
    contract::compile(include_str!("rows.contract"))
        .unwrap()
        .encode()
}
pub fn rows_run<E: Engine>(mut e: E, n: usize, turn: usize) -> Sample {
    let body = bodies(n, false);
    let mut snapshot = Snapshot::default();
    e.open("/").unwrap();
    let c = work(&mut e, "GET", "/notes");
    accepted(e.deliver(&c, response(&body)));
    settle(&mut e, &mut snapshot);
    let mut sample = Sample::default();
    if turn == 1 {
        let node = find(&mut e, "row-1");
        sample.phase("press", || event(&mut e, Event::Press { node }));
    } else {
        press(&mut e, "refresh");
        let c = work(&mut e, "PATCH", "/refresh");
        accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
        let c = work(&mut e, "GET", "/notes");
        settle(&mut e, &mut snapshot);
        let body = if turn == 4 {
            serde_json::to_vec(
                &(1..=n)
                    .map(|id| json!({"id":id,"title":format!("Note {id}x")}))
                    .collect::<Vec<_>>(),
            )
            .unwrap()
        } else {
            bodies(n, turn == 3)
        };
        let reply = response(&body);
        sample.phase("list-reply", || accepted(e.deliver(&c, reply)));
    }
    present(&mut e, &mut snapshot, &mut sample);
    sample.texts = snapshot
        .tables()
        .sides
        .texts
        .values()
        .map(|(_, t)| t.clone())
        .collect();
    let expected = if turn == 1 {
        "Note 1 1"
    } else if turn >= 3 {
        "Note 1x 0"
    } else {
        "Note 1 0"
    };
    assert!(
        turn == 2 || sample.texts.iter().any(|t| t == expected),
        "{expected} missing"
    );
    assert_eq!(
        sample.changed,
        if turn == 2 {
            0
        } else if turn == 4 {
            n
        } else {
            1
        }
    );
    sample
}

#[test]
#[ignore = "attributes core row publication instructions on macOS"]
fn row_publication_phases() {
    let awaited: toml::Table = include_str!("../awaited.toml").parse().unwrap();
    for (key, ratio, bound) in positioned_press_laws() {
        law(
            ratio,
            bound,
            awaited["laws"].get(&key).and_then(toml::Value::as_float),
        )
        .unwrap_or_else(|why| panic!("{key}: {why}"));
    }
}

#[cfg(test)]
pub(super) fn positioned_press_laws() -> Vec<(String, f64, f64)> {
    let plan = rows_plan();
    let phases = [
        "raw press",
        "take revision",
        "snapshot apply",
        "acknowledgement",
    ];
    let positions = ["first", "middle", "last"];
    let sizes = [10, 10_000];
    let mut presses = [[0; 3]; 2];
    for (p, position) in positions.into_iter().enumerate() {
        for (s, n) in sizes.into_iter().enumerate() {
            let row = match position {
                "first" => 1,
                "middle" => n / 2 + 1,
                "last" => n,
                _ => unreachable!(),
            };
            let mut minima: [Cost; 4] = std::array::from_fn(|_| Cost {
                instructions: u64::MAX,
                ns: 0,
            });
            for _ in 0..7 {
                let mut e = core_engine(&plan);
                let mut snapshot = Snapshot::default();
                e.open("/").unwrap();
                let c = work(&mut e, "GET", "/notes");
                accepted(e.deliver(&c, response(&bodies(n, false))));
                settle(&mut e, &mut snapshot);

                let node = find(&mut e, &format!("row-{row}"));
                let (_, press) = measured(|| event(&mut e, Event::Press { node }));
                let (revision, take) = measured(|| e.take_revision().unwrap().unwrap());
                let (applied, applier) = measured(|| snapshot.apply(&revision));
                applied.unwrap();
                assert!(snapshot
                    .tables()
                    .sides
                    .texts
                    .values()
                    .any(|(_, text)| text == &format!("Note {row} 1")));
                let h = revision.header;
                let ack = Acknowledgement::new(h.session, h.revision, h.generation);
                let (_, acknowledge) = measured(|| accepted(e.acknowledge(ack)));

                for (min, cost) in minima.iter_mut().zip([press, take, applier, acknowledge]) {
                    if cost.instructions < min.instructions {
                        *min = cost;
                    }
                }
            }
            presses[s][p] = minima[0].instructions;
            for (name, cost) in phases.iter().zip(&minima) {
                println!(
                    "ROW_PHASE {position} {n} {name}: {} instructions, {} ns",
                    cost.instructions, cost.ns
                );
            }
        }
    }
    let mut facts = Vec::new();
    for (p, position) in positions.into_iter().enumerate() {
        facts.push((
            format!("rows.core.1.press-{position}.10-10000"),
            presses[1][p] as f64 / presses[0][p] as f64,
            1.25,
        ));
    }
    for (n, counts) in sizes.into_iter().zip(presses) {
        facts.push((
            format!("rows.core.1.press-positions.{n}"),
            counts.into_iter().max().unwrap() as f64 / counts.into_iter().min().unwrap() as f64,
            1.25,
        ));
    }
    facts
}
