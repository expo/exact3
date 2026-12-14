use super::*;

#[test]
fn windows_and_unix_shader_sources_emit_the_same_bytes() {
    const SOURCE: &str =
        "  @vertex  \r\n  \r\n// vertex entry point\r\nfn lit_vertex() { // body\r\n}\r\n";
    const EXPECTED: &[u8] = b"@vertex\nfn lit_vertex() {\n}\n";
    const BYTES: [u8; kept_len(SOURCE)] = kept(SOURCE);
    const UNIX: &str = "  @vertex  \n  \n// vertex entry point\nfn lit_vertex() { // body\n}\n";
    assert_eq!(BYTES, kept::<{ kept_len(UNIX) }>(UNIX));
    assert_eq!(BYTES.as_slice(), EXPECTED);
}
