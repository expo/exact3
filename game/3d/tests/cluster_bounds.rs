//! Cell geometry and overflow checks inspect the actual frame-buffer writes.
use crate::room;
use exact_gpu_device::{BindingResource, Command, Frame};
use room::*;
fn buffer(f: &Frame, binding: u32) -> Vec<u8> {
    let target = f
        .commands
        .iter()
        .find_map(|c| match c {
            Command::CreateBindGroup(_, _, b) => b.iter().find_map(|b| match b.resource {
                BindingResource::Buffer(t, _, n) if b.binding == binding => Some((t, n)),
                _ => None,
            }),
            _ => None,
        })
        .unwrap();
    let mut data = vec![0; target.1 as usize];
    for c in &f.commands {
        if let Command::WriteBuffer {
            buffer,
            offset,
            bytes,
        } = c
        {
            if *buffer == target.0 {
                data[*offset as usize..*offset as usize + bytes.length as usize].copy_from_slice(
                    &f.bytes[bytes.offset as usize..(bytes.offset + bytes.length) as usize],
                );
            }
        }
    }
    data
}
#[test]
fn perspective_and_orthographic_cells_hold_their_reaching_light() {
    for ortho in [false, true] {
        let (sim, v, mut r) = prepare(
            Args {
                instances: 0,
                lamps: 1,
                ortho,
                ..Args::default()
            },
            solids(),
        );
        let f = draw(&sim, &v, &mut r, 1.0, true);
        let grid = buffer(&f, 10);
        assert_eq!(grid.len(), 160 + 16 * 9 * 24 * 16);
        let float = |i: usize| f32::from_le_bytes(grid[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!([float(0), float(1), float(2)], [0.0, 0.0, 6.0]);
        assert_eq!(float(8), f32::from(ortho));
        // The wall's centre: depth six, middle screen cell.
        let z = if ortho {
            12.0
        } else {
            (6.0f32 / 0.1).log2() * (24.0 / (1000.0f32 / 0.1).log2())
        } as usize;
        let at = 160 + ((z * 9 + 4) * 16 + 8) * 16;
        assert_eq!(&grid[at..at + 2], &[1, 0]);
    }
}
#[test]
fn a_cell_keeps_fifteen_and_a_view_keeps_256() {
    let (sim, v, mut r) = prepare(
        Args {
            instances: 0,
            lamps: 257,
            ..Args::default()
        },
        solids(),
    );
    let f = draw(&sim, &v, &mut r, 1.0, true);
    let grid = buffer(&f, 10);
    assert!(grid[160..].chunks_exact(16).all(|c| c[0] <= 15));
    assert!(grid[160..].chunks_exact(16).any(|c| c[0] == 15));
    assert_eq!(buffer(&f, 11).len(), 256 * 64);
}
#[test]
fn removing_all_lights_clears_the_cells() {
    let (mut sim, mut v, mut r) = prepare(Args::default(), solids());
    let first = draw(&sim, &v, &mut r, 1.0, true);
    let grid = buffer(&first, 10);
    assert!(grid[160..].chunks_exact(16).any(|c| c[0] != 0));
    sim.edit(|w| w.resource_mut::<Args>().lamps = 0);
    r.advance(
        &mut sim,
        &mut [&mut v],
        0,
        &exact_game_core::Settings::default(),
    );
    let second = draw(&sim, &v, &mut r, 1.0, false);
    let grid_handle = first
        .commands
        .iter()
        .find_map(|c| match c {
            Command::CreateBindGroup(_, _, b) => b.iter().find_map(|b| match b.resource {
                BindingResource::Buffer(h, _, _) if b.binding == 10 => Some(h),
                _ => None,
            }),
            _ => None,
        })
        .unwrap();
    let mut cells = 0;
    for c in &second.commands {
        if let Command::WriteBuffer {
            buffer,
            offset,
            bytes,
        } = c
        {
            if *buffer == grid_handle && *offset >= 160 {
                let data =
                    &second.bytes[bytes.offset as usize..(bytes.offset + bytes.length) as usize];
                assert!(data.iter().all(|b| *b == 0));
                cells += data.len() / 16;
            }
        }
    }
    assert!(cells > 0);
}

#[test]
fn strong_point_light_survives_cell_overflow() {
    for distance in [2.0, -2000.0] {
        let (sim, v, mut r) = prepare(
            Args {
                instances: 0,
                lamps: 256,
                bright: 255,
                distance,
                ..Args::default()
            },
            solids(),
        );
        let grid = buffer(&draw(&sim, &v, &mut r, 1.0, true), 10);
        assert!(
            grid[160..]
                .chunks_exact(16)
                .any(|c| c[0] == 15 && c[1..].contains(&254)),
            "distance {distance}"
        );
    }
}
