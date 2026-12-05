//! Build-time MF2 plural/select compilation, catalog auditing, and
//! pseudo-localization (`LLP 1060`, `LLP 1209.006` D2).
//!
//! All plural rules and match tables evaluate in Rust with zero JavaScript
//! before first pixel (`LLP 1206` Value 1a).

use crate::strings::{fill, placeholders, validate_message};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::{String, ToString},
    vec::Vec,
};

/// CLDR cardinal plural categories compiled at build time (`LLP 1060`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PluralCategory {
    /// Zero form (e.g., Arabic `n == 0`).
    Zero,
    /// Singular form (`one`).
    One,
    /// Dual form (e.g., Arabic `n == 2`).
    Two,
    /// Few form (e.g., Arabic `3..=10`, Slavic `2..=4`).
    Few,
    /// Many form (e.g., Arabic `11..=99`, Slavic `5..=9`).
    Many,
    /// Catch-all plural form (`other`).
    Other,
}

impl PluralCategory {
    /// Canonical lowercase CLDR category keyword.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Zero => "zero",
            Self::One => "one",
            Self::Two => "two",
            Self::Few => "few",
            Self::Many => "many",
            Self::Other => "other",
        }
    }

    /// Parse a lowercase CLDR category keyword.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "zero" => Some(Self::Zero),
            "one" => Some(Self::One),
            "two" => Some(Self::Two),
            "few" => Some(Self::Few),
            "many" => Some(Self::Many),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}

/// Deterministic CLDR cardinal integer plural category for `locale` and `count`
/// (zero runtime JS, `LLP 1209.006` D2).
pub fn plural_category(locale: &str, count: i64) -> PluralCategory {
    let lang = locale
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let n = count.unsigned_abs();
    match lang.as_str() {
        // Arabic: full 6-category CLDR cardinal rule.
        "ar" => match n {
            0 => PluralCategory::Zero,
            1 => PluralCategory::One,
            2 => PluralCategory::Two,
            _ => match n % 100 {
                3..=10 => PluralCategory::Few,
                11..=99 => PluralCategory::Many,
                _ => PluralCategory::Other,
            },
        },
        // Japanese, Chinese, Korean, Vietnamese, Thai, Indonesian: single category.
        "ja" | "zh" | "ko" | "vi" | "th" | "id" | "ms" => PluralCategory::Other,
        // French / Portuguese (Brazil): 0 and 1 are `one`.
        "fr" => {
            if n <= 1 {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }
        // Russian / Ukrainian: 1->one, 2..4->few, 0/5..9/11..14->many.
        "ru" | "uk" => {
            let mod10 = n % 10;
            let mod100 = n % 100;
            if mod10 == 1 && mod100 != 11 {
                PluralCategory::One
            } else if (2..=4).contains(&mod10) && !(12..=14).contains(&mod100) {
                PluralCategory::Few
            } else {
                PluralCategory::Many
            }
        }
        // English, German, Spanish, Italian, Dutch, Swedish, and default.
        _ => {
            if n == 1 {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }
    }
}

/// One selector match key in a compiled MF2 `.match` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchKey {
    /// Exact string or numeric literal (`"admin"`, `"0"`, `"1"`).
    Exact(String),
    /// CLDR plural category (`one`, `few`, `many`, `other`, etc.).
    Plural(PluralCategory),
    /// Required wildcard fallback (`*`).
    Wildcard,
}

/// One compiled variant arm in an MF2 `.match` message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledVariant {
    /// Selector match key or wildcard.
    pub key: MatchKey,
    /// Validated simple-message pattern emitted when this arm matches.
    pub pattern: String,
}

/// Build-time compiled MF2 message: either a simple message or a `.match`
/// plural/select table (`LLP 1060`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompiledMessage {
    /// Simple interpolation message without `.match` branching.
    Simple(String),
    /// Compiled `.match` plural or select table.
    Match {
        /// Selector variable name (without `$`).
        selector: String,
        /// Whether `.input {$selector :number}` enables CLDR plural matching.
        numeric_plural: bool,
        /// Ordered compiled variant arms including the required `*` fallback.
        variants: Vec<CompiledVariant>,
    },
}

