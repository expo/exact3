use exact_gpu_device::*;

pub fn quad_frame() -> Frame {
    let mut frame = exact_gpu_web_fixture::scene(1);
    frame
        .commands
        .retain(|c| !matches!(c, Command::Present { .. }));
    frame
}
