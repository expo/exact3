use crate::{wire::Wire, *};
/// The frame descriptor is derived from the same declarations as the Rust codec.
pub fn frame_schema() -> String {
    format!(
        "// Generated from Rust wire declarations; run the frames generator.\nexport const frameSchema = {{magic:{:?},version:{},record:{}}};\n",
        std::str::from_utf8(wire::FRAME_MAGIC).unwrap(),
        wire::FRAME_VERSION,
        Frame::schema()
    ) + &reply_schema()
}
/// Length-prefixed frames cover every command and nested descriptor field mutation.
pub fn frame_corpus() -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for command in Command::examples_for(true) {
        let bytes = encode(&Frame {
            commands: vec![command],
            bytes: vec![0, 1, 255],
        });
        for byte in (bytes.len() as u32).to_le_bytes().into_iter().chain(bytes) {
            write!(&mut out, "{byte:02x}").unwrap();
        }
        out.push('\n');
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generated_frames_are_current_and_stale_seeds_fail() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ring");
        let schema = std::fs::read(root.join("frame-schema.mjs")).unwrap();
        let corpus = std::fs::read(root.join("tests/frame-cases.hex")).unwrap();
        assert_eq!(
            std::fs::read(root.join("reply-schema.mjs")).unwrap(),
            reply_schema().as_bytes()
        );
        let current =
            |s: &[u8], c: &[u8]| s == frame_schema().as_bytes() && c == frame_corpus().as_bytes();
        assert!(
            current(&schema, &corpus),
            "stale files; fix: run the frames generator"
        );
        assert!(!current(&schema[1..], &corpus), "stale schema seed");
        assert!(!current(&schema, &corpus[1..]), "stale corpus seed");
        assert!(
            std::process::Command::new("bun")
                .arg(root.join("../device/generate-reader.mjs"))
                .arg("--check")
                .status()
                .unwrap()
                .success(),
            "stale command reader; fix: run the frames generator"
        );
    }
}
