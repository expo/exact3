//! Definitions shared by the hostless corpus and the device readback cases.
#![allow(dead_code)]
use exact_game_fx::*;

pub const fn fixture(count: u32) -> Effect {
    Effect::burst(count)
        .life(36)
        .jitter(8.0)
        .sphere(2.0)
        .speed(1.0, 4.0)
        .spread(2.5)
        .gravity([0.0, -9.8, 0.5])
        .drag(0.000001)
        .colour([255, 180, 30, 255], [80, 20, 0, 0])
        .size(0.2, 0.01)
        .picture(0, 8)
}
pub const fn digest(shape: u32, curve: Curve) -> Effect {
    let mut effect = Effect::rate(520.0)
        .life(36)
        .jitter(9.0)
        .sphere(2.0)
        .speed(1.0, 4.0)
        .spread(2.1)
        .drag(0.3)
        .gravity([0.5, -9.8, 0.2])
        .size(0.2, 0.0)
        .size_curve(curve)
        .colour([255, 128, 64, 255], [40, 60, 20, 0])
        .colour_curve(curve)
        .picture(0, 8);
    effect.shape.kind = shape;
    effect
}
pub const fn readback(burst: bool) -> Effect {
    let effect = if burst {
        Effect::burst(64)
    } else {
        Effect::rate(200.0)
    };
    effect
        .life(12)
        .jitter(3.0)
        .sphere(1.0)
        .speed(0.5, 2.0)
        .spread(1.0)
        .gravity([0.5, -2.0, 0.0])
        .drag(0.3)
        .size(0.75, 0.25)
        .colour([251, 107, 53, 231], [11, 43, 151, 23])
        .spin(0.2)
        .picture(0, 4)
}
pub const fn surface(picture: bool) -> Effect {
    let effect = Effect::burst(1).life(12).size(4.0, 4.0);
    if picture {
        effect.picture(1, 3)
    } else {
        effect
    }
}
pub const DENSITY: Effect = Effect::rate(60.0)
    .life(12)
    .sphere(1.0)
    .speed(0.5, 2.0)
    .size(0.5, 0.25);
pub const QUAD: Effect = Effect::burst(1)
    .life(12)
    .size(2.0, 1.0)
    .picture(0, 1)
    .colour([255, 0, 0, 255], [255, 0, 0, 255]);
pub const KEPT: Effect = Effect::burst(1).life(12).size(2.0, 2.0).picture(0, 1);

