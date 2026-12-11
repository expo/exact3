//! Opt-in `Intl.Collator` / `localeCompare` catalogue reading `icu-collator.postcard`
//! through `exact-js-intl-catalogue`'s `PostcardBlobProvider` (LLP 1198 D4; P9 pay-for-what-you-use).
//!
//! Separated from `exact-js-intl-catalogue` so apps that do not reach `Intl.Collator` or
//! `localeCompare` pay 0 B for UCA collation code and weights.
#![forbid(unsafe_code)]

use exact_js_intl_catalogue::{PostcardBlobProvider, MAX_FORMATTER_CACHE_ENTRIES};
use icu_collator::options::{CollatorOptions as IcuOptions, Strength};
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorPreferences};
use icu_locale_core::Locale;
use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use writeable::Writeable;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CollatorSensitivity {
    Base,
    Accent,
    Case,
    Variant,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CollatorOptions {
    pub sensitivity: CollatorSensitivity,
    pub numeric: bool,
}

impl Default for CollatorOptions {
    fn default() -> Self {
        Self {
            sensitivity: CollatorSensitivity::Variant,
            numeric: false,
        }
    }
}

/// Cached `Intl.Collator` catalogue backed by `icu-collator.postcard`.
pub struct CollatorCatalogue {
    provider: PostcardBlobProvider,
    cache: HashMap<(String, CollatorOptions), Collator>,
    order: VecDeque<(String, CollatorOptions)>,
    formatter_builds: u64,
}

impl CollatorCatalogue {
    pub fn from_postcard(bytes: &[u8]) -> Result<Self, String> {
        let provider = PostcardBlobProvider::from_bytes(bytes)?;
        Ok(Self {
            provider,
            cache: HashMap::new(),
            order: VecDeque::new(),
            formatter_builds: 0,
        })
    }

    /// Counted W10 metric: total `Collator` constructions performed on cache misses.
    pub fn formatter_builds(&self) -> u64 {
        self.formatter_builds
    }

    /// Current number of cached collators (strictly bounded by [`MAX_FORMATTER_CACHE_ENTRIES`]).
    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    pub fn compare(
        &mut self,
        locale_tag: &str,
        options: &CollatorOptions,
        a: &str,
        b: &str,
    ) -> Result<Ordering, String> {
        let mut locale: Locale = locale_tag
            .parse()
            .map_err(|e| format!("invalid BCP 47 locale `{locale_tag}`: {e}"))?;
        // Canonicalize cache key: drop private-use (`-x-...`), transformed, and other
        // non-collation extensions so distinct `-x-*` tags collapse to one entry.
        locale.extensions.private.clear();
        locale.extensions.transform.clear();
        locale.extensions.other.clear();
        let canonical = locale.write_to_string().into_owned();
        let key = (canonical, options.clone());
        if !self.cache.contains_key(&key) {
            let mut prefs = CollatorPreferences::from(&locale);
            if options.numeric {
                prefs.numeric_ordering = Some(CollationNumericOrdering::True);
            }
            let mut opts = IcuOptions::default();
            opts.strength = Some(match options.sensitivity {
                CollatorSensitivity::Base => Strength::Primary,
                CollatorSensitivity::Accent => Strength::Secondary,
                CollatorSensitivity::Case => Strength::Tertiary,
                CollatorSensitivity::Variant => Strength::Quaternary,
            });
            let coll = Collator::try_new_with_buffer_provider(&self.provider, prefs, opts)
                .map_err(|e| format!("Collator({locale_tag}): {e}"))?;
            while self.cache.len() >= MAX_FORMATTER_CACHE_ENTRIES {
                if let Some(evicted) = self.order.pop_front() {
                    self.cache.remove(&evicted);
                } else {
                    break;
                }
            }
            self.order.push_back(key.clone());
            self.cache.insert(key.clone(), coll);
            self.formatter_builds += 1;
        }
        let coll = self.cache.get(&key).expect("just inserted");
        Ok(coll.as_borrowed().compare(a, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_invalid_collator_blob_is_refused() {
        assert!(CollatorCatalogue::from_postcard(b"NOT_ICU").is_err());
    }
}
