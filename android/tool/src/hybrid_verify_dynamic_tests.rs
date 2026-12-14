//! W1 seeded verification tests for dynamic-colour P9 DEX/symbol isolation and fail-closed
//! DEX table validation (`LLP 1095`, `LLP 1115.001`, `P9`, `P13`).

use super::{build_zip, minimal_dex, MockTools};
use crate::hybrid_verify::{verify_hybrid_with, HybridExpectation, HybridVerifyOptions};
use crate::tests::elf;
use crate::PAGE;

#[test]
fn seeded_hybrid_verify_enforces_dynamic_colour_p9_isolation_and_strict_exports() {
    let so = elf(PAGE);
    let plain_dex = minimal_dex("Lexact/android/ExactActivity;");
    let dyn_dex = minimal_dex("Lexact/android/DynamicPaletteNative;");
    let exp = HybridExpectation {
        package: "com.exact.dyn".into(),
        world: None,
        min_sdk: 29,
        allow_cleartext: false,
    };
    let make_apk = |dexes: &[(&str, &[u8])]| {
        let mut entries: Vec<(&str, &[u8], u16)> = vec![
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"res", 0),
            ("assets/app.plan", super::minimal_plan_bytes(), 0),
            ("lib/arm64-v8a/libexact_android.so", &so, 0),
        ];
        for (name, bytes) in dexes {
            entries.push((*name, *bytes, 0));
        }
        build_zip(&entries, true)
    };
    let opts_plain = HybridVerifyOptions::default();
    let opts_dyn = HybridVerifyOptions {
        expect_dynamic_colours: true,
        ..Default::default()
    };
    let tools_plain = MockTools::plain("com.exact.dyn", false);
    let mut tools_dyn = MockTools::plain("com.exact.dyn", false);
    tools_dyn.android_symbols =
        "0000000000001000 T Java_exact_android_DynamicPaletteNative_setDynamicPalette\n".into();

    // Positive: dynamic-colour APK passes even without --unstripped-android (checks packaged .dynsym).
    verify_hybrid_with(
        &make_apk(&[("classes.dex", &dyn_dex)]),
        &opts_dyn,
        &exp,
        &tools_dyn,
    )
    .expect("dynamic-colour APK with class and exported dynamic symbol must pass");

    // Seed 1: non-dynamic APK leaking DynamicPaletteNative in DEX refused (P9).
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &dyn_dex)]),
        &opts_plain,
        &exp,
        &tools_plain,
    )
    .unwrap_err();
    assert!(err.contains("DynamicPaletteNative"), "{err}");

    // Seed 2: non-dynamic APK leaking packaged .dynsym entry refused even without --unstripped-android (P9).
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &plain_dex)]),
        &opts_plain,
        &exp,
        &tools_dyn,
    )
    .unwrap_err();
    assert!(err.contains("setDynamicPalette"), "{err}");

    // Seed 3: dynamic APK missing DynamicPaletteNative in DEX refused (P13).
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &plain_dex)]),
        &opts_dyn,
        &exp,
        &tools_dyn,
    )
    .unwrap_err();
    assert!(
        err.contains("missing exact.android.DynamicPaletteNative"),
        "{err}"
    );

    // Seed 4: dynamic APK missing packaged exported symbol refused even without --unstripped-android (P13).
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &dyn_dex)]),
        &opts_dyn,
        &exp,
        &tools_plain,
    )
    .unwrap_err();
    assert!(err.contains("missing exported"), "{err}");

    // Seed 5: local (non-exported) `t` symbol refused when dynamic colours are expected (P13).
    let mut tools_local = MockTools::plain("com.exact.dyn", false);
    tools_local.android_symbols =
        "0000000000001000 t Java_exact_android_DynamicPaletteNative_setDynamicPalette\n".into();
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &dyn_dex)]),
        &opts_dyn,
        &exp,
        &tools_local,
    )
    .unwrap_err();
    assert!(err.contains("missing exported"), "{err}");

    // Seed 6: suffixed symbol containing expected name refused as exact-match miss (P13).
    let mut tools_suffixed = MockTools::plain("com.exact.dyn", false);
    tools_suffixed.android_symbols =
        "0000000000001000 T Java_exact_android_DynamicPaletteNative_setDynamicPalette_extra\n"
            .into();
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &dyn_dex)]),
        &opts_dyn,
        &exp,
        &tools_suffixed,
    )
    .unwrap_err();
    assert!(err.contains("missing exported"), "{err}");

    // Seed 7: unstripped library has symbol while packaged .so stripped/hid it -> refused (P13).
    let mut tools_mismatch = MockTools::plain("com.exact.dyn", false);
    tools_mismatch.android_symbols = tools_dyn.android_symbols.clone();
    tools_mismatch.android_dynamic_symbols =
        Some("0000000000001000 T Java_exact_android_Native_sessionCreate\n".into());
    let mut opts_dyn_unstripped = opts_dyn.clone();
    opts_dyn_unstripped.unstripped_android = Some(std::path::PathBuf::from("unstripped.so"));
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &dyn_dex)]),
        &opts_dyn_unstripped,
        &exp,
        &tools_mismatch,
    )
    .unwrap_err();
    assert!(err.contains("missing exported"), "{err}");

    // Seed 8: empty packaged .dynsym rejected even on non-dynamic APKs (P13).
    let mut tools_empty = MockTools::plain("com.exact.dyn", false);
    tools_empty.android_dynamic_symbols = Some(String::new());
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &plain_dex)]),
        &opts_plain,
        &exp,
        &tools_empty,
    )
    .unwrap_err();
    assert!(err.contains("zero parseable symbols"), "{err}");

    // Seed 9: non-dynamic APK leaking ExactDynamicPalette helper class (e.g. D8 packaging) refused (P9).
    let helper_dex = minimal_dex("Lexact/android/ExactDynamicPalette;");
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &helper_dex)]),
        &opts_plain,
        &exp,
        &tools_plain,
    )
    .unwrap_err();
    assert!(err.contains("ExactDynamicPalette"), "{err}");
}

