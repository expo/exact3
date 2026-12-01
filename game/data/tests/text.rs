//! Numbers as text without the formatting machinery: `decimal` and `signed` write
//! what `to_string` writes and `hex16` what `{:016x}` writes, for every width of
//! number, and `text` joins parts as `concat` does, so text built from them (a
//! shader's names, a hash for a host) is the same bytes either way.

use exact_game_data::{decimal, find, hex16, replace, replacen, signed, text};

/// Each edge of each decimal width, its neighbours, and a spread between.
fn numbers() -> Vec<u64> {
    let mut all = vec![0, 1, u64::MAX, u64::MAX - 1, 0x9e37_79b9_7f4a_7c15];
    let mut power = 1u64;
    loop {
        all.extend([power - 1, power, power + 1]);
        match power.checked_mul(10) {
            Some(next) => power = next,
            None => break,
        }
    }
    all.extend((0..64).map(|bit| 1u64 << bit));
    all.extend((0..4096u64).map(|n| n.wrapping_mul(0x2545_f491_4f6c_dd1d)));
    all
}

/// The first number on which `ours` writes other text than `reference`.
fn first_difference(ours: fn(u64) -> String, reference: fn(u64) -> String) -> Option<u64> {
    numbers().into_iter().find(|&n| ours(n) != reference(n))
}

#[test]
fn decimal_writes_what_to_string_writes() {
    assert_eq!(first_difference(decimal, |n| n.to_string()), None);
}

/// The first number, of either sign, on which `ours` writes other text than `to_string`.
fn first_signed_difference(ours: fn(i64) -> String) -> Option<i64> {
    let both = numbers()
        .into_iter()
        .flat_map(|n| [n as i64, (n as i64).wrapping_neg()]);
    both.chain([i64::MIN, i64::MAX])
        .find(|&n| ours(n) != n.to_string())
}

#[test]
fn signed_writes_what_to_string_writes() {
    assert_eq!(first_signed_difference(signed), None);
}

#[test]
#[cfg(debug_assertions)]
fn seeded_signed_that_drops_the_sign_is_refused() {
    let unsigned = |n: i64| decimal(n.unsigned_abs());
    assert_eq!(first_signed_difference(unsigned), Some(-1));
}

#[test]
fn hex16_writes_what_a_padded_hex_format_writes() {
    assert_eq!(first_difference(hex16, |n| format!("{n:016x}")), None);
}

#[test]
#[cfg(debug_assertions)]
fn seeded_decimal_that_drops_a_leading_digit_is_refused() {
    let dropped = |n: u64| {
        let text = decimal(n);
        text[usize::from(text.len() > 1)..].to_string()
    };
    assert_eq!(first_difference(dropped, |n| n.to_string()), Some(u64::MAX));
}

#[test]
#[cfg(debug_assertions)]
fn seeded_hex16_unpadded_is_refused() {
    let unpadded = |n: u64| hex16(n).trim_start_matches('0').to_string();
    assert_eq!(first_difference(unpadded, |n| format!("{n:016x}")), Some(0));
}

/// The first list of parts that `ours` joins otherwise than `concat`.
fn first_join_difference(ours: fn(&[&str]) -> String) -> Option<Vec<&'static str>> {
    let lists: [&[&str]; 6] = [
        &[],
        &[""],
        &["a"],
        &["{\"tick\":", "7", ",\"hash\":\""],
        &["post_", "12", "_effect"],
        &["", "é", "", "ab"],
    ];
    lists
        .into_iter()
        .find(|parts| ours(parts) != parts.concat())
        .map(<[&str]>::to_vec)
}

#[test]
fn text_joins_as_concat_does() {
    assert_eq!(first_join_difference(text), None);
}

#[test]
#[cfg(debug_assertions)]
fn seeded_text_in_reverse_is_refused() {
    let reversed = |parts: &[&str]| parts.iter().rev().copied().collect::<String>();
    assert_eq!(
        first_join_difference(reversed),
        Some(vec!["{\"tick\":", "7", ",\"hash\":\""])
    );
}

/// Text, a pattern and its replacement, at each edge of a search: none, one, many,
/// overlapping, at either end, longer than the text, characters of every width,
/// and an empty pattern, which is found at each character's boundary.
const CASES: [(&str, &str, &str); 17] = [
    ("", "a", "b"),
    ("a", "a", ""),
    ("abc", "abcd", "x"),
    ("aaaa", "aa", "b"),
    ("aaa", "aa", "aa"),
    ("SHAPE_VERTEX x SHAPE_VERTEX", "SHAPE_VERTEX", "else { }"),
    ("é en été", "é", "e"),
    ("ab😀ab😀", "😀", "-"),
    (
        "if (kind <= 1u) { if (kind <= 1u",
        "if (kind <= 1u",
        "if (k",
    ),
    ("no match here", "absent", "x"),
    ("end", "nd", "nd and more nd"),
    (">,\n}\n>,\n}", ">,\n}", ">,\n    time: vec4u,\n}"),
    ("", "", "x"),
    ("ab", "", "-"),
    ("é en été", "", "|"),
    ("ab😀", "", ""),
    ("😀", "", "😀"),
];

/// The first case on which `ours` finds, replaces, or replaces the first, otherwise
/// than `str::find`, `str::replace` and `str::replacen` do.
#[allow(clippy::type_complexity)]
fn first_search_difference(
    ours: (
        fn(&str, &str) -> Option<usize>,
        fn(&str, &str, &str) -> String,
        fn(&str, &str, &str, usize) -> String,
    ),
) -> Option<(&'static str, &'static str, &'static str)> {
    CASES.into_iter().find(|&(text, from, to)| {
        ours.0(text, from) != text.find(from)
            || ours.1(text, from, to) != text.replace(from, to)
            || [0, 1, 2, 3, 9, usize::MAX]
                .into_iter()
                .any(|n| ours.2(text, from, to, n) != text.replacen(from, to, n))
    })
}

#[test]
fn search_and_replace_as_the_standard_library_does() {
    assert_eq!(first_search_difference((find, replace, replacen)), None);
}

#[test]
#[cfg(debug_assertions)]
fn seeded_replace_of_the_first_match_alone_is_refused() {
    let first = |text: &str, from: &str, to: &str| replacen(text, from, to, 1);
    assert_eq!(
        first_search_difference((find, first, replacen)),
        Some(("aaaa", "aa", "b"))
    );
}

#[test]
#[cfg(debug_assertions)]
fn seeded_find_of_the_last_match_is_refused() {
    let last = |text: &str, pattern: &str| text.rfind(pattern);
    assert_eq!(
        first_search_difference((last, replace, replacen)),
        Some(("aaaa", "aa", "b"))
    );
}

#[test]
#[cfg(debug_assertions)]
fn seeded_empty_pattern_that_replaces_nothing_is_refused() {
    let nothing = |text: &str, from: &str, to: &str| match from.is_empty() {
        true => text.to_string(),
        false => replace(text, from, to),
    };
    assert_eq!(
        first_search_difference((find, nothing, replacen)),
        Some(("", "", "x"))
    );
}

#[test]
#[cfg(debug_assertions)]
fn seeded_empty_pattern_found_between_bytes_is_refused() {
    let bytewise = |text: &str, from: &str, to: &str| {
        if !from.is_empty() {
            return replace(text, from, to);
        }
        let mut out = to.to_string();
        for byte in text.bytes() {
            out.push_str(&String::from_utf8_lossy(&[byte]));
            out.push_str(to);
        }
        out
    };
    assert_eq!(
        first_search_difference((find, bytewise, replacen)),
        Some(("é en été", "", "|"))
    );
}
