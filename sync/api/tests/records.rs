use exact_sync_api::{
    decode_head, decode_kept, decode_pending, encode_head, encode_kept, encode_pending, Head, Kept,
    RecordError,
};

fn check<T: std::fmt::Debug + PartialEq>(
    record: T,
    pinned: &[u8],
    encode: impl Fn(&T) -> Vec<u8>,
    decode: impl Fn(&[u8]) -> Result<T, RecordError>,
    length_field: Option<(usize, usize)>,
) {
    assert_eq!(encode(&record), pinned);
    assert_eq!(decode(pinned), Ok(record));
    for (at, &byte) in pinned.iter().enumerate() {
        assert_eq!(decode(&pinned[..at]), Err(RecordError::Short));
        for changed in 0..=u8::MAX {
            if changed == byte {
                continue;
            }
            let mut mutated = pinned.to_vec();
            mutated[at] = changed;
            let want_error = if at == 0 {
                Some(RecordError::Version(changed))
            } else {
                length_field.and_then(|(offset, expected)| {
                    (offset..offset + 8).contains(&at).then(|| {
                        let actual =
                            u64::from_be_bytes(mutated[offset..offset + 8].try_into().unwrap());
                        if actual > expected as u64 {
                            RecordError::Short
                        } else {
                            RecordError::Trailing
                        }
                    })
                })
            };
            let decoded = decode(&mutated);
            if let Some(error) = want_error {
                assert_eq!(decoded, Err(error), "changed byte {at} to {changed}");
            } else {
                assert_eq!(encode(&decoded.unwrap()), mutated);
                mutated.push(0);
                assert_eq!(decode(&mutated), Err(RecordError::Trailing));
            }
        }
    }
    let mut extra = pinned.to_vec();
    extra.push(0);
    assert_eq!(decode(&extra), Err(RecordError::Trailing));
}

#[test]
fn version_one_records() {
    check(
        Head {
            incarnation: 2,
            installation: [3; 16],
            last_saved: 5,
            frontier: 4,
            strict_frontier: 1,
            frontier_chain: [6; 32],
        },
        &[
            1, 0, 0, 0, 0, 0, 0, 0, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 0, 0, 0, 0,
            0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 1, 6, 6, 6, 6, 6, 6, 6, 6, 6,
            6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6,
        ],
        encode_head,
        decode_head,
        None,
    );
    check(
        vec![0xfe, 0xff],
        &[1, 0, 0, 0, 0, 0, 0, 0, 2, 0xfe, 0xff],
        |v| encode_pending(v),
        decode_pending,
        Some((1, 2)),
    );
    check(
        Kept {
            reason: 4,
            operation: vec![0xff],
        },
        &[1, 4, 0, 0, 0, 0, 0, 0, 0, 1, 0xff],
        encode_kept,
        decode_kept,
        Some((2, 1)),
    );
}
