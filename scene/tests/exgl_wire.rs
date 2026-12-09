//! Shared golden-vector and fail-closed mutation tests for the table-generated
//! `EXGL` v1-v3 codecs in Rust (`exact_scene::exgl`), compiled Swift (`ExglWire.swift`),
//! and generated Kotlin (`ExglWire.kt`) (`LLP 1236.000` D2, W1, P15).
use exact_scene::exgl::{
    decode_base64, decode_raw, encode_base64, encode_v1, encode_v2, encode_v3, ExglDocument,
    ExglGlyph, ExglLine, ExglRun, DECO_LINE_THROUGH, DECO_UNDERLINE, EXGL_MAGIC, FLAG_RTL,
    GLYPH_TAIL_MAGIC, MAX_VERSION, MIN_VERSION,
};
use std::path::Path;

fn sample_v3_doc() -> ExglDocument {
    let source_text = "Hi 🌍 مرحبا".to_owned();
    // "Hi " = 0..3, "🌍" = 3..7, " " = 7..8, "مرحبا" = 8..18
    assert_eq!(source_text.len(), 18);
    ExglDocument {
        version: 3,
        rtl: true,
        source_text,
        lines: vec![
            ExglLine {
                origin_x: 1.5,
                origin_y: 2.25,
                baseline: 14.0,
                used: 92.5,
                height: 19.0,
                runs: vec![
                    ExglRun {
                        face_index: 0,
                        size_bits: 16.0_f32.to_bits(),
                        color_rgba: 0x1122_33FF,
                        decorations: DECO_UNDERLINE,
                        glyphs: vec![
                            ExglGlyph {
                                gid: 41,
                                x: 1.5,
                                y: 16.25,
                                advance: 8.5,
                                source_start: 0,
                                source_end: 1,
                            },
                            ExglGlyph {
                                gid: 76,
                                x: 10.0,
                                y: 16.25,
                                advance: 14.0,
                                source_start: 3,
                                source_end: 7,
                            },
                        ],
                    },
                    ExglRun {
                        face_index: 3,
                        size_bits: 20.5_f32.to_bits(),
                        color_rgba: 0xAA00_BBCC,
                        decorations: DECO_UNDERLINE | DECO_LINE_THROUGH,
                        glyphs: vec![ExglGlyph {
                            gid: 512,
                            x: 24.0,
                            y: 16.25,
                            advance: 11.25,
                            source_start: 8,
                            source_end: 18,
                        }],
                    },
                ],
            },
            ExglLine {
                origin_x: 0.0,
                origin_y: 22.0,
                baseline: 13.5,
                used: 0.0,
                height: 18.0,
                runs: vec![],
            },
        ],
    }
}

fn sample_v2_doc() -> ExglDocument {
    ExglDocument {
        version: 2,
        rtl: false,
        source_text: "Hello!".to_owned(),
        lines: vec![ExglLine {
            origin_x: 0.0,
            origin_y: 0.0,
            baseline: 12.0,
            used: 44.0,
            height: 16.0,
            runs: vec![ExglRun {
                face_index: 1,
                size_bits: 15.0_f32.to_bits(),
                color_rgba: 0,
                decorations: 0,
                glyphs: vec![ExglGlyph {
                    gid: 99,
                    x: 0.0,
                    y: 12.0,
                    advance: 9.0,
                    source_start: 0,
                    source_end: 6,
                }],
            }],
        }],
    }
}

fn sample_v1_lines() -> Vec<ExglLine> {
    vec![ExglLine {
        origin_x: 0.0,
        origin_y: 4.0,
        baseline: 11.5,
        used: 30.0,
        height: 15.0,
        runs: vec![ExglRun {
            face_index: 2,
            size_bits: 14.0_f32.to_bits(),
            color_rgba: 0,
            decorations: 0,
            glyphs: vec![
                ExglGlyph { gid: 7, x: 0.0, y: 15.5, advance: 0.0, source_start: 0, source_end: 0 },
                ExglGlyph { gid: 8, x: 7.5, y: 15.5, advance: 0.0, source_start: 0, source_end: 0 },
            ],
        }],
    }]
}

fn sample_empty_v3_doc() -> ExglDocument {
    ExglDocument { version: 3, rtl: false, source_text: String::new(), lines: vec![] }
}

