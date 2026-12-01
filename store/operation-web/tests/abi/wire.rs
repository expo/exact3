use super::*;

fn bytes(tag: u32, length: u32, payload: u64) -> [u8; WORD_BYTES] {
    let mut record = [0; WORD_BYTES];
    record[..4].copy_from_slice(&tag.to_le_bytes());
    record[4..8].copy_from_slice(&length.to_le_bytes());
    record[8..].copy_from_slice(&payload.to_le_bytes());
    record
}

#[test]
fn seeded_value_records_respect_type_and_text_bounds() {
    let pool = "aé𐐷".as_bytes();
    for (record, expected) in [
        (bytes(1, 0, pool.len() as u64), Value::Text("")),
        (bytes(1, 2, 1), Value::Text("é")),
        (bytes(1, 4, 3), Value::Text("𐐷")),
        (bytes(2, 0, i64::MIN as u64), Value::Int(i64::MIN)),
        (bytes(2, 0, i64::MAX as u64), Value::Int(i64::MAX)),
        (bytes(3, 0, 0), Value::Bool(false)),
        (bytes(3, 0, 1), Value::Bool(true)),
    ] {
        assert_eq!(Wire::from_bytes(&record).value(pool), Some(expected));
        let wire = Wire::from_value(expected);
        if let Value::Text(text) = expected {
            assert_eq!(wire.tag, 1);
            assert_eq!(wire.len as usize, text.len());
            assert_eq!(wire.bits, text.as_ptr() as u64);
        } else {
            assert_eq!(bytes(wire.tag, wire.len, wire.bits), record);
        }
    }

    assert_eq!(Wire::INVALID.value(pool), None);
    for invalid in [
        bytes(1, 1, pool.len() as u64),
        bytes(1, 0, u64::MAX),
        bytes(1, 1, 2),
        bytes(2, 1, 0),
        bytes(3, 1, 0),
        bytes(3, 0, 2),
        bytes(255, 0, 0),
    ] {
        assert_eq!(Wire::from_bytes(&invalid).value(pool), None, "{invalid:?}");
    }
}
