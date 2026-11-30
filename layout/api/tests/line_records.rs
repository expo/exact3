use exact_layout::*;

#[test]
fn typed_lines_preserve_the_canonical_payload_and_refuse_changed_fields() {
    let u = LayoutUnit::from_raw;
    let mut record = LineRecord {
        bytes: 1..2,
        source: 3..4,
        origin: LayoutPoint { x: u(5), y: u(6) },
        height: u(7),
        baseline: u(8),
        used: u(9),
        forced: true,
        glyphs: vec![LineGlyph {
            glyph: Glyph {
                id: 11,
                cluster: 12,
                advance: 13.,
                x_offset: -0.,
                y_offset: 15.,
            },
            face: 16,
            source: 17..18,
            position: LayoutPoint { x: u(19), y: u(20) },
        }],
        inline_extent: [u(-21), u(22)],
        atomics: vec![LineAtomic {
            node: NodeKey {
                index: 23,
                generation: 24,
            },
            source: 25..26,
            bounds: LayoutRect {
                x: u(27),
                y: u(28),
                width: u(29),
                height: u(30),
            },
        }],
    };
    let mut bytes = Vec::new();
    for n in [1u64, 2, 3, 4] {
        bytes.extend(n.to_le_bytes());
    }
    for n in [5i32, 6, 7, 8, 9] {
        bytes.extend(n.to_le_bytes());
    }
    bytes.push(1);
    bytes.extend(1u64.to_le_bytes());
    for n in [
        11,
        12,
        16,
        13f32.to_bits(),
        (-0f32).to_bits(),
        15f32.to_bits(),
    ] {
        bytes.extend(n.to_le_bytes());
    }
    for n in [17u64, 18] {
        bytes.extend(n.to_le_bytes());
    }
    for n in [19i32, 20, -21, 22] {
        bytes.extend(n.to_le_bytes());
    }
    bytes.extend(1u64.to_le_bytes());
    for n in [23u32, 24] {
        bytes.extend(n.to_le_bytes());
    }
    for n in [25u64, 26] {
        bytes.extend(n.to_le_bytes());
    }
    for n in [27i32, 28, 29, 30] {
        bytes.extend(n.to_le_bytes());
    }
    let encode = |line: &LineRecord| {
        let mut out = Vec::new();
        line.encode_into(&mut out);
        out
    };
    assert_eq!(encode(&record), bytes);
    for change in [0, 1, 2] {
        let mut wrong = record.clone();
        match change {
            0 => wrong.glyphs[0].source.start += 1,
            1 => wrong.atomics[0].bounds.y = u(0),
            _ => wrong.atomics.clear(),
        }
        assert_ne!(encode(&wrong), bytes);
    }
    let arena = FragmentArena::default();
    let first = arena.intern_lines(vec![record.clone()]);
    record.glyphs[0].glyph.x_offset = 0.;
    assert_ne!(
        arena.intern_lines(vec![record]),
        first,
        "signed zero is a different bit pattern"
    );
}