#[test]
fn seeded_hybrid_verify_refuses_malformed_dex_tables_and_secondary_dex() {
    let so = elf(PAGE);
    let plain_dex = minimal_dex("Lexact/android/ExactActivity;");
    let exp = HybridExpectation {
        package: "com.exact.dyn".into(),
        world: None,
        min_sdk: 29,
        allow_cleartext: false,
    };
    let opts = HybridVerifyOptions::default();
    let tools = MockTools::plain("com.exact.dyn", false);
    let make_apk = |dexes: &[(&str, &[u8])]| {
        let mut entries: Vec<(&str, &[u8], u16)> = vec![
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"res", 0),
            ("assets/app.plan", super::minimal_plan_bytes(), 0),
            ("lib/arm64-v8a/libexact_android.so", &so, 0),
        ];
        for (name, bytes) in dexes {
            entries.push((*name, *bytes, 0));
        }
        build_zip(&entries, true)
    };

    // Seed 1: bad magic / short header.
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", b"not-a-dex")]),
        &opts,
        &exp,
        &tools,
    )
    .unwrap_err();
    assert!(err.contains("malformed DEX"), "{err}");

    // Seed 2: 112-byte valid magic header whose class_defs table extends past EOF.
    let mut bad_extent = plain_dex.clone();
    bad_extent[0x60..0x64].copy_from_slice(&999u32.to_le_bytes());
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &bad_extent)]),
        &opts,
        &exp,
        &tools,
    )
    .unwrap_err();
    assert!(err.contains("class_defs table"), "{err}");

    // Seed 3: out-of-range descriptor_idx in type_ids table.
    let mut bad_desc = plain_dex.clone();
    bad_desc[0x74..0x78].copy_from_slice(&42u32.to_le_bytes());
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &bad_desc)]),
        &opts,
        &exp,
        &tools,
    )
    .unwrap_err();
    assert!(err.contains("descriptor_idx"), "{err}");

    // Seed 4: valid primary classes.dex paired with corrupt secondary classes2.dex.
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &plain_dex), ("classes2.dex", &bad_desc)]),
        &opts,
        &exp,
        &tools,
    )
    .unwrap_err();
    assert!(err.contains("malformed DEX"), "{err}");

    // Seed 5: zero declared file_size rejected.
    let mut zero_size = plain_dex.clone();
    zero_size[0x20..0x24].copy_from_slice(&0u32.to_le_bytes());
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &zero_size)]),
        &opts,
        &exp,
        &tools,
    )
    .unwrap_err();
    assert!(err.contains("file_size"), "{err}");

    // Seed 6: declared file_size != actual entry length (undeclared trailing bytes) rejected.
    let mut short_extent = plain_dex.clone();
    short_extent[0x20..0x24].copy_from_slice(&0x90u32.to_le_bytes());
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &short_extent)]),
        &opts,
        &exp,
        &tools,
    )
    .unwrap_err();
    assert!(err.contains("file_size"), "{err}");

    // Seed 7: invalid header_size != 0x70 rejected.
    let mut bad_hdr = plain_dex.clone();
    bad_hdr[0x24..0x28].copy_from_slice(&0x60u32.to_le_bytes());
    let err = verify_hybrid_with(&make_apk(&[("classes.dex", &bad_hdr)]), &opts, &exp, &tools)
        .unwrap_err();
    assert!(err.contains("header_size"), "{err}");

    // Seed 8: header-pointing string_data_off = 0 rejected instead of reading DEX magic.
    let mut hdr_str = plain_dex.clone();
    hdr_str[0x70..0x74].copy_from_slice(&0u32.to_le_bytes());
    let err = verify_hybrid_with(&make_apk(&[("classes.dex", &hdr_str)]), &opts, &exp, &tools)
        .unwrap_err();
    assert!(err.contains("string_data_off"), "{err}");

    // Seed 9: ULEB128 utf16_size mismatch against NUL-terminated MUTF-8 payload rejected.
    let mut bad_utf16 = plain_dex.clone();
    bad_utf16[0xa0] = 3; // descriptor is 29 bytes, not 3
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &bad_utf16)]),
        &opts,
        &exp,
        &tools,
    )
    .unwrap_err();
    assert!(err.contains("utf16_size"), "{err}");

    // Seed 10: game::defines propagates the malformed DEX cause rather than hiding it (P13).
    let err = crate::game::defines(&hdr_str, "exact.android.ExactActivity").unwrap_err();
    assert!(
        err.contains("string_data_off"),
        "defines must preserve malformed DEX cause, got: {err}"
    );

    // Seed 11: unsupported DEX version (e.g. 099) fails closed.
    let mut bad_ver = plain_dex.clone();
    bad_ver[4..7].copy_from_slice(b"099");
    let err = verify_hybrid_with(&make_apk(&[("classes.dex", &bad_ver)]), &opts, &exp, &tools)
        .unwrap_err();
    assert!(err.contains("unsupported version"), "{err}");

    // Seed 12: overlong 2-byte MUTF-8 (0xC0 0x81) and overlong 3-byte MUTF-8 (0xE0 0x80 0x80) fail closed.
    let mut overlong2 = plain_dex.clone();
    // Descriptor starts at 0xa1 (`Lexact/android/ExactActivity;`, 29 bytes); shorten utf16_size by 1
    // and replace first two bytes with overlong 2-byte sequence `0xC0 0x81`.
    overlong2[0xa0] = 28;
    overlong2[0xa1] = 0xC0;
    overlong2[0xa2] = 0x81;
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &overlong2)]),
        &opts,
        &exp,
        &tools,
    )
    .unwrap_err();
    assert!(err.contains("overlong 2-byte"), "{err}");

    let mut overlong3 = plain_dex.clone();
    overlong3[0xa0] = 27;
    overlong3[0xa1] = 0xE0;
    overlong3[0xa2] = 0x80;
    overlong3[0xa3] = 0x80;
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &overlong3)]),
        &opts,
        &exp,
        &tools,
    )
    .unwrap_err();
    assert!(err.contains("overlong 3-byte"), "{err}");

    // Seed 13: single-section DEX 041 with 0x78 container header succeeds when container_size/header_offset match.
    let mut dex041 = vec![0u8; 0x78];
    dex041[..8].copy_from_slice(b"dex\n041\0");
    dex041[0x24..0x28].copy_from_slice(&0x78u32.to_le_bytes());
    dex041[0x28..0x2c].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    // Shift all tables + string payload from 0x70 to 0x78 (+8 bytes).
    dex041.extend_from_slice(&plain_dex[0x70..]);
    let len041 = dex041.len() as u32;
    dex041[0x20..0x24].copy_from_slice(&len041.to_le_bytes());
    dex041[0x38..0x3c].copy_from_slice(&plain_dex[0x38..0x3c]);
    dex041[0x3c..0x40].copy_from_slice(&(0x78u32).to_le_bytes()); // string_ids_off
    dex041[0x40..0x44].copy_from_slice(&plain_dex[0x40..0x44]);
    dex041[0x44..0x48].copy_from_slice(&(0x7cu32).to_le_bytes()); // type_ids_off
    dex041[0x60..0x64].copy_from_slice(&plain_dex[0x60..0x64]);
    dex041[0x64..0x68].copy_from_slice(&(0x80u32).to_le_bytes()); // class_defs_off
    dex041[0x70..0x74].copy_from_slice(&len041.to_le_bytes()); // container_size
    dex041[0x74..0x78].copy_from_slice(&0u32.to_le_bytes()); // header_offset
    dex041[0x78..0x7c].copy_from_slice(&(0xa8u32).to_le_bytes()); // string_data_off (+8)
    assert!(crate::game::defines(&dex041, "exact.android.ExactActivity").is_ok());

    // Seed 14: DEX 041 rejects header_size 0x70, non-zero header_offset, and mismatched container_size.
    let mut dex041_bad_hdr = plain_dex.clone();
    dex041_bad_hdr[4..7].copy_from_slice(b"041");
    assert!(
        crate::game::defines(&dex041_bad_hdr, "exact.android.ExactActivity")
            .unwrap_err()
            .contains("header_size")
    );
    let mut dex041_bad_off = dex041.clone();
    dex041_bad_off[0x74..0x78].copy_from_slice(&0x10u32.to_le_bytes());
    assert!(
        crate::game::defines(&dex041_bad_off, "exact.android.ExactActivity")
            .unwrap_err()
            .contains("DEX 041 container")
    );
    let mut dex041_bad_csize = dex041.clone();
    dex041_bad_csize[0x70..0x74].copy_from_slice(&(len041 + 8).to_le_bytes());
    assert!(
        crate::game::defines(&dex041_bad_csize, "exact.android.ExactActivity")
            .unwrap_err()
            .contains("DEX 041 container")
    );

    // Seed 15: non-canonical overlong ULEB128 string length (0x9D 0x00 for 29) fails closed.
    let mut overlong_uleb = plain_dex.clone();
    overlong_uleb.insert(0xa1, 0x00);
    overlong_uleb[0xa0] = 0x80 | 29;
    let uleb_len = overlong_uleb.len() as u32;
    overlong_uleb[0x20..0x24].copy_from_slice(&uleb_len.to_le_bytes());
    assert!(
        crate::game::defines(&overlong_uleb, "exact.android.ExactActivity")
            .unwrap_err()
            .contains("overlong ULEB128")
    );

    // Seed 16: non-empty nm output with zero parseable defined symbols (including 4-token
    // noise, non-hex 3-token warnings, addressless 2-token definitions/undefineds, or
    // non-alphabetic single-char fields) fails closed (P13).
    let mut garbage_nm_tools = MockTools::plain("com.exact.dyn", false);
    garbage_nm_tools.android_symbols =
        "llvm-nm: warning: unrecognized flag\nno symbols here\n00001000 ? foo extra\nwarning: 1 foo\nwarning: T Java_exact_android_DynamicPaletteNative_setDynamicPalette\nT Java_exact_android_DynamicPaletteNative_setDynamicPalette\nU anything\n00001000 U anything\n"
            .into();
    let err = verify_hybrid_with(
        &make_apk(&[("classes.dex", &plain_dex)]),
        &opts,
        &exp,
        &garbage_nm_tools,
    )
    .unwrap_err();
    assert!(err.contains("zero parseable symbols"), "{err}");
}
