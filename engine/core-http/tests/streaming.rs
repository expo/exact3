use exact_core::{
    codec::{FieldDesc, TypeDesc, WireKind},
    keyed::{KeyedEdit, RowBinding, RowSchema, Scalar},
    layout_seam::{Constraints, LayoutKind},
    CoreFault, CoreSession, SlotId,
};
use exact_core_http::StreamingJsonDecoder;
const fn field(id: u16, wire_kind: WireKind, max_len: u32) -> FieldDesc {
    FieldDesc {
        id,
        wire_kind,
        offset: id * 8,
        max_len,
    }
}
fn mount(fields: &'static [FieldDesc]) -> (CoreSession, SlotId) {
    let mut s = CoreSession::new(97);
    let p = s
        .turn(|t| {
            let p = t.layout_node(
                "",
                None,
                LayoutKind::Container,
                Constraints::new(64000, 64000),
                Default::default(),
            )?;
            t.mount_collection(
                p,
                RowSchema {
                    desc: TypeDesc {
                        tag: 1,
                        version: 1,
                        fields,
                    },
                    key_field: 0,
                },
                RowBinding::text(1),
            )?;
            Ok(p)
        })
        .unwrap();
    (s, p)
}
const NOTES: &[FieldDesc] = &[
    field(0, WireKind::U32, 4),
    field(1, WireKind::Utf8, 64),
    field(2, WireKind::Utf8, 512),
];
const ROWS: &[FieldDesc] = &[
    field(0, WireKind::U32, 4),
    field(1, WireKind::Utf8, 64),
    field(2, WireKind::I64, 8),
];
#[test]
fn schemas_field_order_duplicates_reorders_and_deletions() {
    for (schema, name, value) in [(NOTES, "body", "\"text\""), (ROWS, "count", "-9")] {
        let (mut s, p) = mount(schema);
        let names = ["id", if name == "body" { "title" } else { "label" }, name];
        let d = StreamingJsonDecoder::new(&names, 100);
        let body = |ids: &[u32], reversed: bool| {
            let rows = ids
                .iter()
                .map(|id| {
                    if reversed {
                        format!(r#"{{"{name}":{value},"{}":"a","id":{id}}}"#, names[1])
                    } else {
                        format!(r#"{{"id":{id},"{}":"a","{name}":{value}}}"#, names[1])
                    }
                })
                .collect::<Vec<_>>()
                .join(",");
            format!("[{rows}]")
        };
        let old = [1, 1, 2, 3, 4, 5];
        let r = d
            .decode(body(&old, false).as_bytes(), s.collection(p).unwrap())
            .unwrap()
            .0;
        s.turn(|t| t.apply_keyed(r)).unwrap();
        let ids: Vec<_> = s.collection(p).unwrap().iter().collect();
        assert!(d
            .decode(body(&old, true).as_bytes(), s.collection(p).unwrap())
            .unwrap()
            .0
            .edits
            .is_empty());
        let new = body(&[1, 3, 4, 5, 2], true);
        let (r, _) = d
            .decode_stream(
                new.as_bytes().chunks(1).flatten().copied(),
                s.collection(p).unwrap(),
            )
            .unwrap();
        assert_eq!(r.edits.len(), 2);
        assert!(r
            .edits
            .iter()
            .any(|e| matches!(e,KeyedEdit::Delete(id) if *id==ids[1])));
        assert!(r
            .edits
            .iter()
            .any(|e| matches!(e,KeyedEdit::MoveBefore{id,..} if *id==ids[2])));
        let small = StreamingJsonDecoder::new(&names, 0);
        assert!(matches!(
            small.decode(new.as_bytes(), s.collection(p).unwrap()),
            Err(CoreFault::BudgetExceeded)
        ));
        s.turn(|t| t.apply_keyed(r)).unwrap();
        assert_eq!(
            s.collection(p).unwrap().iter().collect::<Vec<_>>(),
            [ids[0], ids[3], ids[4], ids[5], ids[2]]
        );
        let r = d
            .decode(body(&[1, 3], false).as_bytes(), s.collection(p).unwrap())
            .unwrap()
            .0;
        assert_eq!(r.edits.len(), 3);
        assert!(r.edits.iter().all(|e| matches!(e, KeyedEdit::Delete(_))));
    }
}
#[test]
fn arbitrary_descriptors_escapes_and_numbers() {
    const TYPES: &[FieldDesc] = &[
        field(0, WireKind::I64, 8),
        field(1, WireKind::Utf8, 64),
        field(2, WireKind::Bool, 1),
        field(3, WireKind::Null, 0),
        field(4, WireKind::Bytes, 3),
    ];
    let (s, p) = mount(TYPES);
    let c = s.collection(p).unwrap();
    let d = StreamingJsonDecoder::new(&["id", "name", "yes", "nil", "bytes"], 0);
    let json = r#"[{"other":[{"n":1.23e-4}],"bytes":[0,128,255],"name":"\uD83D\uDE80\n\"\\","id":-92233720368547758080e-1,"nil":null,"yes":true}]"#;
    let r = d.decode_stream(json.bytes(), c).unwrap().0;
    let KeyedEdit::Insert { fields, .. } = &r.edits[0] else {
        panic!()
    };
    assert_eq!(
        fields,
        &[
            Scalar::I64(i64::MIN),
            Scalar::Utf8("🚀\n\"\\".into()),
            Scalar::Bool(true),
            Scalar::Null,
            Scalar::Bytes(vec![0, 128, 255])
        ]
    );
    for bad in [
        json.replace("true", "0"),
        json.replace("255", "256"),
        json.replace("e-1", "e-2"),
        json.replace("uDE80", "u0041"),
        json.replace("null", "nullx"),
        json.replace("\"nil\":", "\"id\":0,\"nil\":"),
        format!("{json}."),
        json.replace("128", "0128"),
    ] {
        assert!(d.decode(bad.as_bytes(), c).is_err(), "{bad}");
    }
}

#[test]
fn unlabelled_bodies_match_prior_survivors_and_use_a_minimum_move_set() {
    use std::collections::{BTreeMap, VecDeque};
    let (mut s, p) = mount(ROWS);
    let decoder = StreamingJsonDecoder::new(&["id", "label", "count"], 256);
    let mut seed = 8991u32;
    for _ in 0..120 {
        let c = s.collection(p).unwrap();
        let mut available = BTreeMap::<u32, VecDeque<_>>::new();
        for (rank, h) in c.iter().enumerate() {
            let Scalar::U32(key) = c.row(h).unwrap().fields()[0] else {
                panic!()
            };
            available.entry(key).or_default().push_back((rank, h));
        }
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed >> 16
        };
        let keys: Vec<_> = (0..random() % 30).map(|_| random() % 12).collect();
        let body = format!(
            "[{}]",
            keys.iter()
                .map(|k| format!(r#"{{"id":{k},"label":"x","count":1}}"#))
                .collect::<Vec<_>>()
                .join(",")
        );
        let matched: Vec<_> = keys
            .iter()
            .map(|k| available.get_mut(k).and_then(VecDeque::pop_front))
            .collect();
        let ranks: Vec<_> = matched.iter().flatten().map(|v| v.0).collect();
        let mut lens = Vec::<usize>::new();
        for (i, rank) in ranks.iter().enumerate() {
            lens.push(
                1 + (0..i)
                    .filter(|&j| ranks[j] < *rank)
                    .map(|j| lens[j])
                    .max()
                    .unwrap_or(0),
            );
        }
        let min_moves = ranks.len() - lens.into_iter().max().unwrap_or(0);
        let (r, _) = decoder.decode(body.as_bytes(), c).unwrap();
        assert_eq!(
            r.edits
                .iter()
                .filter(|e| matches!(e, KeyedEdit::MoveBefore { .. }))
                .count(),
            min_moves
        );
        s.turn(|t| t.apply_keyed(r)).unwrap();
        let c = s.collection(p).unwrap();
        assert_eq!(c.order().len() as usize, keys.len());
        for ((h, k), prior) in c.iter().zip(keys).zip(matched) {
            if let Some((_, old)) = prior {
                assert_eq!(h, old)
            }
            assert_eq!(c.row(h).unwrap().fields()[0], Scalar::U32(k));
        }
    }
}

#[cfg(not(debug_assertions))]
#[test]
fn release_decodes_and_publishes_without_observation_work() {
    let (mut session, parent) = mount(NOTES);
    let old = session.collection(parent).unwrap();
    let (receipt, work) = StreamingJsonDecoder::new(&["id", "title", "body"], 100)
        .decode(br#"[{"id":1,"title":"first","body":"text"}]"#, old)
        .unwrap();
    assert_eq!(work.operations(), 0);
    assert_eq!(core::mem::size_of_val(&work), 0);
    session.turn(|turn| turn.apply_keyed(receipt)).unwrap();
    let old = session.collection(parent).unwrap();
    let id = old.order().select_logical(0).unwrap();
    assert_eq!(old.key_operations(), 0);
    assert_eq!(old.row_reads(), 0);
    assert_eq!(old.visits(), 0);
    assert_eq!(old.order().counters().tree_steps, 0);
    assert_eq!(session.reader().get(id).unwrap().text, "first");
    assert_eq!(session.counters(), Default::default());
    assert_eq!(session.demand_counters(), Default::default());
    assert_eq!(session.layout_counters(), Default::default());
    assert!(!session
        .take_revision()
        .unwrap()
        .delta
        .encode()
        .unwrap()
        .is_empty());
}

#[test]
fn oversized_tokens_refuse_after_bounded_input() {
    use std::{cell::Cell, iter, time::Instant};

    let (s, p) = mount(NOTES);
    let old = s.collection(p).unwrap();
    let decoder = StreamingJsonDecoder::new(&["id", "title", "body"], 100);
    for n in [256 * 1024, 4 * 1024 * 1024] {
        for (label, head, byte, tail) in [
            (
                "skipped string",
                r#"[{"unknown":[{"nested":""#,
                b'x',
                r#""}],"id":1,"title":"a","body":"b"}]"#,
            ),
            (
                "field name",
                r#"[{""#,
                b'x',
                r#"":null,"id":1,"title":"a","body":"b"}]"#,
            ),
            (
                "skipped mantissa",
                r#"[{"unknown":1."#,
                b'2',
                r#","id":1,"title":"a","body":"b"}]"#,
            ),
            (
                "typed mantissa",
                r#"[{"id":"#,
                b'9',
                r#","title":"a","body":"b"}]"#,
            ),
            (
                "exponent",
                r#"[{"unknown":1e"#,
                b'0',
                r#","id":1,"title":"a","body":"b"}]"#,
            ),
        ] {
            let read = Cell::new(0);
            let bytes = head
                .bytes()
                .chain(iter::repeat_n(byte, n))
                .chain(tail.bytes())
                .inspect(|_| read.set(read.get() + 1));
            let start = Instant::now();
            assert!(
                matches!(
                    decoder.decode_stream(bytes, old),
                    Err(CoreFault::BudgetExceeded)
                ),
                "{label}"
            );
            assert!(read.get() <= 3128, "{label} consumed {} bytes", read.get());
            println!(
                "{n} byte {label}: {} input bytes read in {:?}",
                read.get(),
                start.elapsed()
            );
        }
    }
}

#[test]
fn skipped_tokens_validate_and_refused_ingestion_preserves_the_source() {
    use exact_core::{door::CapabilityClass, CoreVerdict, RefusalCause};

    let (mut s, p) = mount(NOTES);
    let decoder = StreamingJsonDecoder::new(&["id", "title", "body"], 100);
    let issue = |s: &mut CoreSession| {
        let door = s.door();
        door.issue(door.ui_scope(), CapabilityClass::Resource)
            .unwrap()
    };
    let base = s.collection(p).unwrap().base();
    let cap = issue(&mut s);
    decoder
        .deliver(
            &mut s,
            cap,
            base,
            br#"[{"id":1,"title":"old","body":"b","nested":{"\u0061":"\uD83D\uDE80"}}]"#,
        )
        .unwrap();
    let first = s.take_revision().unwrap();
    s.acknowledge(first.epoch).unwrap();
    let base = s.collection(p).unwrap().base();
    let failures: [&[u8]; 3] = [
        br#"[{"id":1,"title":"new","body":"b","nested":"\uDC00"}]"#,
        b"[{\"id\":1,\"title\":\"new\",\"body\":\"b\",\"nested\":\"\xff\"}]",
        br#"[{"id":1,"title":"new","body":"b"},{"id":2,"title":"unfinished"#,
    ];
    for body in failures {
        let cap = issue(&mut s);
        assert!(matches!(
            decoder.deliver(&mut s, cap, base, body),
            Err(CoreVerdict::Refused(RefusalCause::Fault(
                CoreFault::MalformedRecord
            )))
        ));
        let collection = s.collection(p).unwrap();
        assert_eq!(collection.base(), base);
        assert_eq!(collection.order().len(), 1);
        let first = collection.order().select_logical(0).unwrap();
        assert_eq!(s.reader().get(first).unwrap().text, "old");
        assert!(s.effects().is_empty());
        assert!(s.take_revision().is_none());
    }
}
