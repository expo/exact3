//! The seeded defect of `1186/unit-throughout`: lengths held and computed as floats,
//! most of them where no token names a float type. `tests/unit_throughout.rs` must
//! refuse every item of this file; nothing links it.
struct Stored {
    width: f32,
}

/// A gap multiplied by a count inside a closure, and the product cast to an integer.
fn gaps(gap: f64, count: i64) -> i64 {
    let scaled = |n: i64| gap * n as f64;
    scaled(count) as i64
}

/// Inferred locals, a hypotenuse and a square root, a float passed to a function, and a
/// comparison with zero.
fn inferred(stored: &Stored) -> bool {
    let gap = stored.width;
    let far = gap.hypot(gap).sqrt();
    gaps(far.into(), 2) > 0 && gap > 0.
}

fn main() {
    let lengths = [Stored { width: 1.5 }, Stored { width: 2.25 }];
    let sum = lengths[0].width + lengths[1].width;
    assert_eq!(sum as i32, 3);
    assert!(inferred(&lengths[0]));
}
