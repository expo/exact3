use super::*;

fn ref_find_json_special(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .position(|&b| b < 0x20 || b == b'"' || b == b'\\')
        .unwrap_or(bytes.len())
}

fn ref_is_ascii(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b < 0x80)
}

#[test]
fn find_json_special_exhaustive_alignments_and_edges() {
    let edge_bytes: &[u8] = &[
        0x00, 0x01, 0x08, 0x09, 0x0a, 0x0c, 0x0d, 0x1e, 0x1f, 0x20, 0x21, 0x22, 0x23, 0x5b, 0x5c,
        0x5d, 0x7e, 0x7f, 0x80, 0x81, 0xc2, 0xe2, 0xfe, 0xff,
    ];

    // Empty and single-byte checks across all 256 byte values
    assert_eq!(find_json_special(&[]), 0);
    assert_eq!(find_json_special_swar(&[]), 0);
    for b in 0u8..=255 {
        let expected = ref_find_json_special(&[b]);
        assert_eq!(find_json_special(&[b]), expected, "byte 0x{b:02x}");
        assert_eq!(
            find_json_special_swar(&[b]),
            expected,
            "swar byte 0x{b:02x}"
        );
    }

    // Every alignment offset 0..64, various lengths 0..100, and every special/non-special edge byte
    let mut backing = [b'a'; 256];
    for align in 0..64 {
        for len in [
            0, 1, 7, 8, 9, 15, 16, 17, 31, 32, 33, 47, 48, 63, 64, 65, 97,
        ] {
            let slice = &mut backing[align..align + len];
            slice.fill(b'x');
            assert_eq!(find_json_special(slice), len);
            assert_eq!(find_json_special_swar(slice), len);
            #[cfg(target_arch = "x86_64")]
            assert_eq!(unsafe { x86::find_json_special_sse2(slice) }, len);

            // Place high bytes (0x80..=0xff) — must NOT trigger!
            for &hi in &[0x7fu8, 0x80, 0xa0, 0xc3, 0xfe, 0xff] {
                slice.fill(hi);
                assert_eq!(find_json_special(slice), len, "hi 0x{hi:02x} len {len}");
                assert_eq!(
                    find_json_special_swar(slice),
                    len,
                    "swar hi 0x{hi:02x} len {len}"
                );
            }
            slice.fill(b'a');

            // Test every position with edge bytes
            for pos in 0..len {
                for &eb in edge_bytes {
                    slice[pos] = eb;
                    let expected = ref_find_json_special(slice);
                    assert_eq!(
                        find_json_special(slice),
                        expected,
                        "align={align} len={len} pos={pos} byte=0x{eb:02x}"
                    );
                    assert_eq!(
                        find_json_special_swar(slice),
                        expected,
                        "swar align={align} len={len} pos={pos} byte=0x{eb:02x}"
                    );
                    #[cfg(target_arch = "x86_64")]
                    assert_eq!(
                        unsafe { x86::find_json_special_sse2(slice) },
                        expected,
                        "sse2 align={align} len={len} pos={pos} byte=0x{eb:02x}"
                    );
                    slice[pos] = b'a';
                }
            }
        }
    }

    // Multiple matches: must return the FIRST match
    for first in 0..70 {
        for second in (first + 1)..75 {
            let mut buf = [b'z'; 80];
            buf[first] = b'\\';
            buf[second] = b'"';
            assert_eq!(find_json_special(&buf), first);
            assert_eq!(find_json_special_swar(&buf), first);
        }
    }

    // Borrow propagation edge case in SWAR: 0x00 followed by 0x20, and 0x80 followed by 0x00
    let tricky = [0x80u8, 0x20, 0x7f, 0xff, 0x21, 0x5b, 0x00, 0x20];
    assert_eq!(find_json_special(&tricky), 6);
    assert_eq!(find_json_special_swar(&tricky), 6);
}

#[test]
fn is_ascii_simd_exhaustive_alignments_and_edges() {
    assert!(is_ascii_simd(&[]));
    assert!(is_ascii_swar(&[]));
    for b in 0u8..=255 {
        assert_eq!(is_ascii_simd(&[b]), b < 0x80);
        assert_eq!(is_ascii_swar(&[b]), b < 0x80);
    }

    let mut backing = [0x7fu8; 256];
    for align in 0..64 {
        for len in 0..=80 {
            let slice = &mut backing[align..align + len];
            slice.fill(0x7f);
            assert!(is_ascii_simd(slice));
            assert!(is_ascii_swar(slice));
            #[cfg(target_arch = "x86_64")]
            assert!(unsafe { x86::is_ascii_sse2(slice) });

            if len > 0 {
                for pos in [0, len / 2, len - 1] {
                    for &nb in &[0x80u8, 0x81, 0xfe, 0xff] {
                        slice[pos] = nb;
                        assert_eq!(is_ascii_simd(slice), ref_is_ascii(slice));
                        assert_eq!(is_ascii_swar(slice), ref_is_ascii(slice));
                        #[cfg(target_arch = "x86_64")]
                        assert!(!unsafe { x86::is_ascii_sse2(slice) });
                        slice[pos] = 0x7f;
                    }
                }
            }
        }
    }
}

