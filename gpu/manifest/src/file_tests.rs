use super::*;

fn entries() -> [BakedMetalVariant; 2] {
    let first = crate::tests::variant();
    let mut reflection = first.reflection.clone();
    reflection.key.0[0] += 1;
    reflection.entries[0].vertex_inputs.push(1);
    let second = BakedMetalVariant::new(
        [9; 32],
        first.abi.clone(),
        reflection,
        first.stages.clone(),
        b"MTLBsecond".to_vec(),
    );
    [first, second]
}

#[test]
#[ignore = "field mutation population runs hourly"]
fn corrupt_every_encoded_field() {
    let entries = entries();
    let mut w = Writer::default();
    write(&entries, &mut w).unwrap();
    let bytes = w.bytes;
    assert_eq!(decode_metal_manifest(&bytes).unwrap(), entries);
    let mut checked = 0;
    for field in w.spans {
        for offset in [field.start, field.end - 1] {
            let mut flipped = bytes.clone();
            flipped[offset] ^= 1;
            assert!(
                decode_metal_manifest(&flipped)
                    .unwrap_err()
                    .contains("Metal"),
                "flipped byte {offset}"
            );
            assert!(
                decode_metal_manifest(&bytes[..offset])
                    .unwrap_err()
                    .contains("Metal"),
                "cut at {offset}"
            );
            checked += 2;
        }
        let mut extended = bytes.clone();
        extended.splice(field.end..field.end, bytes[field.clone()].iter().copied());
        assert!(
            decode_metal_manifest(&extended)
                .unwrap_err()
                .contains("Metal"),
            "duplicated field {field:?}"
        );
        checked += 1;
    }
    let mut reversed = Writer::default();
    MAGIC.put(&mut reversed);
    FILE_VERSION.put(&mut reversed);
    2u64.put(&mut reversed);
    for entry in entries.iter().rev() {
        entry.put(&mut reversed);
    }
    assert_eq!(
        decode_metal_manifest(&reversed.bytes).unwrap_err(),
        "duplicate or reordered Metal manifest entries"
    );
    assert!(checked >= 400, "field mutations disappeared");
    eprintln!(
        "{} refused mutations across two accepted entries",
        checked + 1
    );
}

fn unchecked(entries: &[BakedMetalVariant]) -> Vec<u8> {
    let mut w = Writer::default();
    MAGIC.put(&mut w);
    FILE_VERSION.put(&mut w);
    w.elements(entries);
    w.bytes
}

#[test]
fn seeded_manifest_file_refuses_reordered_and_equal_keys() {
    let [a, b] = entries();
    for entries in [[b, a.clone()], [a.clone(), a]] {
        assert_eq!(
            decode_metal_manifest(&unchecked(&entries)).unwrap_err(),
            "duplicate or reordered Metal manifest entries"
        );
    }
}

#[test]
fn seeded_manifest_file_refuses_hostile_counts() {
    let mut w = Writer::default();
    write(&entries()[..1], &mut w).unwrap();
    assert_eq!(decode_metal_manifest(&w.bytes).unwrap().len(), 1);
    assert_eq!(w.counts.len(), 8);
    for (i, (offset, min)) in w.counts.into_iter().enumerate() {
        let mut bytes = w.bytes.clone();
        let available = bytes.len() - offset - 8;
        let count = available / min + 1;
        bytes[offset..offset + 8].copy_from_slice(&(count as u64).to_le_bytes());
        assert_eq!(
            decode_metal_manifest(&bytes).unwrap_err(),
            "invalid Metal manifest element count",
            "list {i} at byte {offset}"
        );
    }
}

#[test]
fn seeded_manifest_file_refuses_ambiguous_shader_entries() {
    let mut duplicate = entries()[0].clone();
    duplicate
        .reflection
        .entries
        .push(duplicate.reflection.entries[0].clone());
    duplicate.stages.push(duplicate.stages[0].clone());
    duplicate.manifest_sha256 = duplicate.digest();
    assert_eq!(
        decode_metal_manifest(&unchecked(&[duplicate.clone()])).unwrap_err(),
        "invalid Metal manifest entry: duplicate Metal shader entry"
    );

    let stage = &mut duplicate.stages[0];
    stage.stage = Stages::VertexFragment;
    stage.bindings[0].stage = stage.stage;
    stage.vertex_buffer_slots.clear();
    stage.has_vertex_pulling = false;
    stage.sizes_buffer_fields.pop();
    duplicate.reflection.entries[0].stage = Stages::VertexFragment;
    duplicate.manifest_sha256 = duplicate.digest();
    assert_eq!(
        decode_metal_manifest(&unchecked(&[duplicate])).unwrap_err(),
        "invalid Metal manifest entry: combined Metal shader entry stage"
    );
}
