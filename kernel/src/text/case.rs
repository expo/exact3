//! Re-exported from `exact-style-api::css::text_transform` (LLP 1210.000 D1).
use crate::NodeRef;
pub use exact_style_api::css::text_transform::*;
use std::borrow::Cow;

impl<'a> NodeRef<'a> {
    /// The string this `Text` leaf shows, `text-transform` applied as its
    /// paragraph's runs apply it; `None` without a `text` prop.
    pub fn shown_text(&self) -> Option<Cow<'a, str>> {
        self.arena.shown_text(self.slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(transform: TextTransform, text: &str) -> String {
        transform.apply(text, "").into_owned()
    }

    #[test]
    fn full_mappings_without_language_tailoring() {
        use TextTransform::*;
        assert_eq!(t(Uppercase, "straße ǆ ﬁ"), "STRASSE Ǆ FI");
        assert_eq!(t(Lowercase, "ὈΔΥΣΣΕΎΣ İ"), "ὀδυσσεύς i\u{307}");
        assert_eq!(t(None, "MiXeD"), "MiXeD");
        assert!(matches!(Uppercase.apply("ABC 123", ""), Cow::Borrowed(_)));
    }

    /// LLP 1088 D2: final sigma decided on the whole string, expansion
    /// counted, the bound exact, and `to_lowercase`'s result when it fits.
    #[test]
    fn lowercase_bounded_is_to_lowercase_within_its_bound() {
        assert_eq!(lowercase_bounded("ΟΣ", 64).as_deref(), Some("ος"));
        assert_eq!(lowercase_bounded("ΟΣ Α", 64).as_deref(), Some("ος α"));
        assert_eq!(lowercase_bounded("İİ", 6).map(|s| s.len()), Some(6));
        assert_eq!(lowercase_bounded("İİ", 5), None);
        assert_eq!(lowercase_bounded("", 0).as_deref(), Some(""));
        for text in ["MiXeD ÀÉ", "ὈΔΥΣΣΕΎΣ İ", "Σ", "AΣ'B", "ΣΑΣ.", "Ⱥ K"] {
            let want = text.to_lowercase();
            assert_eq!(
                lowercase_bounded(text, want.len()),
                Some(want.clone()),
                "{text}"
            );
            assert_eq!(lowercase_bounded(text, want.len() - 1), None, "{text}");
        }
        assert_eq!(
            linked_lowercase().map(|f| f("ABC", 3)),
            Some(Some("abc".into()))
        );
    }

    /// `"ß"` and `"ﬃ"` expand, `"ΐ"` to three characters; the bound is exact.
    #[test]
    fn uppercase_bounded_is_to_uppercase_within_its_bound() {
        assert_eq!(uppercase_bounded("straße", 64).as_deref(), Some("STRASSE"));
        assert_eq!(
            uppercase_bounded("ﬃ ΐ", 64).as_deref(),
            Some("FFI \u{399}\u{308}\u{301}")
        );
        assert_eq!(uppercase_bounded("", 0).as_deref(), Some(""));
        for text in ["MiXeD àé", "straße", "ŉ ǆ", "ᾷ", "i\u{307}"] {
            let want = text.to_uppercase();
            assert_eq!(
                uppercase_bounded(text, want.len()),
                Some(want.clone()),
                "{text}"
            );
            assert_eq!(uppercase_bounded(text, want.len() - 1), None, "{text}");
        }
        assert_eq!(
            linked_uppercase().map(|f| f("abc", 3)),
            Some(Some("ABC".into()))
        );
    }

    #[test]
    fn capitalize_breaks_at_periods_and_colons() {
        for (text, want) in [
            ("u.s.a. at 9 a.m.", "U.S.A. At 9 A.M."),
            ("example.com", "Example.Com"),
            ("re:invent", "Re:Invent"),
        ] {
            assert_eq!(t(TextTransform::Capitalize, text), want, "{text}");
        }
    }

    #[test]
    fn capitalize_keeps_words_across_ignored_characters() {
        use TextTransform::Capitalize;
        // Chrome's word iterator ignores WB4 characters within a run, but
        // only the last source character supplies context to the next run.
        for ignored in [
            '\u{ad}',
            '\u{200d}',
            '\u{2060}',
            '\u{fe0f}',
            '\u{483}',
            '\u{301}',
            '\u{200c}',
            '\u{903}',
            '\u{e0100}',
        ] {
            for (text, want) in [
                (
                    format!("hello{ignored}world"),
                    format!("Hello{ignored}world"),
                ),
                (format!("{ignored}hello"), format!("{ignored}Hello")),
                (format!(" {ignored}hello"), format!(" {ignored}Hello")),
                (
                    format!("don{ignored}'{ignored}t"),
                    format!("Don{ignored}'{ignored}t"),
                ),
                (
                    format!("foo{ignored}.{ignored}bar"),
                    format!("Foo{ignored}.{ignored}Bar"),
                ),
            ] {
                assert_eq!(t(Capitalize, &text), want, "{text:?}");
            }
            assert_eq!(Capitalize.apply("lo", &format!("hel{ignored}")), "Lo");
            assert_eq!(
                Capitalize.apply(&format!("{ignored}lo"), "hel"),
                format!("{ignored}lo")
            );
        }
    }

    #[test]
    fn capitalize_titlecases_the_first_letter_of_each_word() {
        use TextTransform::Capitalize;
        for (text, want) in [
            ("hello world", "Hello World"),
            ("hello-world (again)", "Hello-World (Again)"),
            ("don't stop, e.g. now", "Don't Stop, E.G. Now"),
            ("l’amour l·l", "L’amour L·l"),
            ("3d printing", "3d Printing"),
            ("snake_case mIXED", "Snake_case MIXED"),
            ("e\u{301}te\u{301}", "E\u{301}te\u{301}"),
            ("ǆungla ßa ﬁx ᾳ", "ǅungla Ssa Fix ᾼ"),
            ("ქართული", "ქართული"),
        ] {
            assert_eq!(t(Capitalize, text), want, "{text}");
        }
        // A word split across runs is one word; a space ending the run is not.
        assert_eq!(Capitalize.apply("lo there", "hel"), "lo There");
        assert_eq!(Capitalize.apply("there", "hello "), "There");
        assert_eq!(Capitalize.apply("t stop", "don'"), "T Stop");
        assert_eq!(Capitalize.apply("'t stop", "don"), "'t Stop");
    }
}
