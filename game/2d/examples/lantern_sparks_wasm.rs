#[path = "../tests/lantern_frames/mod.rs"]
mod reading;

#[no_mangle]
pub extern "C" fn lantern_frames() -> u32 {
    let bytes = reading::encoded();
    let mut packet = (bytes.len() as u32).to_le_bytes().to_vec();
    packet.extend(bytes);
    Box::leak(packet.into_boxed_slice()).as_ptr() as usize as u32
}

#[no_mangle]
pub extern "C" fn lantern_prepare(tick: u32) -> *mut reading::Reading {
    Box::into_raw(Box::new(reading::prepare(u64::from(tick))))
}
#[no_mangle]
pub extern "C" fn lantern_measure(reading: &mut reading::Reading, repeats: u32) {
    reading::measure(reading, repeats);
}