/// Compile and validate an MF2 simple or `.match` (plural/select) message at
/// build time (`LLP 1060`).
///
/// Supported syntax:
/// - Simple messages accepted by [`validate_message`].
/// - Plural/select messages starting with optional `.input {$name :number}`
///   followed by `.match $name` and one or more `<key> {{<pattern>}}` arms,
///   ending with a required `* {{<fallback>}}` arm.
pub fn compile_message(text: &str) -> Result<CompiledMessage, String> {
    let trimmed = text.trim();
    if !trimmed.starts_with('.') {
        validate_message(text)?;
        return Ok(CompiledMessage::Simple(text.to_string()));
    }
    let mut lines = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .peekable();
    let mut numeric_selector: Option<String> = None;
    if let Some(first) = lines.peek().copied() {
        if let Some(rest) = first.strip_prefix(".input") {
            lines.next();
            let rest = rest.trim();
            let inner = rest
                .strip_prefix('{')
                .and_then(|s| s.strip_suffix('}'))
                .ok_or_else(|| "MF2 `.input` must wrap `{$name :number}` in braces".to_string())?
                .trim();
            let mut parts = inner.split_whitespace();
            let var = parts
                .next()
                .and_then(|v| v.strip_prefix('$'))
                .filter(|v| !v.is_empty())
                .ok_or_else(|| "MF2 `.input` requires a `$name` selector".to_string())?;
            let func = parts.next().unwrap_or("");
            if func != ":number" || parts.next().is_some() {
                return Err(format!(
                    "MF2 `.input` supports only `:number` for pre-pixel plurals, got `{inner}`"
                ));
            }
            numeric_selector = Some(var.to_string());
        }
    }
    let match_line = lines
        .next()
        .ok_or_else(|| "MF2 message with `.input` must be followed by `.match`".to_string())?;
    let selector_raw = match_line
        .strip_prefix(".match")
        .ok_or_else(|| format!("expected `.match`, found `{match_line}`"))?
        .trim();
    let selector = selector_raw
        .strip_prefix('$')
        .filter(|s| !s.is_empty() && !s.contains(char::is_whitespace))
        .ok_or_else(|| format!("MF2 `.match` requires one `$selector`, got `{selector_raw}`"))?
        .to_string();
    let numeric_plural = numeric_selector.as_deref() == Some(selector.as_str());
    if let Some(ref input_var) = numeric_selector {
        if input_var != &selector {
            return Err(format!(
                "MF2 `.input` variable `${input_var}` does not match `.match ${selector}`"
            ));
        }
    }

    let mut variants = Vec::new();
    let mut seen_keys = BTreeSet::new();
    let mut has_wildcard = false;
    for arm in lines {
        let open = arm.find("{{").ok_or_else(|| {
            format!("MF2 variant `{arm}` must quote its pattern with `{{{{...}}}}`")
        })?;
        let key_str = arm[..open].trim();
        let pattern_part = arm[open + 2..].trim_end();
        let pattern = pattern_part
            .strip_suffix("}}")
            .ok_or_else(|| format!("MF2 variant `{arm}` is missing closing `}}}}`"))?;
        if key_str.is_empty() || key_str.contains(char::is_whitespace) {
            return Err(format!("invalid MF2 variant key `{key_str}`"));
        }
        if !seen_keys.insert(key_str.to_string()) {
            return Err(format!("duplicate MF2 variant key `{key_str}`"));
        }
        validate_message(pattern)?;
        let key = if key_str == "*" {
            has_wildcard = true;
            MatchKey::Wildcard
        } else if numeric_plural {
            if let Some(cat) = PluralCategory::parse(key_str) {
                MatchKey::Plural(cat)
            } else if key_str.parse::<i64>().is_ok() {
                MatchKey::Exact(key_str.to_string())
            } else {
                return Err(format!(
                    "numeric `.match` key `{key_str}` must be a CLDR plural category, integer, or `*`"
                ));
            }
        } else {
            MatchKey::Exact(key_str.to_string())
        };
        variants.push(CompiledVariant {
            key,
            pattern: pattern.to_string(),
        });
    }
    if !has_wildcard {
        return Err("MF2 `.match` requires a `* {{...}}` wildcard fallback variant".into());
    }
    Ok(CompiledMessage::Match {
        selector,
        numeric_plural,
        variants,
    })
}

