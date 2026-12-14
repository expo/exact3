//! Exhaustive selection of generated `Scene.h` / `Scene.swift` header pairs across
//! feature catalogues (`LLP 1236.000` D3).

/// Select the generated C and Swift scene header pair for the build's active catalogue.
pub fn scene_headers(
    scene_admission: bool,
    vectors: bool,
    native_hints: bool,
    typography: bool,
    images: bool,
    tier2_text: bool,
) -> (&'static str, &'static str) {
    let index = if scene_admission {
        3
    } else if native_hints {
        2
    } else if typography {
        1
    } else {
        0
    };
    if vectors && !images {
        return if tier2_text {
            exact_scene::TIER2_VECTORS_HEADERS[index]
        } else {
            exact_scene::VECTORS_HEADERS[index]
        };
    }
    if tier2_text {
        return if vectors {
            exact_scene_images::TIER2_VECTORS_HEADERS[index]
        } else if images {
            exact_scene_images::TIER2_IMAGES_HEADERS[index]
        } else {
            exact_scene::TIER2_HEADERS[index]
        };
    }
    if scene_admission {
        if vectors {
            exact_scene_images::VECTORS_ADMISSION_HEADERS
        } else {
            exact_scene::ADMISSION_HEADERS[usize::from(images)]
        }
    } else if vectors && native_hints {
        (
            exact_scene_images::VECTORS_NATIVE_C_HEADER,
            exact_scene_images::VECTORS_NATIVE_SWIFT,
        )
    } else if vectors && typography {
        (
            exact_scene_images::VECTORS_TYPOGRAPHY_C_HEADER,
            exact_scene_images::VECTORS_TYPOGRAPHY_SWIFT,
        )
    } else if vectors {
        (
            exact_scene_images::VECTORS_C_HEADER,
            exact_scene_images::VECTORS_SWIFT,
        )
    } else if native_hints && images {
        (
            exact_scene::NATIVE_IMAGES_C_HEADER,
            exact_scene::NATIVE_IMAGES_SWIFT,
        )
    } else if native_hints {
        (exact_scene::NATIVE_C_HEADER, exact_scene::NATIVE_SWIFT)
    } else if typography && images {
        (
            exact_scene_images::TYPOGRAPHY_C_HEADER,
            exact_scene_images::TYPOGRAPHY_SWIFT,
        )
    } else if typography {
        (
            exact_scene::TYPOGRAPHY_C_HEADER,
            exact_scene::TYPOGRAPHY_SWIFT,
        )
    } else if images {
        (exact_scene_images::C_HEADER, exact_scene_images::SWIFT)
    } else {
        (exact_scene::C_HEADER, exact_scene::SWIFT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_bridge_compiles_for_vectors_with_and_without_image_records() {
        let dir = tempfile::tempdir().unwrap();
        for images in [false, true] {
            let (h, _) = scene_headers(false, true, true, true, images, false);
            std::fs::write(dir.path().join("Scene.h"), h).unwrap();
            let source = dir.path().join("bridge.c");
            std::fs::write(
                &source,
                "#include \"Session.h\"\n#ifdef IMAGES\nvoid check(void) { (void)&exact_images_sizes; }\n#endif\n",
            )
            .unwrap();
            let mut cc = std::process::Command::new("cc");
            cc.args(["-fsyntax-only", "-DVECTORS", "-I../include", "-I"])
                .arg(dir.path());
            if images {
                cc.arg("-DIMAGES");
            }
            let out = cc.arg(&source).output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    #[test]
    fn vector_headers_use_the_publishers_kind_ids_with_and_without_images() {
        for tier2 in [false, true] {
            for (admission, native, typography) in [
                (false, false, false),
                (false, false, true),
                (false, true, true),
                (true, true, true),
            ] {
                for images in [false, true] {
                    let (_, swift) =
                        scene_headers(admission, true, native, typography, images, tier2);
                    macro_rules! kind {
                        ($name:ident) => {
                            if images {
                                exact_scene_images::Kind::$name as u32
                            } else {
                                exact_scene::Kind::$name as u32
                            }
                        };
                    }
                    for (name, value) in [
                        ("svg", kind!(Svg)),
                        ("progress", kind!(Progress)),
                        ("nativeview", kind!(NativeView)),
                    ] {
                        let expected = format!("case `{name}` = {value}");
                        assert!(
                            swift.lines().any(|line| line == expected),
                            "missing {expected} for images={images}, tier2={tier2}, native={native}, admission={admission}, typography={typography}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn tier2_headers_cover_all_32_combinations_across_vectors_and_images() {
        let mut count = 0;
        for vectors in [false, true] {
            for images in [false, true] {
                for scene_admission in [false, true] {
                    for native_hints in [false, true] {
                        for typography in [false, true] {
                            let (h, swift) = scene_headers(
                                scene_admission,
                                vectors,
                                native_hints,
                                typography,
                                images,
                                true,
                            );
                            assert!(
                                h.contains("ExactSceneGlyphLines"),
                                "missing ExactSceneGlyphLines for vectors={vectors} images={images} admission={scene_admission} native={native_hints} typo={typography}"
                            );
                            assert!(
                                swift.contains(".glyphlines") || swift.contains("case `glyphlines`"),
                                "missing glyphlines in Scene.swift for vectors={vectors} images={images} admission={scene_admission} native={native_hints} typo={typography}"
                            );
                            assert_eq!(
                                h.contains("ExactSceneImageSource"),
                                images,
                                "image record presence mismatch for vectors={vectors} images={images} admission={scene_admission} native={native_hints} typo={typography}"
                            );
                            assert_eq!(
                                h.contains("ExactSceneVector"),
                                vectors,
                                "vector record presence mismatch for vectors={vectors} images={images} admission={scene_admission} native={native_hints} typo={typography}"
                            );
                            count += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(count, 32);
    }
}
