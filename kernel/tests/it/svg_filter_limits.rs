//! The chain's limits: how many primitives, which results a primitive may
//! read, and a convolution's shape. Past each, the wire form is refused
//! rather than wrapped, misaligned or left to panic in a reader.

use exact_kernel::svg::filter::*;

fn primitive(op: Op, inputs: [Input; 2]) -> Primitive {
    Primitive {
        op,
        inputs,
        subregion: (0.0, 0.0, 10.0, 10.0),
        linear: false,
    }
}

/// `count` offsets, each reading the one before.
fn chain(count: usize) -> Filter {
    let primitives = (0..count)
        .map(|i| {
            let input = match i {
                0 => Input::SourceGraphic,
                i => Input::Result((i - 1) as u16),
            };
            primitive(Op::Offset(1.0, 0.0), [input, Input::None])
        })
        .collect();
    Filter {
        region: (0.0, 0.0, 10.0, 10.0),
        primitives,
    }
}

#[test]
fn a_result_index_is_checked_against_the_primitive_limit() {
    const { assert!(MAX_PRIMITIVES <= u16::MAX as usize) };
    assert_eq!(Input::result(0), Some(Input::Result(0)));
    assert_eq!(
        Input::result(MAX_PRIMITIVES - 1),
        Some(Input::Result((MAX_PRIMITIVES - 1) as u16))
    );
    for past in [MAX_PRIMITIVES, 65_535, 65_536, 65_537, usize::MAX] {
        assert_eq!(Input::result(past), None, "{past}");
    }
}

#[test]
fn a_chain_past_the_primitive_limit_is_refused() {
    let full = chain(MAX_PRIMITIVES);
    assert_eq!(Filter::decode(&full.encode()), Some(full));
    for count in [MAX_PRIMITIVES + 1, 65_536, 70_000] {
        assert_eq!(Filter::decode(&chain(count).encode()), None, "{count}");
    }
}

#[test]
fn a_primitive_reads_only_an_earlier_result() {
    let mut forward = chain(3);
    forward.primitives[1].inputs[1] = Input::Result(1);
    assert_eq!(Filter::decode(&forward.encode()), None);
    let mut far = chain(3);
    far.primitives[2].inputs[0] = Input::Result(u16::MAX);
    assert_eq!(Filter::decode(&far.encode()), None);
    let mut merge = chain(3);
    merge.primitives[2].op = Op::Merge(vec![Input::Result(0), Input::Result(2)]);
    assert_eq!(Filter::decode(&merge.encode()), None);
    merge.primitives[2].op = Op::Merge(vec![Input::Result(0), Input::Result(1)]);
    assert_eq!(Filter::decode(&merge.encode()), Some(merge));
}

fn convolve(order: (u32, u32), kernel: usize, target: (u32, u32)) -> Op {
    Op::Convolve(Box::new(Convolve {
        order,
        kernel: vec![1.0; kernel],
        divisor: 1.0,
        bias: 0.0,
        target,
        edge: 0,
        preserve_alpha: false,
    }))
}

#[test]
fn a_convolution_keeps_its_shape_on_the_wire() {
    let with = |op| {
        let mut f = chain(2);
        f.primitives
            .insert(1, primitive(op, [Input::Result(0), Input::None]));
        f
    };
    let good = with(convolve((3, 2), 6, (2, 1)));
    assert_eq!(Filter::decode(&good.encode()), Some(good.clone()));
    // A kernel that disagrees with its order, an empty order or a target off
    // the kernel encodes as a transparent flood, and what follows it reads
    // as written.
    for op in [
        convolve((3, 3), 4, (1, 1)),
        convolve((0, 3), 0, (0, 0)),
        convolve((3, 3), 9, (3, 0)),
        convolve((65, 1), 65, (0, 0)),
    ] {
        let decoded = Filter::decode(&with(op).encode()).expect("aligned");
        assert_eq!(decoded.primitives.len(), 3);
        assert_eq!(decoded.primitives[1].op, Op::Flood([0.0; 4]));
        assert_eq!(decoded.primitives[2], chain(2).primitives[1]);
    }
    // The wire refuses the same shapes written by hand.
    let wire = good.encode();
    let order_at = 5 + 8 + 2 + 8;
    let mut empty = wire.clone();
    empty[order_at] = 0.0;
    assert_eq!(Filter::decode(&empty), None);
    let target_at = order_at + 2 + 6 + 2;
    let mut off = wire.clone();
    assert_eq!(off[target_at], 2.0);
    off[target_at] = 3.0;
    assert_eq!(Filter::decode(&off), None);
}
