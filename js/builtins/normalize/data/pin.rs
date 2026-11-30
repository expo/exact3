/// The SHA-256 of `normalization.txt` as `extract.py` writes it from the
/// pinned Unicode 18.0.0 inputs. The build refuses any other table.
pub const NORMALIZATION_SHA256: &str =
    "dca3434f5619c8b3556e1632d1046dbb77816b400b7773b2658fb6401ab0a97a";

pub fn verify_normalization(bytes: &[u8]) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let digest: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if digest == NORMALIZATION_SHA256 {
        Ok(())
    } else {
        Err(format!(
            "data/normalization.txt has SHA-256 {digest}, not the pinned \
             {NORMALIZATION_SHA256}; regenerate it with data/extract.py from \
             the pinned Unicode inputs"
        ))
    }
}

/// The SHA-256 of `NormalizationTest.txt` of Unicode 18.0.0, which the
/// conformance check reads from the pinned data directory.
#[allow(dead_code)]
pub const NORMALIZATION_TEST_SHA256: &str =
    "25a50d816764b04abfb4a646d3eb2b2a803284c3873d9a06757b94fe4513dde3";
