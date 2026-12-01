//! A baked five-picture material arrived and drawn by the browser build.
#[cfg(target_arch = "wasm32")]
#[path = "../tests/model_scene/bundle.rs"]
mod bundle;
#[cfg(target_arch = "wasm32")]
#[path = "../tests/material_maps/scene.rs"]
mod maps;
#[cfg(target_arch = "wasm32")]
#[path = "../tests/probe/target.rs"]
mod target;

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn material_maps_frame() -> u32 {
    let baked = bundle::read(include_bytes!(env!("MODEL_MAPS_ASSETS")));
    let (mut frame, _) = maps::render(false, &baked.catalogue, |digest| {
        baked
            .records
            .iter()
            .find(|r| r.0 == digest)
            .unwrap()
            .1
            .clone()
    });
    frame.commands.pop().expect("float readback");
    let bytes = exact_gpu_device::encode(&frame);
    let mut out = (bytes.len() as u32).to_le_bytes().to_vec();
    out.extend(bytes);
    Box::leak(out.into_boxed_slice()).as_ptr() as usize as u32
}
