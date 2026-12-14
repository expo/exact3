//! A game-owned packing example for the spatial guide. Only the reader runs at load time.
//! The game keeps the original record length and the packed range for each model.
use exact_game_asset::model::{ModelRecord, HEADER, MAX_BYTES, VERTEX};
use std::collections::BTreeMap;

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

// Build time. The first plane holds the low byte of every difference.
fn planes(out: &mut Vec<u8>, words: impl ExactSizeIterator<Item = u32>, width: usize) {
    let count = words.len();
    let start = out.len();
    out.resize(start + count * width, 0);
    let mut previous = 0;
    for (i, word) in words.enumerate() {
        let delta = word.wrapping_sub(previous).to_le_bytes();
        for byte in 0..width {
            out[start + byte * count + i] = delta[byte];
        }
        previous = word;
    }
}

fn pack_column<const N: usize>(out: &mut Vec<u8>, rows: &[[u32; N]]) {
    let mut slots = BTreeMap::new();
    let mut table = Vec::new();
    let mut ids = Vec::with_capacity(rows.len());
    for &row in rows {
        let slot = slots.entry(row).or_insert_with(|| {
            table.push(row);
            table.len() - 1
        });
        ids.push(*slot as u32);
        if table.len() > u16::MAX as usize {
            break;
        }
    }
    let width = if table.len() <= 256 { 1 } else { 2 };
    // A zero count stores the column itself when the slots would cost as much.
    let smaller = (rows.len() - table.len()) * N * 4 > rows.len() * width;
    let entries = if smaller && table.len() <= u16::MAX as usize {
        table.len() as u16
    } else {
        0
    };
    out.extend(entries.to_le_bytes());
    let values = if entries == 0 { rows } else { &table };
    for j in 0..N {
        planes(out, values.iter().map(|row| row[j]), 4);
    }
    if entries != 0 {
        planes(out, ids.into_iter(), width);
    }
}

fn pack(record: &[u8]) -> Vec<u8> {
    let model = ModelRecord::read(record).expect("rigid model bake");
    let mut out = record[..HEADER].to_vec();
    let (vertices, _) = model.vertices().as_chunks::<VERTEX>();
    for at in (0..VERTEX).step_by(4) {
        let words: Vec<_> = vertices.iter().map(|v| [word(&v[at..])]).collect();
        pack_column(&mut out, &words);
    }
    let (faces, _) = model.indices().as_chunks::<12>();
    let mut previous = 0;
    let mut patterns = Vec::with_capacity(faces.len());
    for face in faces {
        let [a, b, c] = [0, 4, 8].map(|at| word(&face[at..]));
        patterns.push([
            a.wrapping_sub(previous),
            b.wrapping_sub(a),
            c.wrapping_sub(a),
        ]);
        previous = a;
    }
    pack_column(&mut out, &patterns);
    let tail = HEADER + model.vertices().len() + model.indices().len();
    out.extend_from_slice(&record[tail..]);
    out
}

// Load time. A slot wraps at its stored width.
fn read_column<const N: usize, R>(
    bytes: &mut &[u8],
    rows: impl ExactSizeIterator<Item = R>,
    mut put: impl FnMut(R, [u32; N]),
) -> Option<()> {
    let entries = u16::from_le_bytes(bytes.split_off(..2)?.try_into().ok()?) as usize;
    let count = rows.len();
    if entries > count {
        return None;
    }
    let len = if entries == 0 { count } else { entries };
    let packed = bytes.split_off(..len.checked_mul(4 * N)?)?;
    let mut table = vec![[0; N]; len];
    for j in 0..N {
        let planes = &packed[j * len * 4..];
        let mut value = 0u32;
        for (i, row) in table.iter_mut().enumerate() {
            let delta = std::array::from_fn(|byte| planes[byte * len + i]);
            value = value.wrapping_add(u32::from_le_bytes(delta));
            row[j] = value;
        }
    }
    if entries == 0 {
        for (row, value) in rows.zip(table) {
            put(row, value);
        }
    } else {
        let low = bytes.split_off(..count)?;
        if entries <= 256 {
            let mut id = 0u8;
            for (row, &delta) in rows.zip(low) {
                id = id.wrapping_add(delta);
                put(row, *table.get(id as usize)?);
            }
        } else {
            let high = bytes.split_off(..count)?;
            let mut id = 0u16;
            for (row, (&lo, &hi)) in rows.zip(low.iter().zip(high)) {
                id = id.wrapping_add(u16::from_le_bytes([lo, hi]));
                put(row, *table.get(id as usize)?);
            }
        }
    }
    Some(())
}

