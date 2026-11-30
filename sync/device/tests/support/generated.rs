use exact_sync_api::{Batch, Edit, Intent, Kept, RowChanges, Stored};
use exact_sync_client::notes::{encode_saved, row};

use super::{head, LIMITS};

const CASES: usize = 24;
pub const STEPS: usize = 4 * CASES;

pub fn operation(key: &[u8], title: &[u8]) -> Vec<u8> {
    encode_saved(&Intent::Replace {
        key: key.to_vec(),
        title: title.to_vec(),
    })
    .unwrap()
    .0
}

pub fn batch(seed: u64, step: usize, form: &Stored) -> Batch {
    // Exhaustive so a new field needs a generated shape here.
    let Stored {
        head: current_head,
        pending: _,
        kept: _,
        confirmed: _,
        position,
    } = form;
    let number = seed + 1;
    let key = format!("a\0é-{seed}");
    let note = |key: &[u8]| Edit {
        key: key.to_vec(),
        value: Some(row(&[b'a' + seed as u8], b"body")),
    };
    let remove = |key: &[u8]| Edit {
        key: key.to_vec(),
        value: None,
    };
    let op = || operation(key.as_bytes(), b"title");
    let next = position + 1;
    let advance = Some((*position, next));
    let initial = || current_head.is_none().then(head);
    let batch = match step % CASES {
        0 => Batch {
            pending: [(number, None)].into(),
            ..Batch::default()
        },
        1 => Batch {
            position: advance,
            confirmed: RowChanges::Edit(vec![note(b"orphan")]),
            ..Batch::default()
        },
        2 => Batch {
            head: initial(),
            pending: [(number, Some(op()))].into(),
            ..Batch::default()
        },
        3 => Batch {
            head: initial(),
            position: advance,
            confirmed: RowChanges::Edit(vec![remove(b"absent"), note(key.as_bytes()), note(b"x")]),
            ..Batch::default()
        },
        4 => Batch {
            position: advance,
            confirmed: RowChanges::Replace(
                [note(key.as_bytes()), note(b"b")]
                    .into_iter()
                    .map(|edit| (edit.key, edit.value.unwrap()))
                    .collect(),
            ),
            ..Batch::default()
        },
        5 => Batch::default(),
        6 => Batch {
            strict: true,
            device_only: vec![
                note(b"draft"),
                remove(b"draft"),
                Edit {
                    key: b"draft".to_vec(),
                    value: Some(row(b"last", b"body")),
                },
                note(b"second"),
            ],
            ..Batch::default()
        },
        7 => Batch {
            position: advance,
            ..Batch::default()
        },
        8 => Batch {
            position: Some((next, next + 1)),
            ..Batch::default()
        },
        9 => Batch {
            device_only: vec![note(b"draft")],
            ..Batch::default()
        },
        10 => Batch {
            pending: (1..=u64::from(LIMITS.pending) + 1)
                .map(|i| (i, Some(op())))
                .collect(),
            ..Batch::default()
        },
        11 => Batch {
            confirmed: RowChanges::Edit(vec![note(b"changed")]),
            ..Batch::default()
        },
        12 => Batch {
            position: advance,
            confirmed: RowChanges::Replace(
                (0..=LIMITS.rows)
                    .map(|i| (format!("too-many-{i}").into_bytes(), row(b"n", b"b")))
                    .collect(),
            ),
            ..Batch::default()
        },
        13 => Batch {
            position: advance,
            confirmed: RowChanges::Edit(vec![
                remove(key.as_bytes()),
                note(key.as_bytes()),
                remove(b"b"),
            ]),
            ..Batch::default()
        },
        14 => Batch {
            kept: [(
                number,
                Some(Kept {
                    reason: 2,
                    operation: op(),
                }),
            )]
            .into(),
            pending: [(number, None)].into(),
            ..Batch::default()
        },
        15 => Batch {
            kept: [(number, None)].into(),
            ..Batch::default()
        },
        16 => Batch {
            head: Some(exact_sync_api::Head {
                frontier: number,
                last_saved: number,
                ..head()
            }),
            ..Batch::default()
        },
        17 => Batch {
            strict: true,
            ..Batch::default()
        },
        18 => Batch {
            strict: true,
            head: Some(exact_sync_api::Head {
                frontier: number,
                strict_frontier: number,
                last_saved: number,
                ..head()
            }),
            ..Batch::default()
        },
        19 => Batch {
            strict: true,
            head: Some(exact_sync_api::Head {
                frontier: 2,
                strict_frontier: 2,
                ..head()
            }),
            ..Batch::default()
        },
        20 => Batch {
            position: Some((*position, 0)),
            ..Batch::default()
        },
        21 => Batch {
            confirmed: RowChanges::Edit(vec![note(b"transient"), remove(b"transient")]),
            ..Batch::default()
        },
        22 => Batch {
            confirmed: RowChanges::Replace(form.confirmed.clone()),
            ..Batch::default()
        },
        23 => Batch {
            position: advance,
            confirmed: RowChanges::Replace(Default::default()),
            ..Batch::default()
        },
        _ => unreachable!(),
    };
    let Batch {
        strict: _,
        head: _,
        pending: _,
        kept: _,
        confirmed: _,
        position: _,
        device_only: _,
    } = &batch;
    batch
}