#[test]
fn find_byte_and_byte2_exhaustive() {
    assert_eq!(find_byte_simd(&[], b'a'), None);
    assert_eq!(find_byte_swar(&[], b'a'), None);
    assert_eq!(find_byte2_simd(&[], b'\n', b'\r'), None);

    let mut backing = [0x41u8; 256];
    for align in 0..64 {
        for len in [0, 1, 3, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 95] {
            let slice = &mut backing[align..align + len];
            slice.fill(0x41);
            for &needle in &[0x00u8, 0x0a, 0x22, 0x5c, 0x7f, 0x80, 0xff] {
                assert_eq!(find_byte_simd(slice, needle), None);
                assert_eq!(find_byte_swar(slice, needle), None);
                for pos in 0..len {
                    slice[pos] = needle;
                    assert_eq!(find_byte_simd(slice, needle), Some(pos));
                    assert_eq!(find_byte_swar(slice, needle), Some(pos));
                    #[cfg(target_arch = "x86_64")]
                    assert_eq!(unsafe { x86::find_byte_sse2(slice, needle) }, Some(pos));
                    slice[pos] = 0x41;
                }
            }
            // find_byte2
            assert_eq!(find_byte2_simd(slice, b'\n', b'\r'), None);
            for pos in 0..len {
                slice[pos] = if pos & 1 == 0 { b'\n' } else { b'\r' };
                assert_eq!(find_byte2_simd(slice, b'\n', b'\r'), Some(pos));
                assert_eq!(find_byte2_swar(slice, b'\n', b'\r'), Some(pos));
                slice[pos] = 0x41;
            }
        }
    }
}

#[test]
fn find_u16_exhaustive_alignments_and_edges() {
    assert_eq!(find_u16_simd(&[], 0x0041), None);
    assert_eq!(find_u16_swar(&[], 0x0041), None);
    assert_eq!(find_u16_le_bytes_simd(&[], 0x0041), None);
    assert_eq!(find_u16_line_term_le_bytes_simd(&[]), None);

    let needles: &[u16] = &[
        0x0000, 0x000a, 0x000d, 0x007f, 0x0080, 0x00ff, 0x0100, 0x2028, 0x7fff, 0x8000, 0xffff,
    ];
    let mut backing = [0x1234u16; 192];
    for align in 0..32 {
        for len in [0, 1, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 49] {
            let slice = &mut backing[align..align + len];
            slice.fill(0x1234);
            for &needle in needles {
                assert_eq!(find_u16_simd(slice, needle), None);
                assert_eq!(find_u16_swar(slice, needle), None);
                for pos in 0..len {
                    slice[pos] = needle;
                    assert_eq!(
                        find_u16_simd(slice, needle),
                        Some(pos),
                        "align={align} len={len} pos={pos} needle=0x{needle:04x}"
                    );
                    assert_eq!(
                        find_u16_swar(slice, needle),
                        Some(pos),
                        "swar align={align} len={len} pos={pos} needle=0x{needle:04x}"
                    );
                    #[cfg(target_arch = "x86_64")]
                    if len >= 8 {
                        assert_eq!(
                            unsafe {
                                x86::find_u16_ptr_sse2(slice.as_ptr() as *const u8, len, needle)
                            },
                            Some(pos)
                        );
                    }
                    slice[pos] = 0x1234;
                }
            }
        }
    }

    // Test unaligned (odd byte offset) UTF-16LE bytes and line terminators
    let mut raw = [0u8; 200];
    for byte_align in [0usize, 1, 3, 7, 15, 16, 31] {
        for units in [0, 1, 4, 7, 8, 9, 15, 16, 17, 33] {
            let slice = &mut raw[byte_align..byte_align + units * 2];
            for u in 0..units {
                slice[u * 2] = 0x41;
                slice[u * 2 + 1] = 0x00;
            }
            assert_eq!(find_u16_le_bytes_simd(slice, 0x2028), None);
            assert_eq!(find_u16_line_term_le_bytes_simd(slice), None);
            for pos in 0..units {
                for &lt in &[0x000Au16, 0x000D, 0x2028, 0x2029] {
                    let [lo, hi] = lt.to_le_bytes();
                    slice[pos * 2] = lo;
                    slice[pos * 2 + 1] = hi;
                    assert_eq!(find_u16_le_bytes_simd(slice, lt), Some(pos));
                    assert_eq!(find_u16_line_term_le_bytes_simd(slice), Some(pos));
                    slice[pos * 2] = 0x41;
                    slice[pos * 2 + 1] = 0x00;
                }
            }
        }
    }
}

