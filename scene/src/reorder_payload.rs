//! Strict zero-dependency `no_std`-compatible RFC 8259 JSON 4-tuple parser for
//! `NativeEvent::ReorderDrop` payloads (`LLP 1215.004` D2, P9, P13).

use alloc::string::String;

/// Maximum UTF-8 byte length for a `ReorderDrop` wire payload (`LLP 1215.004` D2).
pub const REORDER_DROP_MAX_PAYLOAD_BYTES: usize = 1024;

/// Parsed `NativeEvent::ReorderDrop` wire payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReorderDropPayload {
    /// Raw item string key (decoded, without `"s:"` prefix).
    pub item_key: String,
    /// Optional insertion-before raw string key (`None` = logical end).
    pub before_key: Option<String>,
    /// Authored `id` of the source list (non-empty).
    pub from_list_id: String,
    /// Authored `id` of the destination list (non-empty).
    pub to_list_id: String,
}

/// Parses a strict JSON 4-tuple `[item_key, before_key_or_null, from_list_id, to_list_id]`
/// enforcing the 1024-byte cap, non-empty list IDs, and `before_key != Some(item_key)`.
pub fn parse_reorder_drop_payload(raw: &str) -> Option<ReorderDropPayload> {
    if raw.len() > REORDER_DROP_MAX_PAYLOAD_BYTES {
        return None;
    }
    let bytes = raw.as_bytes();
    let mut i = 0;
    skip_ws(bytes, &mut i);
    if bytes.get(i).copied() != Some(b'[') {
        return None;
    }
    i += 1;

    skip_ws(bytes, &mut i);
    let item_key = parse_json_string(bytes, &mut i)?;
    expect_comma(bytes, &mut i)?;

    skip_ws(bytes, &mut i);
    let before_key = if bytes.get(i..i + 4) == Some(b"null") {
        i += 4;
        None
    } else {
        Some(parse_json_string(bytes, &mut i)?)
    };
    expect_comma(bytes, &mut i)?;

    skip_ws(bytes, &mut i);
    let from_list_id = parse_json_string(bytes, &mut i)?;
    expect_comma(bytes, &mut i)?;

    skip_ws(bytes, &mut i);
    let to_list_id = parse_json_string(bytes, &mut i)?;

    skip_ws(bytes, &mut i);
    if bytes.get(i).copied() != Some(b']') {
        return None;
    }
    i += 1;
    skip_ws(bytes, &mut i);
    if i != bytes.len() {
        return None;
    }
    if from_list_id.is_empty() || to_list_id.is_empty() {
        return None;
    }
    if before_key.as_deref() == Some(item_key.as_str()) {
        return None;
    }
    Some(ReorderDropPayload { item_key, before_key, from_list_id, to_list_id })
}

fn skip_ws(b: &[u8], i: &mut usize) {
    while matches!(b.get(*i), Some(b' ' | b'\t' | b'\r' | b'\n')) {
        *i += 1;
    }
}

fn expect_comma(b: &[u8], i: &mut usize) -> Option<()> {
    skip_ws(b, i);
    if b.get(*i).copied() == Some(b',') {
        *i += 1;
        Some(())
    } else {
        None
    }
}

fn parse_json_string(b: &[u8], i: &mut usize) -> Option<String> {
    if b.get(*i).copied() != Some(b'"') {
        return None;
    }
    *i += 1;
    let mut out = String::new();
    while let Some(&c) = b.get(*i) {
        match c {
            b'"' => {
                *i += 1;
                return Some(out);
            }
            b'\\' => {
                *i += 1;
                let esc = *b.get(*i)?;
                *i += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = parse_hex4(b, i)?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if b.get(*i..*i + 2) != Some(b"\\u") {
                                return None;
                            }
                            *i += 2;
                            let low = parse_hex4(b, i)?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return None;
                            }
                            let scalar = 0x1_0000
                                + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                            out.push(char::from_u32(scalar)?);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return None;
                        } else {
                            out.push(char::from_u32(u32::from(code))?);
                        }
                    }
                    _ => return None,
                }
            }
            0x00..=0x1F => return None,
            _ => {
                let start = *i;
                while *i < b.len() && b[*i] >= 0x20 && b[*i] != b'"' && b[*i] != b'\\' {
                    *i += 1;
                }
                let seg = core::str::from_utf8(&b[start..*i]).ok()?;
                out.push_str(seg);
            }
        }
    }
    None
}

fn parse_hex4(b: &[u8], i: &mut usize) -> Option<u16> {
    let slice = b.get(*i..*i + 4)?;
    let mut val = 0u16;
    for &c in slice {
        let d = match c {
            b'0'..=b'9' => u16::from(c - b'0'),
            b'a'..=b'f' => u16::from(c - b'a' + 10),
            b'A'..=b'F' => u16::from(c - b'A' + 10),
            _ => return None,
        };
        val = (val << 4) | d;
    }
    *i += 4;
    Some(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_reorder_drop_payloads_and_refuses_malformed() {
        let p = parse_reorder_drop_payload(r#"["a,\"b\"\\c","","todo","done"]"#).unwrap();
        assert_eq!(p.item_key, r#"a,"b"\c"#);
        assert_eq!(p.before_key.as_deref(), Some(""));
        assert_eq!(p.from_list_id, "todo");
        assert_eq!(p.to_list_id, "done");

        let end = parse_reorder_drop_payload(r#"["card-1",null,"todo","todo"]"#).unwrap();
        assert_eq!(end.before_key, None);

        // Self-before, empty list ID, trailing garbage, > 1024 B all refused.
        assert!(parse_reorder_drop_payload(r#"["x","x","a","a"]"#).is_none());
        assert!(parse_reorder_drop_payload(r#"["x",null,"","a"]"#).is_none());
        assert!(parse_reorder_drop_payload(r#"["x",null,"a",""]"#).is_none());
        assert!(parse_reorder_drop_payload(r#"["x",null,"a","a"] extra"#).is_none());
        let huge = alloc::format!(r#"["{}",null,"a","a"]"#, "k".repeat(1020));
        assert!(parse_reorder_drop_payload(&huge).is_none());
    }
}