const CURVES: [Curve; 5] = [
    Curve::Linear,
    Curve::EaseIn,
    Curve::EaseOut,
    Curve::EaseInOut,
    Curve::Step,
];
const COUNTS: [u32; 8] = [1, 24, 64, 128, 1000, 2880, 4096, 16384];
const EFFECTS: &[Effect] = &[
    readback(true),
    readback(false),
    surface(false),
    surface(true),
    DENSITY,
    QUAD,
    KEPT,
    Effect::burst(24)
        .life(36)
        .speed(2.0, 5.0)
        .size(0.08, 0.0)
        .additive(),
    Effect::burst(24)
        .life(36)
        .speed(2.0, 5.0)
        .size(0.18, 0.0)
        .additive(),
    Effect::burst(16384).life(60).sphere(4.0).size(0.03, 0.03),
    Effect::burst(64)
        .life(36)
        .size(2.0, 2.0)
        .colour([255, 0, 0, 255], [255, 0, 0, 255]),
    Effect::burst(1).life(36).world(),
    Effect::burst(1).life(6).world(),
    Effect::burst(24),
    Effect::rate(40.0),
    Effect::rate(4800.0),
    Effect::rate(600.0).sphere(2.0).life(16).speed(2.0, 4.0),
    Effect::burst(1).life(120).speed(2.0, 2.0),
    Effect::burst(1)
        .life(3600)
        .speed(1.0, 1.0)
        .drag(1.0 / 960.0)
        .size(0.0, 0.0),
    Effect::burst(1)
        .life(3600)
        .speed(1.0, 1.0)
        .drag(4.0)
        .size(0.0, 0.0),
    Effect::burst(1).life(2).world(),
    Effect::burst(24).life(36).picture(2, 4),
    Effect::rate(40.0).life(36).picture(2, 4),
    Effect::rate(4800.0).life(36).picture(2, 4),
    Effect::burst(24)
        .life(36)
        .speed(2.0, 5.0)
        .spread(3.0)
        .gravity([0.0, -4.0, 0.0])
        .size(0.18, 0.0)
        .colour([255, 205, 75, 255], [255, 100, 25, 0])
        .additive(),
    Effect::burst(24).life(36),
    Effect::burst(24).life(1),
    Effect::burst(24).life(1).jitter(0.5).picture(0, 1),
    Effect::burst(1).life(10).world(),
    Effect::rate(4800.0).life(36),
    Effect::rate(30720.0).life(1),
    Effect::rate(40.0).life(36),
    Effect::rate(600.0).life(36).world(),
    Effect::rate(4800.0).life(36).world(),
    Effect::rate(200.0).life(36),
    Effect::rate(520.0).life(36),
    Effect::rate(3200.0).life(36),
    Effect::rate(15360.0).life(1).jitter(0.5),
    Effect::rate(60.0).life(12),
    Effect::burst(128).life(12),
    Effect::burst(64).life(30),
    Effect::burst(64).life(5).jitter(3.0),
    Effect::burst(16384).life(5),
    Effect::rate(1000.0).life(60),
    Effect::rate(8000.0).life(60),
    Effect::burst(1).life(1),
    Effect::burst(1).life(3600),
    Effect::burst(16384),
    Effect::rate(40000.0).life(1),
    Effect::rate(40000.0),
    Effect::burst(1).life(0),
    Effect::burst(1).life_ticks(0.5),
    Effect::burst(1).life(1).jitter(-1.0),
    Effect::burst(1).life(3600).jitter(1.0),
    Effect::burst(16385),
    Effect::burst(0),
    Effect::rate(0.0),
    Effect::rate(-1.0),
    Effect::rate(15360.0 / 16777216.0),
    Effect::rate(15360.0 / 16777215.0),
    Effect::burst(1).life(1).drag(f32::NAN),
    Effect::burst(1).speed(0.0, f32::INFINITY),
    Effect::burst(1).life(1).picture(3, 1),
    Effect::burst(1).life(1).picture(4, 1),
    Effect::burst(1).picture(7, 1),
    Effect::burst(1).picture(8, 1),
    Effect::burst(1).picture(0, 0),
    Effect::burst(1).picture(u32::MAX, 1),
    Effect::burst(1).cone(2.0, 3.0),
    Effect::burst(1).box_shape([1.0, 2.0, 3.0]),
    Effect::burst(1).stretch(2.0).spin(-2.0),
    Effect::burst(1).drag(-1.0),
    Effect::burst(1).size(-1.0, 0.0),
    Effect::burst(1).speed(2.0, 1.0),
];
const TRAILS: &[TrailEffect] = &[
    TrailEffect::points(24).life(18).width(0.3, 0.0),
    TrailEffect::points(3).life(6),
    TrailEffect::points(3).life(36),
    TrailEffect::points(3).life(288),
    TrailEffect::points(3).life(6).width(0.2, 0.0),
    TrailEffect::points(3).life(6).spacing(1.0),
    TrailEffect::points(3).life(2).spacing(1.0),
    TrailEffect::points(3).life(2),
    TrailEffect::points(2).life(1),
    TrailEffect::points(256).life(3600),
    TrailEffect::points(3)
        .picture(0, true)
        .additive()
        .curve(Curve::EaseInOut),
    TrailEffect::points(1),
    TrailEffect::points(257),
    TrailEffect::points(3).spacing(0.0),
];
pub const COUNT: usize = EFFECTS.len() + TRAILS.len() + 20 + COUNTS.len() + 8;
pub const fn definitions(hz: u32) -> [Named; COUNT] {
    let mut rows = [Named::new("corpus", Effect::burst(1).definition()); COUNT];
    let mut at = 0;
    while at < EFFECTS.len() {
        rows[at].definition = EFFECTS[at].definition();
        at += 1;
    }
    let mut i = 0;
    while i < TRAILS.len() {
        rows[at].definition = TRAILS[i].definition();
        at += 1;
        i += 1;
    }
    i = 0;
    while i < 20 {
        rows[at].definition = digest(i as u32 / 5, CURVES[i % 5]).definition();
        at += 1;
        i += 1;
    }
    i = 0;
    while i < COUNTS.len() {
        rows[at].definition = fixture(COUNTS[i]).definition();
        at += 1;
        i += 1;
    }
    i = 0;
    while i < 4 {
        let mut effect = fixture(128);
        effect.shape.kind = i as u32;
        rows[at].definition = effect.definition();
        at += 1;
        i += 1;
    }
    let rate = hz as f32 * 256.0;
    rows[at].definition = Effect::rate(rate).life(1).definition();
    rows[at + 1].definition = Effect::rate(f32::from_bits(rate.to_bits() + 1))
        .life(1)
        .definition();
    rows[at + 2].definition = Effect::rate(rate * 2.0).life(1).definition();
    rows[at + 3].definition = Effect::rate(f32::from_bits((rate * 2.0).to_bits() + 1))
        .life(1)
        .definition();
    rows
}
