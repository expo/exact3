//! The local-light room and frame readings on a page.
#[path = "../tests/room/mod.rs"]
mod room;
#[no_mangle]
pub extern "C" fn lit3d_frames() -> u32 {
    let mut bytes = Vec::new();
    for frame in room::frames() {
        let frame = exact_gpu_device::encode(&frame);
        bytes.extend((frame.len() as u32).to_le_bytes());
        bytes.extend(frame);
    }
    let mut out = (bytes.len() as u32).to_le_bytes().to_vec();
    out.extend(bytes);
    Box::leak(out.into_boxed_slice()).as_ptr() as usize as u32
}
#[no_mangle]
pub extern "C" fn cluster_cpu(lamps: u32, moving: u32, loops: u32) -> u32 {
    let (sim, v, mut r) = room::prepare(
        room::Args {
            lamps,
            moving,
            ..room::Args::default()
        },
        room::solids(),
    );
    room::draw(&sim, &v, &mut r, 1.0, true);
    let mut bytes = 0;
    for i in 0..loops {
        let phase = if moving == 0 {
            1.0
        } else {
            (i % 100) as f32 / 100.0
        };
        bytes += std::hint::black_box(room::draw(&sim, &v, &mut r, phase, false))
            .bytes
            .len() as u32;
    }
    bytes
}