fn restore<'a>(bytes: &[u8], out: &'a mut [u8]) -> Option<ModelRecord<'a>> {
    if out.len() > MAX_BYTES {
        return None;
    }
    let (header, mut data) = bytes.split_at_checked(HEADER)?;
    let n = word(&header[8..]) as usize;
    let indices = word(&header[12..]) as usize;
    let (prefix, rest) = out.split_at_mut_checked(HEADER)?;
    let (vertices, rest) = rest.split_at_mut_checked(n.checked_mul(VERTEX)?)?;
    let (faces, tail) = rest.split_at_mut_checked(indices.checked_mul(4)?)?;
    let (vertices, _) = vertices.as_chunks_mut::<VERTEX>();
    let (faces, extra) = faces.as_chunks_mut::<12>();
    if !extra.is_empty() || tail.len() > data.len() {
        return None;
    }
    prefix.copy_from_slice(header);
    for at in (0..VERTEX).step_by(4) {
        read_column(&mut data, vertices.iter_mut(), |vertex, [bits]| {
            vertex[at..at + 4].copy_from_slice(&bits.to_le_bytes());
        })?;
    }
    let mut a = 0u32;
    read_column(&mut data, faces.iter_mut(), |face, [da, db, dc]| {
        a = a.wrapping_add(da);
        let triangle = [a, a.wrapping_add(db), a.wrapping_add(dc)];
        face.copy_from_slice(triangle.map(u32::to_le_bytes).as_flattened());
    })?;
    if tail.len() != data.len() {
        return None;
    }
    tail.copy_from_slice(data);
    ModelRecord::read(out).ok()
}

fn checked_pack(record: &[u8]) -> Vec<u8> {
    let packed = pack(record);
    let mut out = vec![0; record.len()];
    restore(&packed, &mut out).unwrap();
    assert!(out == record, "restored model differs from its bake");
    packed
}

// Run after both timed bakes. Shared records count once, and pictures keep their own budget.
pub(super) fn report(baked: &exact_game_asset_bake::Baked) {
    let (mut models, mut raw, mut packed) = (0, 0, 0);
    for (_, record) in &baked.records {
        if record[4] == exact_game_asset::Kind::Model as u8 {
            models += 1;
            raw += record.len();
            packed += checked_pack(record).len();
        }
    }
    println!("CORPUS_PACKING models={models} raw={raw} packed={packed}");
}

#[test]
fn the_crate_round_trips_every_byte() {
    let source = include_bytes!("../../../fixtures/lantern-isle/art/crate.gltf");
    let baked = exact_game_asset_bake::gltf::bake(source, "crate.gltf").unwrap();
    let packed = checked_pack(&baked.record);
    println!(
        "Packed the crate from {} to {} bytes",
        baked.record.len(),
        packed.len()
    );
    assert!(packed.len() < baked.record.len() / 2);
    let mut out = vec![0; baked.record.len()];
    assert!(restore(&packed[..packed.len() - 1], &mut out).is_none());
    let mut bad = packed;
    bad[5] = 2;
    assert!(restore(&bad, &mut out).is_none());
    bad[5] = 1;
    bad[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(restore(&bad, &mut out).is_none());
}

#[test]
fn slot_width_tracks_the_dictionary_and_falls_back_when_it_cannot_save_bytes() {
    for (unique, copies, entries) in [
        (256, 3, 256),
        (257, 3, 257),
        (257, 2, 0),
        (65535, 3, 65535),
        (65536, 3, 0),
    ] {
        let rows = (0..unique).map(|i| [i]).collect::<Vec<_>>().repeat(copies);
        let mut bytes = Vec::new();
        pack_column(&mut bytes, &rows);
        assert_eq!(u16::from_le_bytes(bytes[..2].try_into().unwrap()), entries);
        let mut out = vec![[0]; rows.len()];
        let mut input = bytes.as_slice();
        read_column(&mut input, out.iter_mut(), |row, value| *row = value).unwrap();
        assert!(input.is_empty());
        assert_eq!(out, rows);
    }
}

#[test]
fn seeded_bad_slot_and_truncated_planes_are_refused() {
    let rows = [[0.0f32.to_bits()], [(-0.0f32).to_bits()]].repeat(4);
    let mut bytes = Vec::new();
    pack_column(&mut bytes, &rows);
    let decode = |mut input: &[u8]| {
        let mut out = vec![[0]; rows.len()];
        read_column(&mut input, out.iter_mut(), |row, value| *row = value)?;
        Some(out)
    };
    assert_eq!(decode(&bytes).unwrap(), rows);
    for end in 0..bytes.len() {
        assert!(decode(&bytes[..end]).is_none());
    }
    // The last delta would select slot two in a two-entry table.
    *bytes.last_mut().unwrap() = 2;
    assert!(decode(&bytes).is_none());
}
