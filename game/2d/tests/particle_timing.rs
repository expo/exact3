#![allow(unexpected_cfgs)]
mod common;
mod particle_measure;
use common::*;
use std::time::Instant;

#[test]
#[ignore = "records particle frame costs on the available device"]
fn particle_frame_readings() {
    let sparse = cfg!(exact_particles_sparse);
    for slots in if sparse {
        vec![16_384]
    } else {
        vec![2_880, 16_384]
    } {
        let alive = if sparse {
            (0..slots)
                .filter(|slot| exact_game_fx::definition::fx_draw(0, *slot, 0, 0) >> 16 < 407)
                .count()
        } else {
            slots as usize
        };
        if sparse {
            assert_eq!(alive, 100);
        }
        let (mut r, s, v) = particle_measure::prepared(slots);
        let first = particle_measure::frame(&mut r, &s, &v);
        let started = Instant::now();
        let mut last = particle_measure::frame(&mut r, &s, &v);
        for _ in 1..10_000 {
            last = std::hint::black_box(particle_measure::frame(&mut r, &s, &v));
        }
        let frame = started.elapsed() / 10_000;
        assert_eq!(written(&last), 352);
        let mut device = gpu::open("particle frame reading").expect("a device for the reading");
        let packet = particle_measure::encoded(slots, 0);
        let n = u32::from_le_bytes(packet[..4].try_into().unwrap()) as usize;
        let target = exact_gpu_device::decode(&packet[4..4 + n]).unwrap();
        gpu::submit(&mut device, &target).unwrap();
        gpu::submit(&mut device, &first).unwrap();
        let started = Instant::now();
        for _ in 0..30 {
            gpu::submit(&mut device, &last).unwrap();
        }
        eprintln!("capacity={slots} live={alive}: CPU frame={frame:?}; data uploads=0; uniform=352; submit-and-complete={:?}; GPU timestamps unavailable through this device interface",started.elapsed()/30);
        if let Ok(dir) = std::env::var("PARTICLE_RECORD") {
            std::fs::write(format!("{dir}/measure-{slots}.bin"), packet).unwrap();
        }
    }
}