impl CompiledMessage {
    /// All distinct placeholder variable names referenced by this message
    /// (including `.match` selectors).
    pub fn referenced_placeholders(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        match self {
            Self::Simple(pat) => {
                for p in placeholders(pat) {
                    names.insert(p.to_string());
                }
            }
            Self::Match {
                selector, variants, ..
            } => {
                names.insert(selector.clone());
                for v in variants {
                    for p in placeholders(&v.pattern) {
                        names.insert(p.to_string());
                    }
                }
            }
        }
        names
    }

    /// Evaluate the compiled message deterministically for `locale` with zero
    /// JavaScript execution (`LLP 1209.006` D2).
    pub fn evaluate<'v>(
        &self,
        locale: &str,
        value: impl Fn(&str) -> Option<&'v str>,
        limit: usize,
    ) -> Option<String> {
        match self {
            Self::Simple(pat) => fill(pat, value, limit),
            Self::Match {
                selector,
                numeric_plural,
                variants,
            } => {
                let raw = value(selector).unwrap_or("");
                let chosen = if *numeric_plural {
                    let parsed = raw.trim().parse::<i64>().ok();
                    variants
                        .iter()
                        .find(|v| matches!(&v.key, MatchKey::Exact(k) if k == raw.trim()))
                        .or_else(|| {
                            let cat = plural_category(locale, parsed?);
                            variants.iter().find(|v| v.key == MatchKey::Plural(cat))
                        })
                        .or_else(|| variants.iter().find(|v| v.key == MatchKey::Wildcard))?
                } else {
                    variants
                        .iter()
                        .find(|v| matches!(&v.key, MatchKey::Exact(k) if k == raw))
                        .or_else(|| variants.iter().find(|v| v.key == MatchKey::Wildcard))?
                };
                fill(&chosen.pattern, value, limit)
            }
        }
    }
}

/// Compile-time catalog diagnostic (`LLP 1060`, `LLP 1209.006` D2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogIssue {
    /// A key referenced by Contract is missing from `locale`.
    MissingKey {
        /// Locale tag missing the key.
        locale: String,
        /// Missing string key.
        key: String,
    },
    /// A catalog key is not referenced by any `t(...)` expression.
    UnusedKey {
        /// Locale tag holding the unused key.
        locale: String,
        /// Unused string key.
        key: String,
    },
    /// A catalog entry failed MF2 compilation/validation.
    InvalidMessage {
        /// Locale tag holding the invalid entry.
        locale: String,
        /// String key holding the invalid entry.
        key: String,
        /// Compiler refusal message.
        error: String,
    },
    /// Translated entry references different placeholders than the base locale.
    PlaceholderMismatch {
        /// Locale tag with mismatched placeholders.
        locale: String,
        /// String key with mismatched placeholders.
        key: String,
        /// Placeholder set in the base locale.
        expected: Vec<String>,
        /// Placeholder set in `locale`.
        found: Vec<String>,
    },
    /// Accessibility label key remained identical to the base locale text.
    UntranslatedAxLabel {
        /// Non-base locale tag.
        locale: String,
        /// Accessibility label string key.
        key: String,
    },
}