#[test]
fn equal_u8_u16_le_simd_exhaustive_alignments_and_edges() {
    assert!(equal_u8_u16_le_simd(&[], &[]));
    assert!(!equal_u8_u16_le_simd(b"a", b"a"));
    let mut one_buf = [0u8; 160];
    let mut two_buf = [0u8; 320];
    for align1 in [0usize, 1, 7, 15] {
        for align2 in [0usize, 1, 2, 15] {
            for len in [0usize, 1, 7, 8, 15, 16, 17, 31, 32, 33, 65] {
                let one = &mut one_buf[align1..align1 + len];
                let two = &mut two_buf[align2..align2 + len * 2];
                for i in 0..len {
                    let b = ((i * 37 + 13) & 0xFF) as u8;
                    one[i] = b;
                    two[i * 2] = b;
                    two[i * 2 + 1] = 0;
                }
                assert!(equal_u8_u16_le_simd(one, two), "eq len={len}");
                for pos in [0, len / 2, len.saturating_sub(1)] {
                    if pos < len {
                        two[pos * 2] ^= 1;
                        assert!(
                            !equal_u8_u16_le_simd(one, two),
                            "lo diff len={len} pos={pos}"
                        );
                        two[pos * 2] ^= 1;
                        two[pos * 2 + 1] = 1; // high byte non-zero (> 0xFF)
                        assert!(
                            !equal_u8_u16_le_simd(one, two),
                            "hi diff len={len} pos={pos}"
                        );
                        two[pos * 2 + 1] = 0;
                    }
                }
            }
        }
    }
}

fn ref_to_int32(n: f64) -> i32 {
    if !n.is_finite() || n == 0.0 {
        return 0;
    }
    let m = n.trunc().rem_euclid(4_294_967_296.0);
    (m as u32) as i32
}

#[test]
fn to_int32_exhaustive_edges_and_jscvt_parity() {
    let _ = has_hw_jscvt();
    let cases: &[f64] = &[
        0.0,
        -0.0,
        1.0,
        -1.0,
        0.1,
        -0.1,
        0.999999999999,
        -0.999999999999,
        f64::MIN_POSITIVE,
        -f64::MIN_POSITIVE,
        f64::from_bits(1),
        -f64::from_bits(1),
        42.75,
        -42.75,
        268_435_455.0,
        -268_435_456.0,
        268_435_456.0,
        -268_435_457.0,
        2_147_483_647.0,
        -2_147_483_648.0,
        2_147_483_648.0,
        -2_147_483_649.0,
        4_294_967_295.0,
        -4_294_967_295.0,
        4_294_967_296.0,
        -4_294_967_296.0,
        4_294_967_338.9,
        -4_294_967_338.9,
        4_503_599_627_370_495.0,
        -4_503_599_627_370_495.0,
        9_007_199_254_740_991.0,
        -9_007_199_254_740_991.0,
        9_007_199_254_740_992.0,
        -9_007_199_254_740_992.0,
        9_223_372_036_854_774_784.0,
        -9_223_372_036_854_774_784.0, // max f64 < 2^63
        9_223_372_036_854_775_808.0,
        -9_223_372_036_854_775_808.0, // +/- 2^63
        18_446_744_073_709_551_616.0,
        -18_446_744_073_709_551_616.0, // +/- 2^64
        1e20,
        -1e20,
        1.2345678901234567e21,
        -1.2345678901234567e21,
        // 2^83 + 2^31 (still has bit 31!), 2^84 (LSB == 2^32 -> 0)
        9_671_406_556_917_033_397_649_408.0 + 2_147_483_648.0,
        19_342_813_113_834_066_795_298_816.0,
        -19_342_813_113_834_066_795_298_816.0,
        1e30,
        -1e30,
        f64::MAX,
        f64::MIN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
    ];
    for &n in cases {
        let expected = ref_to_int32(n);
        assert_eq!(to_int32(n), expected, "to_int32({n:?})");
        #[cfg(target_arch = "aarch64")]
        if has_hw_jscvt() {
            assert_eq!(unsafe { to_int32_fjcvtzs(n) }, expected, "fjcvtzs({n:?})");
        }
    }
}