fn malformed_seeds(valid_v3: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    let mut bad_magic = valid_v3.to_vec();
    bad_magic[0] = b'X';

    let mut bad_version_0 = valid_v3.to_vec();
    bad_version_0[4..6].copy_from_slice(&0u16.to_le_bytes());

    let mut bad_version_4 = valid_v3.to_vec();
    bad_version_4[4..6].copy_from_slice(&4u16.to_le_bytes());

    let truncated_mid = valid_v3[..valid_v3.len() - 5].to_vec();

    let mut bad_utf8 = valid_v3.to_vec();
    // source_text begins at offset 16 (after 12 B base header + 4 B text_len).
    bad_utf8[16] = 0xFF;
    bad_utf8[17] = 0xFE;

    let mut nan_float = valid_v3.to_vec();
    let line0_offset = 16 + 18;
    nan_float[line0_offset..line0_offset + 4].copy_from_slice(&f32::NAN.to_bits().to_le_bytes());

    let mut inf_size = valid_v3.to_vec();
    let run0_size_offset = 16 + 18 + 24 + 4;
    inf_size[run0_size_offset..run0_size_offset + 4]
        .copy_from_slice(&f32::INFINITY.to_bits().to_le_bytes());

    let mut bad_source_range = valid_v3.to_vec();
    // glyph 0 source_end is at line0(24) + run0(17) + gid(2) + x(4) + y(4) + adv(4) + s0(4) = +59
    let s1_offset = 16 + 18 + 24 + 17 + 18;
    bad_source_range[s1_offset..s1_offset + 4].copy_from_slice(&999u32.to_le_bytes());

    let mut inverted_source_range = valid_v3.to_vec();
    let s0_offset = 16 + 18 + 24 + 17 + 14;
    inverted_source_range[s0_offset..s0_offset + 4].copy_from_slice(&5u32.to_le_bytes());
    inverted_source_range[s1_offset..s1_offset + 4].copy_from_slice(&2u32.to_le_bytes());

    let mut trailing_byte = valid_v3.to_vec();
    trailing_byte.push(0x00);

    let mut overflowing_line_count = valid_v3[..16 + 18].to_vec();
    overflowing_line_count[8..12].copy_from_slice(&u32::MAX.to_le_bytes());

    vec![
        ("bad_magic", bad_magic),
        ("bad_version_0", bad_version_0),
        ("bad_version_4", bad_version_4),
        ("truncated_mid", truncated_mid),
        ("bad_utf8", bad_utf8),
        ("nan_float", nan_float),
        ("inf_size", inf_size),
        ("bad_source_range", bad_source_range),
        ("inverted_source_range", inverted_source_range),
        ("trailing_byte", trailing_byte),
        ("overflowing_line_count", overflowing_line_count),
    ]
}

#[test]
fn exgl_rust_roundtrip_v1_v2_v3_and_malformed_seeds() {
    assert_eq!(EXGL_MAGIC, *b"EXGL");
    assert_eq!(GLYPH_TAIL_MAGIC, 0x4C47_5845);
    assert_eq!(MIN_VERSION, 1);
    assert_eq!(MAX_VERSION, 3);
    assert_eq!(FLAG_RTL, 1);
    assert_eq!(DECO_UNDERLINE, 1);
    assert_eq!(DECO_LINE_THROUGH, 2);

    let v3 = sample_v3_doc();
    let v3_raw = encode_v3(&v3);
    assert_eq!(decode_raw(&v3_raw).unwrap(), v3);
    let v3_b64 = encode_base64(&v3_raw);
    assert_eq!(decode_base64(&v3_b64).unwrap(), v3);

    let v2 = sample_v2_doc();
    let v2_raw = encode_v2(&v2);
    assert_eq!(decode_raw(&v2_raw).unwrap(), v2);
    assert_eq!(decode_base64(&encode_base64(&v2_raw)).unwrap(), v2);
    // Exhaustively check all 64 RFC 4648 base64 sextets (`A-Z`, `a-z`, `0-9`, `+`, `/`),
    // including sextet 56 ('4') inside a full EXGL v3 document carrying all 64 sextet patterns.
    let sextet_doc = ExglDocument {
        version: 3,
        rtl: false,
        source_text: (0x20u8..=0x7Eu8).map(char::from).collect(),
        lines: v3.lines.clone(),
    };
    let sextet_raw = encode_v3(&sextet_doc);
    let sextet_b64 = encode_base64(&sextet_raw);
    assert!(sextet_b64.contains('4'), "base64 output must cover sextet 56 ('4')");
    assert_eq!(decode_base64(&sextet_b64).unwrap(), sextet_doc);
    // Direct check of all 64 sextets packed into 48 bytes (`0, 1, ..., 63`).
    let mut packed_64 = Vec::with_capacity(48);
    for g in (0u8..64).step_by(4) {
        let (a, b, c, d) = (g, g + 1, g + 2, g + 3);
        packed_64.push((a << 2) | (b >> 4));
        packed_64.push((b << 4) | (c >> 2));
        packed_64.push((c << 6) | d);
    }
    assert_eq!(
        encode_base64(&packed_64),
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
    );

    let v1_lines = sample_v1_lines();
    let mut v1_raw = Vec::new();
    encode_v1(&v1_lines, &mut v1_raw);
    let v1_decoded = decode_raw(&v1_raw).unwrap();
    assert_eq!(v1_decoded.version, 1);
    assert!(!v1_decoded.rtl);
    assert!(v1_decoded.source_text.is_empty());
    assert_eq!(v1_decoded.lines, v1_lines);

    let empty = sample_empty_v3_doc();
    let empty_raw = encode_v3(&empty);
    assert_eq!(decode_raw(&empty_raw).unwrap(), empty);

    for (name, bytes) in malformed_seeds(&v3_raw) {
        assert!(
            decode_raw(&bytes).is_err(),
            "Rust EXGL decoder must reject malformed seed `{name}`"
        );
        let wire = encode_base64(&bytes);
        assert!(
            decode_base64(&wire).is_err(),
            "Rust EXGL base64 decoder must reject malformed seed `{name}`"
        );
    }

    for bad_b64 in ["", "not!valid!b64", "AAAA=", "A==="] {
        assert!(
            decode_base64(bad_b64).is_err(),
            "Rust EXGL decoder must reject invalid base64 `{bad_b64}`"
        );
    }
}

