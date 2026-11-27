//! Native frames and pixels consumed by the browser's command reader.
use exact_gpu_device::Frame;
pub fn record(name: &str, frames: &[Frame], pictures: &[Vec<u8>]) {
    let Ok(dir) = std::env::var("CLUSTER_REVISION_RECORD") else {
        return;
    };
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let rows: Vec<_> = frames
        .iter()
        .zip(pictures)
        .map(|(f, p)| {
            format!(
                "{{\"frame\":\"{}\",\"picture\":\"{}\"}}",
                hex(&exact_gpu_device::encode(f)),
                hex(p)
            )
        })
        .collect();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        std::path::Path::new(&dir).join(format!("{name}.json")),
        format!("[{}]", rows.join(",")),
    )
    .unwrap();
}
