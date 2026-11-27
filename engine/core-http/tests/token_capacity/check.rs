extern crate std;

use super::*;
use core::{cell::Cell, iter};
use exact_core::{
    codec::{FieldDesc, TypeDesc, WireKind},
    keyed::{RowBinding, RowSchema},
    SlotId,
};

#[test]
fn oversized_token_scratch_capacity_has_a_fixed_bound() {
    let old = KeyedCollection::empty(
        1,
        SlotId {
            slot: 0,
            generation: 1,
        },
        RowSchema {
            desc: TypeDesc {
                tag: 1,
                version: 1,
                fields: &[
                    FieldDesc {
                        id: 0,
                        wire_kind: WireKind::U32,
                        offset: 0,
                        max_len: 4,
                    },
                    FieldDesc {
                        id: 1,
                        wire_kind: WireKind::Utf8,
                        offset: 8,
                        max_len: 512,
                    },
                ],
            },
            key_field: 0,
        },
        RowBinding::text(1),
    )
    .unwrap();
    let decoder = StreamingJsonDecoder::new(&["id", "title"], 100);
    for size in [256 * 1024, 4 * 1024 * 1024] {
        for (head, byte, seeded) in [
            (r#"[{"unknown":""#, b'x', false),
            (r#"[{""#, b'x', false),
            (r#"[{"unknown":1."#, b'2', false),
            (r#"[{"id":"#, b'9', false),
            (r#"[{"unknown":1e"#, b'0', false),
            (r#"[{"id":"#, b'9', true),
        ] {
            let read = Cell::new(0);
            let input = head
                .bytes()
                .chain(iter::repeat_n(byte, size))
                .inspect(|_| read.set(read.get() + 1));
            let (mut json, name_limit) = decoder.tokenizer(input, &old).unwrap();
            json.seed_input_sized_token = seeded;
            let start = std::time::Instant::now();
            let result = decoder.read_rows(&mut json, name_limit, &old, |_| {
                panic!("tentative edit before token")
            });
            assert!(matches!(result, Err(CoreFault::BudgetExceeded)), "{head}");
            assert!(read.get() <= 3128, "{head}: read {}", read.get());
            // 3074 permitted input bytes, rounded to the next doubling step.
            let cap = json.peak_token_capacity;
            assert_eq!(cap <= 4096, !seeded, "{head}: scratch capacity {cap}");
            if seeded {
                assert!(
                    cap >= size,
                    "seed must reserve the iterator's input hint: {cap}"
                );
            }
            std::println!(
                "{size} byte input, {head} seed={seeded}: read {}, peak scratch {cap}, {:?}",
                read.get(),
                start.elapsed()
            );
        }
    }
}
