use super::{keep, kept};

#[test]
fn seeded_crlf_keeps_the_same_shader_bytes() {
    const SOURCE: &str = "  @vertex  \r\n\r\n// entry\r\nfn lit_vertex() {  // body\r\n}\r\n";
    const KEPT: [u8; keep(SOURCE, &mut [])] = kept(SOURCE);
    assert_eq!(&KEPT[..], b"@vertex\nfn lit_vertex() {\n}\n");
}