/// Audit all declared locale catalogs at compile time for missing keys, unused
/// keys, invalid MF2 messages, placeholder mismatches, and untranslated
/// accessibility labels (`LLP 1060`, `LLP 1209.006` D2).
pub fn audit_locale_catalogs(
    base_locale: &str,
    catalogs: &BTreeMap<String, BTreeMap<String, String>>,
    referenced_keys: &BTreeSet<String>,
    ax_label_keys: &BTreeSet<String>,
) -> Vec<CatalogIssue> {
    let mut issues = Vec::new();
    let Some(base) = catalogs.get(base_locale) else {
        for key in referenced_keys {
            issues.push(CatalogIssue::MissingKey {
                locale: base_locale.to_string(),
                key: key.clone(),
            });
        }
        return issues;
    };

    let mut base_placeholders: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (key, msg) in base {
        if !referenced_keys.contains(key) {
            issues.push(CatalogIssue::UnusedKey {
                locale: base_locale.to_string(),
                key: key.clone(),
            });
        }
        match compile_message(msg) {
            Ok(compiled) => {
                base_placeholders.insert(key.clone(), compiled.referenced_placeholders());
            }
            Err(error) => issues.push(CatalogIssue::InvalidMessage {
                locale: base_locale.to_string(),
                key: key.clone(),
                error,
            }),
        }
    }
    for key in referenced_keys {
        if !base.contains_key(key) {
            issues.push(CatalogIssue::MissingKey {
                locale: base_locale.to_string(),
                key: key.clone(),
            });
        }
    }

    for (locale, entries) in catalogs {
        if locale == base_locale {
            continue;
        }
        for key in referenced_keys {
            match entries.get(key) {
                None => issues.push(CatalogIssue::MissingKey {
                    locale: locale.clone(),
                    key: key.clone(),
                }),
                Some(translated) => {
                    match compile_message(translated) {
                        Ok(compiled) => {
                            if let Some(expected) = base_placeholders.get(key) {
                                let found = compiled.referenced_placeholders();
                                if &found != expected {
                                    issues.push(CatalogIssue::PlaceholderMismatch {
                                        locale: locale.clone(),
                                        key: key.clone(),
                                        expected: expected.iter().cloned().collect(),
                                        found: found.iter().cloned().collect(),
                                    });
                                }
                            }
                        }
                        Err(error) => issues.push(CatalogIssue::InvalidMessage {
                            locale: locale.clone(),
                            key: key.clone(),
                            error,
                        }),
                    }
                    if ax_label_keys.contains(key)
                        && base.get(key).is_some_and(|b| b.trim() == translated.trim())
                    {
                        issues.push(CatalogIssue::UntranslatedAxLabel {
                            locale: locale.clone(),
                            key: key.clone(),
                        });
                    }
                }
            }
        }
        for key in entries.keys() {
            if !referenced_keys.contains(key) {
                issues.push(CatalogIssue::UnusedKey {
                    locale: locale.clone(),
                    key: key.clone(),
                });
            }
        }
    }

    issues
}

