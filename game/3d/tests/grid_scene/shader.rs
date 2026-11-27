//! Test mutations of the shader actually submitted to the device.
use exact_gpu_device::{Command, Frame};
pub fn shader(frame: &mut Frame, change: impl Fn(&str) -> String) {
    for c in &mut frame.commands {
        if let Command::CreateShaderModule(_, source, _) = c {
            let s = std::str::from_utf8(
                &frame.bytes[source.offset as usize..(source.offset + source.length) as usize],
            )
            .unwrap();
            if !s.contains("fn lit_local(") {
                continue;
            }
            let s = change(s);
            source.offset = frame.bytes.len() as u32;
            source.length = s.len() as u32;
            frame.bytes.extend(s.as_bytes());
        }
    }
}