#[test]
fn exgl_kotlin_checked_in_matches_generated_p15() {
    let repo_root =
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("scene under workspace root");
    let kt_path =
        repo_root.join("android/hybrid/app/src/main/java/exact/android/tier2/ExglWire.kt");
    let actual = std::fs::read_to_string(&kt_path).unwrap_or_else(|e| {
        panic!("missing generated Kotlin EXGL codec at {}: {e}", kt_path.display())
    });
    assert_eq!(
        actual,
        exact_scene::EXGL_KOTLIN,
        "P15 drift: {} differs from codegen_exgl output; regenerate from scene/tables/exgl.json",
        kt_path.display()
    );
}

#[cfg(all(target_os = "macos", feature = "native_headers"))]
#[test]
fn exgl_swift_generated_decoder_matches_rust_golden_vectors_and_rejects_all_malformed_seeds() {
    use std::fmt::Write as _;
    use std::process::Command;

    let v3 = sample_v3_doc();
    let v3_raw = encode_v3(&v3);
    let v2 = sample_v2_doc();
    let v2_raw = encode_v2(&v2);
    let v1_lines = sample_v1_lines();
    let mut v1_raw = Vec::new();
    encode_v1(&v1_lines, &mut v1_raw);
    let empty_raw = encode_v3(&sample_empty_v3_doc());

    let hex_bytes = |bytes: &[u8]| -> String {
        let mut s = String::from("[");
        for (i, b) in bytes.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            let _ = write!(s, "{b}");
        }
        s.push(']');
        s
    };

    let mut malformed_swift = String::new();
    for (name, bytes) in malformed_seeds(&v3_raw) {
        let _ = writeln!(malformed_swift, "  ({name:?}, {}),", hex_bytes(&bytes));
    }

    let driver = format!(
        r#"import CoreGraphics
import Foundation

func decodeBytes(_ bytes: [UInt8]) -> ExglWire.DecodedDocument? {{
  bytes.withUnsafeBytes {{ ExglWire.decodeRaw($0, start: 0, length: $0.count) }}
}}

func check(_ cond: Bool, _ msg: String) {{
  if !cond {{
    fputs("FAIL: \(msg)\n", stderr)
    exit(1)
  }}
}}

let v3Raw: [UInt8] = {v3_raw}
let v3Doc = decodeBytes(v3Raw)
check(v3Doc != nil, "v3 decode must succeed")
let d3 = v3Doc!
check(d3.version == 3, "v3 version")
check(d3.isRTL == true, "v3 rtl")
check(d3.sourceText == "Hi 🌍 مرحبا", "v3 sourceText")
check(d3.lines.count == 2, "v3 lines.count")
check(d3.lines[0].originX == 1.5 && d3.lines[0].originY == 2.25 && d3.lines[0].baseline == 14.0 && d3.lines[0].used == 92.5 && d3.lines[0].height == 19.0, "v3 line 0 metrics")
check(d3.lines[0].runs.count == 2, "v3 line 0 runs.count")
let r0 = d3.lines[0].runs[0]
check(r0.faceIndex == 0 && r0.sizeBits == Float(16.0).bitPattern && r0.colorRgba == 0x112233FF && r0.decorations == 1, "v3 run 0 header")
check(r0.glyphs == [41, 76], "v3 run 0 glyphs")
check(r0.positions == [CGPoint(x: 1.5, y: 16.25), CGPoint(x: 10.0, y: 16.25)], "v3 run 0 positions")
check(r0.advances == [8.5, 14.0], "v3 run 0 advances")
check(r0.sourceStarts == [0, 3] && r0.sourceEnds == [1, 7], "v3 run 0 source ranges")
let r1 = d3.lines[0].runs[1]
check(r1.faceIndex == 3 && r1.sizeBits == Float(20.5).bitPattern && r1.colorRgba == 0xAA00BBCC && r1.decorations == 3, "v3 run 1 header")
check(r1.glyphs == [512] && r1.sourceStarts == [8] && r1.sourceEnds == [18], "v3 run 1 glyph")
check(d3.lines[1].runs.isEmpty && d3.lines[1].originY == 22.0, "v3 line 1 empty")

let v3Wire = "{v3_b64}"
let d3Wire = ExglWire.decodeWire(v3Wire)
check(d3Wire != nil && d3Wire!.sourceText == d3.sourceText && d3Wire!.lines.count == 2, "v3 base64 roundtrip")

let v2Raw: [UInt8] = {v2_raw}
let d2 = decodeBytes(v2Raw)
check(d2 != nil && d2!.version == 2 && !d2!.isRTL && d2!.sourceText == "Hello!", "v2 header")
check(d2!.lines.count == 1 && d2!.lines[0].runs.count == 1, "v2 structure")
check(d2!.lines[0].runs[0].colorRgba == 0 && d2!.lines[0].runs[0].decorations == 0 && d2!.lines[0].runs[0].glyphs == [99], "v2 run")

let v1Raw: [UInt8] = {v1_raw}
let d1 = decodeBytes(v1Raw)
check(d1 != nil && d1!.version == 1 && !d1!.isRTL && d1!.sourceText.isEmpty, "v1 header")
check(d1!.lines.count == 1 && d1!.lines[0].runs.count == 1, "v1 structure")
check(d1!.lines[0].runs[0].glyphs == [7, 8] && d1!.lines[0].runs[0].advances.isEmpty, "v1 glyphs")

let emptyRaw: [UInt8] = {empty_raw}
let dEmpty = decodeBytes(emptyRaw)
check(dEmpty != nil && dEmpty!.version == 3 && dEmpty!.sourceText.isEmpty && dEmpty!.lines.isEmpty, "empty v3")

let malformed: [(String, [UInt8])] = [
{malformed_swift}]
for (name, bytes) in malformed {{
  check(decodeBytes(bytes) == nil, "Swift ExglWire must reject malformed seed \(name)")
}}
check(ExglWire.decodeWire("") == nil, "Swift ExglWire must reject empty wire")
check(ExglWire.decodeWire("not!valid!b64") == nil, "Swift ExglWire must reject invalid base64")
print("SWIFT_EXGL_OK")
"#,
        v3_raw = hex_bytes(&v3_raw),
        v3_b64 = encode_base64(&v3_raw),
        v2_raw = hex_bytes(&v2_raw),
        v1_raw = hex_bytes(&v1_raw),
        empty_raw = hex_bytes(&empty_raw),
    );

    let stamp = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("exact-exgl-swift-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let wire_path = dir.join("ExglWire.swift");
    let main_path = dir.join("main.swift");
    let bin_path = dir.join("exgl_check");
    std::fs::write(&wire_path, exact_scene::EXGL_SWIFT).unwrap();
    std::fs::write(&main_path, driver).unwrap();

    let compile = Command::new("xcrun")
        .args(["swiftc", "-swift-version", "5", "-o"])
        .arg(&bin_path)
        .arg(&wire_path)
        .arg(&main_path)
        .output()
        .expect("invoke xcrun swiftc");
    assert!(
        compile.status.success(),
        "swiftc failed compiling ExglWire.swift:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&compile.stdout),
        String::from_utf8_lossy(&compile.stderr)
    );

    let run = Command::new(&bin_path).output().expect("run compiled Swift EXGL check");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "Swift ExglWire golden test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        String::from_utf8_lossy(&run.stdout).contains("SWIFT_EXGL_OK"),
        "expected SWIFT_EXGL_OK marker"
    );
}