/// Deterministic pseudo-localization (`LLP 1209.006` D2): accents literal text,
/// expands length by ~35% with padding, and wraps in `[...]` while preserving
/// `{name}` / `{$name}` placeholders intact for `exact verify --pseudo-locale`.
pub fn pseudo_localize(text: &str) -> String {
    let mut out = String::from("[");
    let mut chars = text.chars().peekable();
    let mut literal_chars = 0usize;
    while let Some(c) = chars.next() {
        if c == '{' {
            out.push(c);
            for inner in chars.by_ref() {
                out.push(inner);
                if inner == '}' {
                    break;
                }
            }
            continue;
        }
        literal_chars += 1;
        let mapped = match c {
            'a' => 'á',
            'e' => 'é',
            'i' => 'í',
            'o' => 'ó',
            'u' => 'ú',
            'A' => 'Á',
            'E' => 'É',
            'I' => 'Í',
            'O' => 'Ó',
            'U' => 'Ú',
            other => other,
        };
        out.push(mapped);
    }
    let extra = (literal_chars * 35).div_ceil(100);
    if extra > 0 {
        out.push(' ');
        for i in 0..extra {
            out.push(if i % 2 == 0 { '·' } else { 'x' });
        }
    }
    out.push(']');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mf2_match_plural_compiles_and_evaluates_english_japanese_and_arabic() {
        let ar_msg = "\
.input {$count :number}
.match $count
zero {{لا توجد عناصر}}
one {{عنصر واحد}}
two {{عنصران}}
few {{{$count} عناصر}}
many {{{$count} عنصرًا}}
* {{{$count} عنصر}}";
        let compiled = compile_message(ar_msg).expect("Arabic 6-form plural compiles");
        assert_eq!(
            compiled.evaluate("ar", |_| Some("0"), 256).as_deref(),
            Some("لا توجد عناصر")
        );
        assert_eq!(
            compiled.evaluate("ar", |_| Some("1"), 256).as_deref(),
            Some("عنصر واحد")
        );
        assert_eq!(
            compiled.evaluate("ar", |_| Some("2"), 256).as_deref(),
            Some("عنصران")
        );
        assert_eq!(
            compiled.evaluate("ar", |_| Some("5"), 256).as_deref(),
            Some("5 عناصر")
        );
        assert_eq!(
            compiled.evaluate("ar", |_| Some("15"), 256).as_deref(),
            Some("15 عنصرًا")
        );
        assert_eq!(
            compiled.evaluate("ar", |_| Some("100"), 256).as_deref(),
            Some("100 عنصر")
        );

        let en_msg = "\
.input {$count :number}
.match $count
one {{1 item}}
* {{{count} items}}";
        let en = compile_message(en_msg).expect("English plural compiles");
        assert_eq!(
            en.evaluate("en-US", |_| Some("1"), 64).as_deref(),
            Some("1 item")
        );
        assert_eq!(
            en.evaluate("en-US", |_| Some("4"), 64).as_deref(),
            Some("4 items")
        );
        // Japanese uses single `other` category, falling straight to `*`.
        assert_eq!(
            en.evaluate("ja", |_| Some("1"), 64).as_deref(),
            Some("1 items")
        );
    }

    #[test]
    fn mf2_match_select_and_seeded_invalid_match_refusals() {
        let select = "\
.match $role
admin {{Administrator {name}}}
* {{Member {name}}}";
        let compiled = compile_message(select).expect("select compiles");
        assert_eq!(
            compiled
                .evaluate(
                    "en",
                    |k| match k {
                        "role" => Some("admin"),
                        "name" => Some("Ada"),
                        _ => None,
                    },
                    64
                )
                .as_deref(),
            Some("Administrator Ada")
        );

        // Seeded: missing wildcard `*` arm is refused.
        let missing_wildcard = ".match $role\nadmin {{Admin}}";
        assert!(compile_message(missing_wildcard).is_err());

        // Seeded: invalid plural category on numeric match is refused.
        let bad_cat = ".input {$n :number}\n.match $n\nseveral {{Nope}}\n* {{Other}}";
        assert!(compile_message(bad_cat).is_err());

        // Seeded: duplicate key is refused.
        let dup = ".match $role\nadmin {{A}}\nadmin {{B}}\n* {{C}}";
        assert!(compile_message(dup).is_err());
    }

    #[test]
    fn catalog_audit_catches_missing_unused_mismatch_and_untranslated_ax_labels() {
        let mut catalogs = BTreeMap::new();
        catalogs.insert(
            "en".to_string(),
            BTreeMap::from([
                ("greeting".to_string(), "Hello {name}".to_string()),
                ("close.ax".to_string(), "Close dialog".to_string()),
                ("dead.key".to_string(), "Unused".to_string()),
            ]),
        );
        catalogs.insert(
            "ar".to_string(),
            BTreeMap::from([
                ("greeting".to_string(), "مرحبا {wrong_arg}".to_string()),
                ("close.ax".to_string(), "Close dialog".to_string()),
            ]),
        );
        let referenced = BTreeSet::from([
            "greeting".to_string(),
            "close.ax".to_string(),
            "missing.key".to_string(),
        ]);
        let ax = BTreeSet::from(["close.ax".to_string()]);
        let issues = audit_locale_catalogs("en", &catalogs, &referenced, &ax);
        assert!(issues.contains(&CatalogIssue::UnusedKey {
            locale: "en".into(),
            key: "dead.key".into(),
        }));
        assert!(issues.contains(&CatalogIssue::MissingKey {
            locale: "en".into(),
            key: "missing.key".into(),
        }));
        assert!(issues.contains(&CatalogIssue::MissingKey {
            locale: "ar".into(),
            key: "missing.key".into(),
        }));
        assert!(issues.contains(&CatalogIssue::UntranslatedAxLabel {
            locale: "ar".into(),
            key: "close.ax".into(),
        }));
        assert!(issues.iter().any(|i| matches!(
            i,
            CatalogIssue::PlaceholderMismatch { locale, key, .. } if locale == "ar" && key == "greeting"
        )));
    }

    #[test]
    fn pseudo_localize_expands_text_and_preserves_placeholders() {
        let out = pseudo_localize("Save {count} items");
        assert!(out.starts_with('[') && out.ends_with(']'));
        assert!(out.contains("{count}"));
        assert!(out.chars().count() >= "Save {count} items".chars().count() + 4);
    }
}
