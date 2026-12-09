//! Unit tests for `exact_text::whitespace::collapse_normal` (LLP 1233.000 D2).

use exact_text::whitespace::collapse_normal;
use std::borrow::Cow;

#[test]
fn fast_path_borrows_already_normalized_strings() {
    for s in [
        "",
        "Hello",
        "Settings - Account",
        "a \u{200b} b",
        "\u{202a}hello\u{202c}",
        "a \u{200e}b",
        "\u{00a0}",
        "\u{3000}",
        "a\u{000b}b",
        "a\u{000c}b",
        "a\u{0085}b",
        "a\u{2028}b",
        "a\u{2029}b",
    ] {
        assert!(
            matches!(collapse_normal(s), Cow::Borrowed(b) if b == s),
            "expected Cow::Borrowed for {s:?}"
        );
    }
}

#[test]
fn collapses_whitespace_breaks_zwsp_bidi_and_preserves_non_ascii_spaces() {
    assert_eq!(collapse_normal("   \t\r\n  ").as_ref(), "");
    assert_eq!(collapse_normal("  hello   world  ").as_ref(), "hello world");
    assert_eq!(collapse_normal("a\r\nb").as_ref(), "a b");
    assert_eq!(collapse_normal("a\rb").as_ref(), "a b");
    assert_eq!(collapse_normal("a \t \n\r\n  b").as_ref(), "a b");
    assert_eq!(collapse_normal("a\n\u{200b}b").as_ref(), "a\u{200b}b");
    assert_eq!(collapse_normal("a\r\u{200b}b").as_ref(), "a\u{200b}b");
    assert_eq!(collapse_normal("a\u{200b}\nb").as_ref(), "a\u{200b}b");
    assert_eq!(collapse_normal("a \n \u{200b}b").as_ref(), "a\u{200b}b");
    assert_eq!(
        collapse_normal("a\u{200b}\u{200e}\r\n b").as_ref(),
        "a\u{200b}\u{200e}b"
    );
    assert_eq!(
        collapse_normal("a \u{200e} \n \u{200b}b").as_ref(),
        "a\u{200e}\u{200b}b"
    );
    assert_eq!(collapse_normal("a  \u{200b}  b").as_ref(), "a \u{200b} b");
    assert_eq!(collapse_normal("a \u{202a} b").as_ref(), "a \u{202a}b");
    assert_eq!(collapse_normal("a \u{200e} b").as_ref(), "a \u{200e}b");
    assert_eq!(
        collapse_normal("\u{202a} hello \u{202c}").as_ref(),
        "\u{202a}hello\u{202c}"
    );
    assert_eq!(
        collapse_normal("\u{202a}  \u{202c}").as_ref(),
        "\u{202a}\u{202c}"
    );
    assert_eq!(collapse_normal("漢字\n漢字").as_ref(), "漢字 漢字");
    assert_eq!(
        collapse_normal(" \u{00a0}  \u{3000} \u{000c} ").as_ref(),
        "\u{00a0} \u{3000} \u{000c}"
    );
}
