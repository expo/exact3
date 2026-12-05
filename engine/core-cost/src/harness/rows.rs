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
#[ignore = "attributes interim row publication instructions on macOS"]
fn interim_row_publication_phases() {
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
        "layout",
        "clean layout",
        "receipt producer",
        "snapshot apply",
        "acknowledgement",
        "full scene walk",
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
            let mut minima: [Cost; 7] = std::array::from_fn(|_| Cost {
                instructions: u64::MAX,
                ns: 0,
            });
            for _ in 0..7 {
                let mut e = interim(&plan);
                let mut snapshot = Snapshot::default();
                e.open("/").unwrap();
                let c = work(&mut e, "GET", "/notes");
                accepted(e.deliver(&c, response(&bodies(n, false))));
                settle(&mut e, &mut snapshot);
                let mut producer = exact_scene::Producer::new(7, 1).unwrap();
                let first = e
                    .image_read(|kernel, _, _| producer.publish(kernel, &e.scene_facts()))
                    .unwrap()
                    .unwrap()
                    .unwrap();
                let ack = |r: &exact_scene::Revision| {
                    let h = r.header;
                    Acknowledgement::new(h.session, h.revision, h.generation)
                };
                producer.acknowledge(&ack(&first)).unwrap();

                let node = find(&mut e, &format!("row-{row}"));
                let (_, press) = measured(|| event(&mut e, Event::Press { node }));
                let layout_stamp = e.image_read(|k, _, _| k.layout_stamp()).unwrap();
                let (ready, layout) = measured(|| e.image_layout(|_, _, _| ()));
                ready.unwrap();
                assert_ne!(
                    e.image_read(|k, _, _| k.layout_stamp()).unwrap(),
                    layout_stamp
                );
                let (ready, clean_layout) = measured(|| e.image_layout(|_, _, _| ()));
                ready.unwrap();

                let (actual, producer_cost) = e
                    .image_read(|kernel, _, _| {
                        let facts = e.scene_facts();
                        measured(|| producer.publish(kernel, &facts))
                    })
                    .unwrap();
                let expected = e.take_revision().unwrap().unwrap();
                let actual = actual.unwrap().unwrap();
                assert_eq!(actual.size(), expected.size());
                let mut control = snapshot.clone();
                control.apply(&expected).unwrap();
                let (applied, applier) = measured(|| snapshot.apply(&actual));
                applied.unwrap();
                assert_eq!(snapshot.tables(), control.tables());
                assert!(snapshot
                    .tables()
                    .sides
                    .texts
                    .values()
                    .any(|(_, text)| text == &format!("Note {row} 1")));
                let (_, acknowledge) = measured(|| accepted(e.acknowledge(ack(&expected))));
                let (tables, full_walk) = measured(|| e.walk());
                assert!(!tables.unwrap().unwrap().items.is_empty());

                for (min, cost) in minima.iter_mut().zip([
                    press,
                    layout,
                    clean_layout,
                    producer_cost,
                    applier,
                    acknowledge,
                    full_walk,
                ]) {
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
            format!("rows.interim.1.press-{position}.10-10000"),
            presses[1][p] as f64 / presses[0][p] as f64,
            1.25,
        ));
    }
    for (n, counts) in sizes.into_iter().zip(presses) {
        facts.push((
            format!("rows.interim.1.press-positions.{n}"),
            counts.into_iter().max().unwrap() as f64 / counts.into_iter().min().unwrap() as f64,
            1.25,
        ));
    }
    facts
}
