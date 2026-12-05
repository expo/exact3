//! URL canonicalization, fragments, and query lookup delegated to `exact-location` (LLP 1209 D1).
//!
//! @ref LLP 1038 §3 — Location and the searchParam read; D1, D3, D8; LLP 1153 D5.

use crate::Entry;
use alloc::string::String;

pub use exact_location::url::canonical;
pub use exact_location::{
    decode_url as decode, encode_uri_component, fragment_id, fragment_of, location_of,
    protocol_location_of,
};

/// URLSearchParams.get: first occurrence, form decoding (`+` is a space),
/// replacement characters for invalid UTF-8, and `""` when absent.
pub fn search_param(entry: &Entry, name: &str) -> String {
    exact_location::search_param_url(&entry.url, name)
}

#[cfg(test)]
mod protocol_tests {
    use super::*;

    #[test]
    fn declared_protocol_template_preserves_the_whole_url() {
        let href = "exactreprox05://auth/x?request=1#frag";
        let expected = "/open?u=exactreprox05%3A%2F%2Fauth%2Fx%3Frequest%3D1%23frag";
        assert_eq!(
            protocol_location_of(href, "exactreprox05", "/open?u=%s"),
            Some(expected.into())
        );
        assert_eq!(
            protocol_location_of(href, "EXACTREPROX05", "/open?u=%s"),
            Some(expected.into())
        );
        assert_eq!(protocol_location_of(href, "other", "/open?u=%s"), None);
        assert_eq!(protocol_location_of(href, "exactreprox05", "/open"), None);

        let long = format!("exactreprox05://auth/x?request={}#frag", "x".repeat(16_384));
        let location = protocol_location_of(&long, "exactreprox05", "/open?u=%s").unwrap();
        let entry = Entry {
            id: 1,
            name: "open".into(),
            url: location,
            tab: "home".into(),
            params: Default::default(),
            fragment: String::new(),
        };
        assert_eq!(search_param(&entry, "u"), long);
    }
}
