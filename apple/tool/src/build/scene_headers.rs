//! Exhaustive selection of generated `Scene.h` / `Scene.swift` header pairs across
//! feature catalogues (`LLP 1236.000` D3).

/// Select the generated C and Swift scene header pair for the build's active catalogue.
///
/// Tier-2 inline text with SVG vectors is refused earlier by `apple/tool/src/build.rs`;
/// calling this with `tier2_text && vectors` panics to fail closed.
pub(super) fn scene_headers(
    scene_admission: bool,
    vectors: bool,
    native_hints: bool,
    typography: bool,
    images: bool,
    tier2_text: bool,
) -> (&'static str, &'static str) {
    if tier2_text {
        assert!(
            !vectors,
            "Tier-2 inline text with SVG vectors is unsupported; refuse before header selection"
        );
        let index = if scene_admission {
            3
        } else if native_hints {
            2
        } else if typography {
            1
        } else {
            0
        };
        return if images {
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

/// Reject unsupported `tier2_text && vectors` combinations explicitly before core-product
/// archive or header selection (`LLP 1236.000` D3).
pub(super) fn check_tier2_vectors(tier2_text: bool, vectors: bool) -> crate::Result<()> {
    if tier2_text && vectors {
        return Err(
            "Tier-2 inline text with SVG vectors is not yet supported in core_product; separate vector graphics from Tier-2 text or remove Tier-2 text styles".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier2_headers_cover_all_non_vector_combinations_with_and_without_images() {
        let mut count = 0;
        for images in [false, true] {
            for scene_admission in [false, true] {
                for native_hints in [false, true] {
                    for typography in [false, true] {
                        let (h, swift) = scene_headers(
                            scene_admission,
                            false,
                            native_hints,
                            typography,
                            images,
                            true,
                        );
                        assert!(
                            h.contains("ExactSceneGlyphLines"),
                            "missing ExactSceneGlyphLines for images={images} admission={scene_admission} native={native_hints} typo={typography}"
                        );
                        assert!(
                            swift.contains(".glyphlines") || swift.contains("case `glyphlines`"),
                            "missing glyphlines in Scene.swift for images={images} admission={scene_admission} native={native_hints} typo={typography}"
                        );
                        assert_eq!(
                            h.contains("ExactSceneImageSource"),
                            images,
                            "image record presence mismatch for images={images} admission={scene_admission} native={native_hints} typo={typography}"
                        );
                        count += 1;
                    }
                }
            }
        }
        assert_eq!(count, 16);
    }

    #[test]
    fn tier2_with_vectors_is_explicitly_refused() {
        assert!(check_tier2_vectors(false, false).is_ok());
        assert!(check_tier2_vectors(false, true).is_ok());
        assert!(check_tier2_vectors(true, false).is_ok());
        let err = check_tier2_vectors(true, true).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("Tier-2 inline text") && msg.contains("SVG vectors"),
            "unexpected refusal: {msg}"
        );
    }
}
