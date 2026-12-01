//! An id made by digest from named parts, as an origin collection's id is made from its
//! app's id and its name. An origin catalog knows a shape by one made from its declaration.

use crate::Invalid;
use sha2::{Digest, Sha256};

/// The first four bytes, big-endian, of SHA-256 over `parts`, each prefixed by its length
/// in four big-endian bytes: [`crate::origin::collection_id`] is this over the app's id and
/// the collection's name. A part longer than `u32::MAX` bytes is refused.
pub fn digest_id<'a>(parts: impl IntoIterator<Item = &'a str>) -> Result<u32, Invalid> {
    let mut hash = Sha256::new();
    for part in parts {
        let length = u32::try_from(part.len()).map_err(|_| Invalid::Length)?;
        hash.update(length.to_be_bytes());
        hash.update(part.as_bytes());
    }
    Ok(u32::from_be_bytes(hash.finalize()[..4].try_into().unwrap()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two parts digest as a collection's id does, and moving a byte between parts moves
    /// the id.
    #[test]
    fn parts_digest_as_a_collection_id() {
        let id = crate::origin::collection_id("dev.exact.notes", "notes");
        assert_eq!(digest_id(["dev.exact.notes", "notes"]), id);
        assert_ne!(digest_id(["dev.exact.note", "snotes"]), id);
    }
}
