#![allow(dead_code)]
use exact_game_core::{
    math::{Pose, Vec3},
    Entity, Owner,
};
use exact_game_fx::*;

#[path = "../corpus/mod.rs"]
mod corpus;
#[path = "../retention_cases/mod.rs"]
mod retention_cases;

pub fn owner() -> Owner {
    Owner::Entity(Entity {
        index: 7,
        generation: 3,
    })
}
pub fn table(count: u32) -> Table {
    Table::build(
        &[Named::new("fixture", corpus::fixture(count).definition())],
        60,
        8,
    )
    .unwrap()
}
pub fn word_digest(mut hash: u64, word: u32) -> u64 {
    for byte in word.to_le_bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    hash
}
pub fn particle_words(p: &Particle) -> [u32; 16] {
    let Particle {
        slot,
        birth,
        phase,
        generation,
        position,
        velocity,
        size,
        colour,
        frame,
        spin,
        stretch,
    } = *p;
    [
        slot,
        birth.0 as u32,
        (birth.0 >> 32) as u32,
        u32::from(phase),
        generation,
        position.x.to_bits(),
        position.y.to_bits(),
        position.z.to_bits(),
        velocity.x.to_bits(),
        velocity.y.to_bits(),
        velocity.z.to_bits(),
        size.to_bits(),
        u32::from_le_bytes(colour),
        frame,
        spin.to_bits(),
        stretch.to_bits(),
    ]
}
/// Every reported field, including absent slots, over shapes, curves, density and long ticks.
pub fn digest() -> u64 {
    let mut hash = 0xcbf29ce484222325;
    for shape in 0..4 {
        for curve in [
            Curve::Linear,
            Curve::EaseIn,
            Curve::EaseOut,
            Curve::EaseInOut,
            Curve::Step,
        ] {
            let e = corpus::digest(shape, curve);
            let table = Table::build(&[Named::new("fixture", e.definition())], 60, 8).unwrap();
            let look = Emit::stream(Id(0))
                .since(Tick((1 << 32) - 5))
                .phase(128)
                .density(0.75);
            let who = owner();
            let particles = Particles {
                effect: table.effect(Id(0)).unwrap(),
                look: &look.now,
                owner: &who,
                pose: Pose {
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    scale: Vec3::new(2.0, 3.0, 4.0),
                    ..Pose::IDENTITY
                },
                ring: None,
                dimensions: 3,
            };
            for elapsed in [0, 1, 18, 35, 36, 45, 50, 1 << 32, 1 << 40] {
                for phase in [0, 128, 255] {
                    for slot in 0..particles.effect.slots {
                        let time = Time {
                            tick: Tick(look.now.since.0 + elapsed),
                            phase,
                        };
                        if let Some(p) = particles.at(slot, time).unwrap() {
                            for word in particle_words(&p) {
                                hash = word_digest(hash, word);
                            }
                        } else {
                            hash = word_digest(hash, u32::MAX);
                        }
                    }
                }
            }
        }
    }
    for boundary in [0.0625, 1.0] {
        for phase in [0, 128, 255] {
            let seconds = (3599.0 + phase as f32 / 256.0) / 60.0;
            for drag in [boundary / 60.0, boundary / (3599.0 / 60.0)] {
                for (v, g) in [(2.0, 0.0), (0.0, 1.0)] {
                    hash = word_digest(
                        hash,
                        definition::fx_motion(0.0, v, g, drag, seconds).to_bits(),
                    );
                }
            }
        }
    }
    let mut ring = Ring::new(6);
    for tick in 0..=100 {
        ring.sample(
            Tick(tick),
            Tick(tick.saturating_sub(1)),
            Pose {
                translation: Vec3::new(tick as f32, 0.0, 0.0),
                ..Pose::IDENTITY
            },
            tick as u32,
            false,
        );
    }
    for tick in [84, 83] {
        ring.restore(Some(Tick(tick)));
        ring.sample(Tick(tick), Tick(tick), Pose::IDENTITY, 65536, false);
        for record in ring.payload() {
            for bytes in record.chunks_exact(4) {
                hash = word_digest(hash, u32::from_le_bytes(bytes.try_into().unwrap()));
            }
        }
    }
    for &(boundary, targets) in retention_cases::GAPS {
        for present_each in [false, true] {
            for word in retention_cases::gap(boundary, targets, present_each, |_| {}) {
                hash = word_digest(hash, word);
            }
        }
    }
    let mut ring = Ring::new(36);
    let mut trail = TrailPoints::new(TrailEffect::points(3).life(36));
    for tick in 50..=200 {
        let pose = Pose {
            translation: Vec3::new(tick as f32, 0.0, 0.0),
            ..Pose::IDENTITY
        };
        ring.sample(Tick(tick), Tick(tick - 1), pose, 65536, false);
        trail.sample(Tick(tick), pose, false);
        if [101, 102, 200].contains(&tick) {
            for record in ring.payload().into_iter().chain(trail.payload()) {
                for bytes in record.chunks_exact(4) {
                    hash = word_digest(hash, u32::from_le_bytes(bytes.try_into().unwrap()));
                }
            }
        }
    }
    hash
}
pub fn frame(count: u32) -> u64 {
    let table = table(count);
    let look = Emit::burst(Id(0));
    let who = owner();
    let particles = Particles {
        effect: table.effect(Id(0)).unwrap(),
        look: &look.now,
        owner: &who,
        pose: Pose::IDENTITY,
        ring: None,
        dimensions: 3,
    };
    let mut hash = 0;
    for slot in 0..count {
        let p = particles
            .at(
                slot,
                Time {
                    tick: Tick(18),
                    phase: 128,
                },
            )
            .unwrap()
            .unwrap();
        hash ^= u64::from(std::hint::black_box(p).position.x.to_bits());
    }
    std::hint::black_box(hash)
}

pub fn validate_shader(name: &str, source: impl AsRef<str>) {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let whole = exact_game_render_core::Shader::assemble("snippet", source.as_ref());
    let module = naga::front::wgsl::parse_str(&whole.text).unwrap_or_else(|error| {
        panic!(
            "effect `{name}`, WGSL diagnostic: {}",
            error.emit_to_string(&whole.text)
        )
    });
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|error| {
            panic!("effect `{name}` has an invalid signature or module: {error}")
        });
}
