//! The example's frames, built in a page for the comparison with native ones.
#[path = "../tests/scene/mod.rs"]
mod scene;

/// The frames, each its length and its encoded bytes, after their total length.
#[no_mangle]
pub extern "C" fn lit3d_frames() -> u32 {
    let mut bytes = Vec::new();
    #[cfg(exact_3d_empty_clusters)]
    let frames = {
        let mut plain = scene::solids();
        plain.lamps();
        let mut shaded = scene::shadowed_solids();
        shaded.lamps();
        let mut frames = scene::frames_with(plain);
        frames.extend(scene::frames_of::<true>(shaded));
        frames
    };
    #[cfg(not(exact_3d_empty_clusters))]
    let frames = scene::frames();
    for frame in frames {
        let frame = exact_gpu_device::encode(&frame);
        bytes.extend((frame.len() as u32).to_le_bytes());
        bytes.extend(frame);
    }
    let mut out = (bytes.len() as u32).to_le_bytes().to_vec();
    out.extend(bytes);
    Box::leak(out.into_boxed_slice()).as_ptr() as usize as u32
}
