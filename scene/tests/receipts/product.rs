//! Kernel operation shapes crossed with the retained operation product.
use super::*;

const CASES: &[&str] = &[
    "same-origin",
    "hidden-origin",
    "inline",
    "display",
    "sites",
    "publish-next",
    "next-publish",
    "publish-offer",
    "offer-publish",
];
fn commit(k: &mut Kernel, ops: &[Op]) {
    k.apply(0, k.epoch() + 1, ops).unwrap();
}
fn placed_fixture(case: &str) -> Kernel {
    let mut k = fixture();
    let mut ops = vec![];
    if matches!(case, "same-origin" | "hidden-origin" | "display") {
        for id in [2, 3] {
            ops.extend([
                style(id, StyleId::PositionType, StyleValue::Text("absolute".into())),
                style(id, StyleId::Width, StyleValue::Number(100.)),
                style(id, StyleId::Height, StyleValue::Number(100.)),
            ]);
            if case == "hidden-origin" {
                ops.push(style(id, StyleId::Display, StyleValue::Text("none".into())));
            }
        }
        // Moving the only child preserves its absolute and relative frame.
        ops.extend([
            Op::SetChildren { id: 2, children: vec![4] },
            Op::SetChildren { id: 3, children: vec![] },
        ]);
    }
    if case == "display" {
        ops.extend([
            style(2, StyleId::Display, StyleValue::Text("flex".into())),
            style(4, StyleId::ZIndex, StyleValue::Number(2.)),
        ]);
    }
    commit(&mut k, &ops);
    k.compute_layout(1, Offer::definite(300., 500.)).unwrap();
    k
}
fn equal(a: &Option<Revision>, b: &Option<Revision>) -> Result<(), String> {
    if bytes(a) == bytes(b) {
        Ok(())
    } else {
        Err(format!(
            "actual={}\nreference={}",
            String::from_utf8(bytes(a)).unwrap(),
            String::from_utf8(bytes(b)).unwrap()
        ))
    }
}
fn attempt(
    p: &mut Producer,
    q: &mut reference::Producer,
    k: &Kernel,
    facts: &Facts,
) -> Result<(), String> {
    let a = p.publish(k, facts)?;
    let b = q.publish(k, facts)?;
    equal(&a, &b)?;
    if let Some(r) = a {
        p.acknowledge(&ack(&r))?;
        q.acknowledge(&ack(&r))?;
    }
    Ok(())
}
fn shape(case: &str, first: usize, second: usize, flight: bool) -> Result<usize, String> {
    let mut k = placed_fixture(case);
    let mut p = Producer::new(1, 1)?;
    let mut q = reference::Producer::new(1, 1)?;
    let site_a = |id| Some(id);
    let site_b = |id| Some(id + 100);
    let mut facts =
        Facts { visits: &[], site: (case == "sites").then_some(&site_a), ..Facts::default() };
    if case.contains('-') && !matches!(case, "same-origin" | "hidden-origin") {
        let _ = k.apply(0, k.epoch() + 1, &mutation(first));
        let table_first = case.starts_with("next") || case.starts_with("offer");
        let r = if table_first {
            if case.starts_with("offer") {
                p.offer(walk(&k, &facts)?)?;
                p.take()
            } else {
                p.next(walk(&k, &facts)?)?
            }
        } else {
            p.publish(&k, &facts)?
        }
        .unwrap();
        let expected = q.publish(&k, &facts)?;
        equal(&Some(r.clone()), &expected)?;
        if !flight {
            p.acknowledge(&ack(&r))?;
            q.acknowledge(&ack(&r))?;
        }
        let _ = k.apply(0, k.epoch() + 1, &mutation(second));
        // A producer's input mode stays fixed, even without a revision in flight.
        let result = if table_first {
            p.publish(&k, &facts).map(|_| ())
        } else if case.ends_with("offer") {
            p.offer(walk(&k, &facts)?)
        } else {
            p.next(walk(&k, &facts)?).map(|_| ())
        };
        return match result {
            Err(e) if e.contains("publish") => {
                if flight {
                    p.acknowledge(&ack(&r))?;
                    q.acknowledge(&ack(&r))?;
                }
                let a =
                    if table_first { p.next(walk(&k, &facts)?)? } else { p.publish(&k, &facts)? };
                let b = q.publish(&k, &facts)?;
                equal(&a, &b)?;
                Ok(2)
            }
            other => Err(format!("switch must refuse and name publish: {other:?}")),
        };
    }
    attempt(&mut p, &mut q, &k, &facts)?;
    for (step, op) in [first, second].into_iter().enumerate() {
        let ops = match case {
            "same-origin" | "hidden-origin" => {
                let (from, to) = if step == 0 { (2, 3) } else { (3, 2) };
                vec![
                    Op::SetChildren { id: from, children: vec![] },
                    Op::SetChildren { id: to, children: vec![4] },
                ]
            }
            "inline" if step == 0 => vec![
                Op::SetChildren { id: 2, children: vec![5] },
                Op::SetChildren { id: 6, children: vec![4] },
            ],
            "inline" => vec![
                Op::SetChildren { id: 6, children: vec![] },
                Op::SetChildren { id: 2, children: vec![4, 5] },
            ],
            "display" => vec![style(
                2,
                StyleId::Display,
                StyleValue::Text(if step == 0 { "block" } else { "flex" }.into()),
            )],
            "sites" => {
                facts.site = Some(if step == 0 { &site_b } else { &site_a });
                vec![]
            }
            _ => unreachable!(),
        };
        let before = k.node(4).unwrap().frame;
        // Existing operations precede the new dimension as well as follow it.
        // Invalid compositions are refused atomically by the kernel on both paths.
        if case != "sites" {
            commit(&mut k, &ops);
        }
        if matches!(case, "same-origin" | "hidden-origin") {
            assert_eq!(k.node(4).unwrap().frame, before);
        }
        attempt(&mut p, &mut q, &k, &facts)?; // publication before layout
        k.compute_layout(1, Offer::definite(300., 500.)).unwrap();
        if matches!(case, "same-origin" | "hidden-origin") && step == 0 {
            assert_eq!(k.node(4).unwrap().frame, before);
        }
        attempt(&mut p, &mut q, &k, &facts)?;
        let _ = k.apply(0, k.epoch() + 1, &mutation(op));
        k.compute_layout(1, Offer::definite(300., 500.)).unwrap();
        attempt(&mut p, &mut q, &k, &facts)?;
        attempt(&mut p, &mut q, &k, &facts)?;
        // Keep the second dimension valid after destructive operations.
        if k.node(2).is_none() || k.node(3).is_none() || k.node(4).is_none() || k.node(6).is_none()
        {
            break;
        }
    }
    Ok(9)
}
/// The blocking row's sample: in each named shape, the 30 of its 450 words ranked first under seed 7086.
const SAMPLE: (u64, usize) = (7086, 30);
fn rank(case: usize, word: usize) -> u64 {
    let x = SAMPLE.0 ^ (case as u64) << 32 ^ word as u64;
    let x = (x ^ x >> 30).wrapping_mul(0xbf58476d1ce4e5b9);
    (x ^ x >> 27).wrapping_mul(0x94d049bb133111eb)
}
fn product(sampled: bool) {
    let known: Vec<_> = include_str!("known.txt").lines().filter(|s| !s.is_empty()).collect();
    let mut failures = vec![];
    let mut words = 0;
    for (index, &case) in CASES.iter().enumerate() {
        let mut found = None;
        let mut order: Vec<usize> = (0..450).collect();
        if sampled {
            order.sort_by_key(|&word| rank(index, word));
            order.truncate(SAMPLE.1);
        }
        for word in order {
            let (first, second, flight) = (word / 30, word / 2 % 15, word % 2 == 1);
            words += 1;
            if let Err(e) = shape(case, first, second, flight) {
                found
                    .get_or_insert_with(|| format!("{case}/{first}/{second}/flight={flight}: {e}"));
            }
        }
        println!("{case}: {}", found.as_deref().unwrap_or("holds"));
        match (known.contains(&case), found) {
            (false, Some(e)) => failures.push(e),
            // A sample can miss a listed case's failing word; only the whole product retires it.
            (true, None) if !sampled => {
                failures.push(format!("{case} passes while listed; remove its known failure"))
            }
            _ => {}
        }
    }
    for entry in known {
        assert!(CASES.contains(&entry), "unknown failure {entry}");
    }
    println!("{words} generated shape words");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
#[test]
fn generated_receipt_shapes_match_the_walk_or_the_declared_refusal() {
    product(false)
}
#[test]
fn sampled_receipt_shapes_match_the_walk_or_the_declared_refusal() {
    product(true)
}
