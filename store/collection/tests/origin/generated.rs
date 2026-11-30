use super::*;
use exact_collection_api::origin::Edit;

const KEYS: [&str; 8] = ["", "a", "a\0", "aa", "b", "z", "é", "例"];

fn generate(
    Edit {
        collection,
        op,
        expected_head,
        writes,
    }: Edit,
    case: u64,
) -> Edit {
    let OperationId { epoch, counter } = op;
    let OriginHead { seq, last_op } = expected_head;
    let mut writes = writes;
    let mut bits = case;
    let points = match case % 97 {
        0 => 0,
        1 => 9,
        _ => 1 + case % 8,
    };
    writes.extend((0..points).map(|_| {
        bits = bits
            .rotate_right(3)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(1);
        let id = KEYS[(bits & 7) as usize];
        let mut value = row(id, if bits & 32 == 0 { "first" } else { "second" });
        let Row {
            shape,
            version,
            fields,
        } = &mut value;
        let point = (bits >> 12) % 64;
        match point {
            0 => *shape += 1,
            1 => *version += 1,
            2 => {
                fields.pop();
            }
            _ => {}
        }
        match point {
            3 => Write::Remove(Vec::new()),
            4..=27 => Write::Remove(key(id)),
            28..=37 => Write::Add(value),
            _ => Write::Put(value),
        }
    }));
    Edit {
        collection: if case % 53 == 1 {
            collection ^ 1
        } else {
            collection
        },
        op: OperationId {
            epoch: epoch ^ (case & 1),
            counter,
        },
        expected_head: match case % 47 {
            1 => OriginHead {
                seq: seq + 1,
                last_op,
            },
            2 if seq > 0 => OriginHead { seq, last_op: None },
            _ => expected_head,
        },
        writes,
    }
}

#[test]
fn origin_generated_edits_match_interim_before_and_after_each_reopen() {
    let dirs = Directories::default();
    let mut real = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
    let mut interim = OriginInterim::admit(&SCHEMA, APP, NAME).unwrap();
    assert_eq!(
        OriginPort::open(&mut real, APP, NAME),
        interim.open(APP, NAME)
    );
    let mut latest = None;
    let mut commits = 0;
    let mut reposts = 0;
    let mut restamped_reposts = 0;
    let mut edit_sizes = [0; 10];
    const CASES: u64 = 4_096;
    for case in 1..=CASES {
        let head = interim.head().unwrap();
        let mut input = generate(input(case, head, vec![]), case);
        if let Some(previous) = &latest {
            if case % 31 == 0 {
                input = Edit::clone(previous);
                reposts += 1;
            } else if case % 37 == 0 {
                input = Edit {
                    expected_head: head,
                    ..Edit::clone(previous)
                };
                restamped_reposts += 1;
            }
        }
        edit_sizes[input.writes.len()] += 1;
        let expected = interim.edit(input.clone());
        let actual = real.edit(input.clone());
        assert_eq!(actual, expected, "case {case}");
        if matches!(actual, EditDelivery::Answer(EditReply::Committed { .. })) {
            commits += 1;
            latest = Some(input);
        }
        compare(&real, &interim).unwrap_or_else(|error| panic!("case {case}: {error}"));
        drop(real);
        real = Engine::new_origin(&SCHEMA, store(&dirs), APP, NAME).unwrap();
        assert_eq!(
            OriginPort::open(&mut real, APP, NAME),
            interim.open(APP, NAME),
            "case {case} reopen"
        );
        compare(&real, &interim).unwrap_or_else(|error| panic!("case {case} reopen: {error}"));
    }
    assert!(commits >= 1_000, "{commits} edits committed");
    assert!(reposts >= 100, "{reposts} reposts");
    assert!(
        restamped_reposts >= 100,
        "{restamped_reposts} restamped reposts"
    );
    assert!(
        edit_sizes.into_iter().all(|count| count >= 30),
        "{edit_sizes:?}"
    );
    println!("{CASES} edits and reopens, {commits} committed, {reposts} reposted, {restamped_reposts} with the current expected head, sizes 0–9 {edit_sizes:?}");
}
