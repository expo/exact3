//! Deterministic cl100k-equivalent subword tokenizer and SHA-256 brief digesting.
//!
//! Used for reproducible offline token accounting in `trials/authoring-bakeoff/` so
//! surface token density is measured deterministically without external network calls.

use sha2::{Digest, Sha256};

/// Compute a lowercase hex SHA-256 digest of `text`.
pub fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Deterministic BPE / cl100k-equivalent token count for source code and prompts.
///
/// Splits input into cl100k-style pre-tokens:
/// - Leading single space + ASCII word runs (splitting camelCase/long words into <= 6-char subwords)
/// - Digit runs split in 1..=3 digit groups (matching cl100k numeric chunking)
/// - Multi-char operator runs (`===`, `!==`, `&&`, `||`, `=>`, `</`, `/>`, `${`, `==`, `!=`, `<=`, `>=`)
/// - Whitespace/indentation runs (2-space or 4-space indentation chunks + newlines)
/// - Individual punctuation characters
pub fn count_tokens(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut tokens = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        // Newlines and indentation runs (common in both Contract and TSX)
        if b == b'\n' || b == b'\r' {
            i += 1;
            if b == b'\r' && bytes.get(i) == Some(&b'\n') {
                i += 1;
            }
            let mut indent = 0usize;
            while matches!(bytes.get(i), Some(b' ' | b'\t')) {
                indent += 1;
                i += 1;
            }
            // Newline + up to 4 spaces of indentation merges into 1 BPE token; extra indent adds chunks.
            tokens += 1 + indent.saturating_sub(4).div_ceil(4);
            continue;
        }
        // Single leading space merges into following word in cl100k BPE.
        if b == b' ' {
            if bytes
                .get(i + 1)
                .is_some_and(|n| n.is_ascii_alphabetic() || *n == b'_')
            {
                i += 1;
                tokens += consume_word(bytes, &mut i);
                continue;
            }
            let mut run = 0usize;
            while bytes.get(i) == Some(&b' ') {
                run += 1;
                i += 1;
            }
            tokens += run.div_ceil(4);
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            tokens += consume_word(bytes, &mut i);
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            tokens += (i - start).div_ceil(3);
            continue;
        }
        // Common 2- or 3-character operator/JSX tokens merged in cl100k vocabularies.
        if let Some(advance) = match_multi_char_op(&bytes[i..]) {
            i += advance;
            tokens += 1;
            continue;
        }
        // Non-ASCII UTF-8 char or single punctuation byte.
        let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
        tokens += 1;
    }
    tokens
}

fn consume_word(bytes: &[u8], i: &mut usize) -> usize {
    let start = *i;
    *i += 1;
    while let Some(&b) = bytes.get(*i) {
        if b.is_ascii_alphanumeric() || b == b'_' {
            // Split camelCase boundaries as separate BPE subword chunks when preceded by lowercase.
            if b.is_ascii_uppercase() && bytes[*i - 1].is_ascii_lowercase() && (*i - start) >= 2 {
                break;
            }
            *i += 1;
        } else {
            break;
        }
    }
    let len = *i - start;
    // Standard words <= 8 chars are typically 1 BPE token; longer identifiers split into subwords.
    if len <= 8 {
        1
    } else {
        len.div_ceil(6)
    }
}

fn match_multi_char_op(slice: &[u8]) -> Option<usize> {
    if slice.starts_with(b"===") || slice.starts_with(b"!==") || slice.starts_with(b"...") {
        return Some(3);
    }
    const TWO: [&[u8; 2]; 11] = [
        b"==", b"!=", b"<=", b">=", b"&&", b"||", b"=>", b"</", b"/>", b"${", b"//",
    ];
    for pat in TWO {
        if slice.starts_with(pat) {
            return Some(2);
        }
    }
    None
}
