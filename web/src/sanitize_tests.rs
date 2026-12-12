use super::*;

#[test]
fn seeded_javascript_scheme_relative_backslash_and_custom_bypass_refused() {
    let custom = &["javascript", "vbscript", "myapp"];
    for bad in [
        "javascript:alert(1)",
        " JAVASCRIPT:alert(1)",
        "\tJaVaScRiPt:alert(1)",
        "java\tscript:alert(1)",
        "vbscript:msgbox(1)",
        "data:text/html,<script>alert(1)</script>",
        "data:image/svg+xml,<svg onload=alert(1)>",
        "//evil.example/phish",
        "/\\evil.example/phish",
        "\\/evil.example/phish",
        "\\\\evil.example/phish",
        "  //evil.example",
    ] {
        assert!(
            admit_url_scheme(bad, UrlSink::Href, custom).is_err(),
            "{bad}"
        );
        assert!(
            admit_url_scheme(bad, UrlSink::SvgHref, custom).is_err(),
            "{bad}"
        );
    }
    assert!(admit_url_scheme("https://example.com/x", UrlSink::Href, custom).is_ok());
    assert!(admit_url_scheme("/notes/1?q=a", UrlSink::Href, custom).is_ok());
    assert!(admit_url_scheme("myapp://open/1", UrlSink::Href, custom).is_ok());
    assert!(admit_url_scheme("data:image/png;base64,AA==", UrlSink::ImageSrc, &[]).is_ok());
    assert!(admit_url_scheme("data:image/svg+xml;base64,AA==", UrlSink::ImageSrc, &[]).is_err());

    let js = runtime_safe_href_js(custom);
    assert!(js.contains("'myapp'") && !js.contains("'javascript'") && !js.contains("'vbscript'"));
    assert!(js.contains("n.startsWith('//')"));
    assert_eq!(
        route_href_runtime_js(&[]),
        include_str!("route-href.js").trim()
    );
    let custom_route = route_href_runtime_js(custom);
    assert!(
        custom_route.contains("|myapp)")
            && !custom_route.contains("javascript")
            && !custom_route.contains("vbscript")
    );
}

#[test]
fn seeded_script_and_style_breakout_escaped_preserving_css_combinators() {
    let s = escape_inline_script("</script><script><!-- ---> \u{2028}\u{2029} a > b");
    for bad in [
        "</script>",
        "<script",
        "<!--",
        "-->",
        "\u{2028}",
        "\u{2029}",
    ] {
        assert!(!s.contains(bad), "unstripped {bad:?}");
    }
    assert!(s.contains("a > b"));
    assert_eq!(escape_inline_script("é-->🙂<"), "é--\\u003e🙂\\u003c");
    assert_eq!(
        escape_inline_style("</STYLE<!--é<"),
        "<\\2f style\\3c !--é<"
    );
    let st = escape_inline_style(
        "div > p { content: \"<😀😀\"; color: red } </StYlE><script>alert(1)</script><!--",
    );
    assert!(st.contains("div > p") && st.contains("<😀😀"));
    assert!(!st.to_ascii_lowercase().contains("</style") && !st.contains("<!--"));
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_raw_string_start(bytes: &[u8], i: usize) -> bool {
    if bytes.get(i) != Some(&b'r') {
        return false;
    }
    if i > 0
        && is_ident_byte(bytes[i - 1])
        && !(bytes[i - 1] == b'b' && (i == 1 || !is_ident_byte(bytes[i - 2])))
    {
        return false;
    }
    let mut j = i + 1;
    while bytes.get(j) == Some(&b'#') {
        j += 1;
    }
    bytes.get(j) == Some(&b'"')
}

/// Scans a Rust character or byte literal (`'x'`, `'\''`, `'\u{...}'`) starting at `'`.
/// Returns `Some(end_exclusive)` for a literal, or `None` for a lifetime such as `'a`.
fn scan_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'\'') {
        return None;
    }
    let next = *bytes.get(start + 1)?;
    if next == b'\\' {
        let mut i = start + 2;
        if i >= bytes.len() {
            return None;
        }
        i += 1;
        while i < bytes.len() && i <= start + 12 {
            if bytes[i] == b'\'' {
                return Some(i + 1);
            }
            i += 1;
        }
        return None;
    }
    if next != b'\'' {
        let ch = std::str::from_utf8(&bytes[start + 1..])
            .ok()?
            .chars()
            .next()?;
        let close = start + 1 + ch.len_utf8();
        if bytes.get(close) == Some(&b'\'') {
            return Some(close + 1);
        }
    }
    None
}

/// Scans a Rust normal string `"..."` or raw string `r#"..."#` starting at `start`.
/// Returns `Some((end_exclusive, decoded_content))` or `None` if unterminated.
fn scan_rust_string(bytes: &[u8], start: usize) -> Option<(usize, String)> {
    if bytes.get(start) == Some(&b'"') {
        let mut i = start + 1;
        let mut out = String::new();
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                let next = *bytes.get(i + 1)?;
                out.push(match next {
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    b'\\' => '\\',
                    b'"' => '"',
                    other => other as char,
                });
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                return Some((i + 1, out));
            }
            let ch = std::str::from_utf8(&bytes[i..]).ok()?.chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
        return None;
    }
    if bytes.get(start) == Some(&b'r') {
        let mut j = start + 1;
        let mut hashes = 0usize;
        while bytes.get(j) == Some(&b'#') {
            hashes += 1;
            j += 1;
        }
        if bytes.get(j) != Some(&b'"') {
            return None;
        }
        let content_start = j + 1;
        let mut k = content_start;
        while k < bytes.len() {
            if bytes[k] == b'"'
                && bytes
                    .get(k + 1..k + 1 + hashes)
                    .is_some_and(|s| s.iter().all(|&b| b == b'#'))
            {
                let content = std::str::from_utf8(&bytes[content_start..k])
                    .ok()?
                    .to_owned();
                return Some((k + 1 + hashes, content));
            }
            k += 1;
        }
        return None;
    }
    None
}

/// Strips `//` and nested `/* ... */` comments outside Rust string/char literals.
/// Returns `None` if any string literal or block comment is unterminated.
fn strip_rust_comments(src: &str) -> Option<String> {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            if let Some(end) = scan_char_literal(bytes, i) {
                out.push_str(&src[i..end]);
                i = end;
                continue;
            }
        }
        if bytes[i] == b'"' || is_raw_string_start(bytes, i) {
            let (end, _) = scan_rust_string(bytes, i)?;
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if bytes.get(i..i + 2) == Some(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes.get(i..i + 2) == Some(b"/*") {
            let mut depth = 1usize;
            i += 2;
            while i < bytes.len() && depth > 0 {
                if bytes.get(i..i + 2) == Some(b"/*") {
                    depth += 1;
                    i += 2;
                } else if bytes.get(i..i + 2) == Some(b"*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth != 0 {
                return None;
            }
            out.push(' ');
            continue;
        }
        let ch = src[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    Some(out)
}

/// Strips one pair of outer `(...)` ONLY when the opening `(` matches the final `)`.
fn strip_outer_parens(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'(') || bytes.last() != Some(&b')') {
        return None;
    }
    let mut i = 0usize;
    let mut depth = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            if let Some(end) = scan_char_literal(bytes, i) {
                i = end;
                continue;
            }
        }
        if bytes[i] == b'"' || is_raw_string_start(bytes, i) {
            let (end, _) = scan_rust_string(bytes, i)?;
            i = end;
            continue;
        }
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return (i + 1 == bytes.len()).then_some(&s[1..i]);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// True iff `expr` is strictly a single call to one of `escapers` (optionally parenthesized),
/// with NO trailing operators, concatenations, or method chains.
fn is_escaped_expr(expr: &str, escapers: &[&str]) -> bool {
    let mut e = expr.trim();
    while let Some(inner) = strip_outer_parens(e) {
        e = inner.trim();
    }
    let Some(rest) = escapers.iter().find_map(|p| e.strip_prefix(p)) else {
        return false;
    };
    strip_outer_parens(rest.trim_start()).is_some_and(|inner| !inner.trim().is_empty())
}

fn is_ident(s: &str) -> bool {
    !s.is_empty() && !s.as_bytes()[0].is_ascii_digit() && s.bytes().all(is_ident_byte)
}

enum ScopeEvent<'a> {
    Stmt(&'a str),
    EnterBlock,
    ExitBlock,
}

/// Splits comment-stripped Rust `code` into top-level statements and lexical `{` / `}` block
/// boundaries outside string/char literals, tracking paren/bracket nesting accurately.
fn scan_rust_scope_events(code: &str) -> Vec<ScopeEvent<'_>> {
    let bytes = code.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut stack: Vec<u8> = Vec::new();
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            if let Some(end) = scan_char_literal(bytes, i) {
                i = end;
                continue;
            }
        }
        if bytes[i] == b'"' || is_raw_string_start(bytes, i) {
            if let Some((end, _)) = scan_rust_string(bytes, i) {
                i = end;
                continue;
            }
        }
        match bytes[i] {
            b'(' | b'[' => stack.push(bytes[i]),
            b'{' => {
                out.push(ScopeEvent::Stmt(&code[start..i]));
                out.push(ScopeEvent::EnterBlock);
                start = i + 1;
                stack.push(b'{');
            }
            b')' | b']' => {
                stack.pop();
            }
            b'}' => {
                out.push(ScopeEvent::Stmt(&code[start..i]));
                out.push(ScopeEvent::ExitBlock);
                start = i + 1;
                stack.pop();
            }
            b';' if !matches!(stack.last(), Some(b'(' | b'[')) => {
                out.push(ScopeEvent::Stmt(&code[start..i]));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < bytes.len() {
        out.push(ScopeEvent::Stmt(&code[start..]));
    }
    out
}

/// True iff `pat` contains `name` as an identifier token (e.g. tuple/struct destructuring).
fn pattern_mentions_ident(pat: &str, name: &str) -> bool {
    let bytes = pat.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if is_ident_byte(bytes[i]) {
            let start = i;
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
            if &pat[start..i] == name {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

/// Resolves whether the lexically visible binding for `name` at the end of comment-stripped
/// `code` (scanned from file start to preserve exact `{`/`}` scope nesting) is strictly bound
/// to one of `escapers`.
fn latest_binding_escaped(code: &str, name: &str, escapers: &[&str]) -> bool {
    let mut scopes: Vec<Option<bool>> = vec![None];
    for event in scan_rust_scope_events(code) {
        match event {
            ScopeEvent::EnterBlock => scopes.push(None),
            ScopeEvent::ExitBlock => {
                if scopes.len() > 1 {
                    scopes.pop();
                }
            }
            ScopeEvent::Stmt(stmt) => {
                let s = stmt.trim();
                if let Some(rest) = s.strip_prefix("let ") {
                    let rest = rest.trim_start();
                    let rest = rest.strip_prefix("mut ").unwrap_or(rest).trim_start();
                    let ident_len = rest.bytes().take_while(|&b| is_ident_byte(b)).count();
                    if ident_len > 0 && &rest[..ident_len] == name {
                        let after = rest[ident_len..].trim_start();
                        let val = if let Some((_, rhs)) = after.split_once('=') {
                            !rhs.starts_with('=') && is_escaped_expr(rhs, escapers)
                        } else {
                            false
                        };
                        *scopes.last_mut().unwrap() = Some(val);
                    } else if let Some((pat, _)) = rest.split_once('=') {
                        if pattern_mentions_ident(pat, name) {
                            *scopes.last_mut().unwrap() = Some(false);
                        }
                    } else if pattern_mentions_ident(rest, name) {
                        *scopes.last_mut().unwrap() = Some(false);
                    }
                } else if let Some(rest) = s.strip_prefix(name) {
                    if rest.as_bytes().first().is_none_or(|&b| !is_ident_byte(b)) {
                        let after = rest.trim_start();
                        let is_plain_assign = after.starts_with('=') && !after.starts_with("==");
                        let is_compound = after.starts_with("+=");
                        if is_plain_assign || is_compound {
                            let new_val = is_plain_assign && is_escaped_expr(&after[1..], escapers);
                            let cur = scopes.len() - 1;
                            if let Some(target) = scopes.iter().rposition(|slot| slot.is_some()) {
                                if target == cur {
                                    scopes[target] = Some(new_val);
                                } else if !new_val {
                                    // Inner-block mutation can taint an outer binding, never
                                    // conditionally sanitize an outer raw binding.
                                    scopes[target] = Some(false);
                                }
                            } else if !new_val {
                                scopes[0] = Some(false);
                            }
                        }
                    }
                }
            }
        }
    }
    scopes.iter().rev().flatten().next().copied() == Some(true)
}

struct FormatCall {
    template: String,
    value_args: Vec<String>,
}

/// Parses a `format!`, `write!`, or `writeln!` macro head at `i` (allowing whitespace before `!`
/// and before the opening `(`, `[`, or `{` delimiter).
/// Returns `Some((is_write, open_byte, close_byte, body_start))`.
fn match_format_macro_head(bytes: &[u8], i: usize) -> Option<(bool, u8, u8, usize)> {
    if i > 0 && is_ident_byte(bytes[i - 1]) {
        return None;
    }
    let rest = &bytes[i..];
    let (is_write, name_len) = if rest.starts_with(b"writeln") {
        (true, 7)
    } else if rest.starts_with(b"format") {
        (false, 6)
    } else if rest.starts_with(b"write") {
        (true, 5)
    } else {
        return None;
    };
    let mut j = i + name_len;
    if bytes.get(j).is_some_and(|&b| is_ident_byte(b)) {
        return None;
    }
    while bytes.get(j).is_some_and(|b| b.is_ascii_whitespace()) {
        j += 1;
    }
    if bytes.get(j) != Some(&b'!') {
        return None;
    }
    j += 1;
    while bytes.get(j).is_some_and(|b| b.is_ascii_whitespace()) {
        j += 1;
    }
    let (open, close) = match bytes.get(j) {
        Some(&b'(') => (b'(', b')'),
        Some(&b'[') => (b'[', b']'),
        Some(&b'{') => (b'{', b'}'),
        _ => return None,
    };
    Some((is_write, open, close, j + 1))
}

/// Parses every `format!`, `write!`, and `writeln!` invocation in `clean` (comment-stripped Rust)
/// whose template contains `<script` or `<style`.
fn extract_format_calls(clean: &str) -> Result<Vec<(usize, FormatCall)>, String> {
    let bytes = clean.as_bytes();
    let mut calls = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            if let Some(end) = scan_char_literal(bytes, i) {
                i = end;
                continue;
            }
        }
        if bytes[i] == b'"' || is_raw_string_start(bytes, i) {
            let (end, _) = scan_rust_string(bytes, i)
                .ok_or_else(|| "unterminated string literal".to_owned())?;
            i = end;
            continue;
        }
        let Some((is_write, _open_ch, close_ch, open)) = match_format_macro_head(bytes, i) else {
            i += 1;
            continue;
        };
        let mut j = open;
        let mut stack = vec![close_ch];
        let mut args = Vec::new();
        let mut arg_start = open;
        while j < bytes.len() && !stack.is_empty() {
            if bytes[j] == b'\'' {
                if let Some(end) = scan_char_literal(bytes, j) {
                    j = end;
                    continue;
                }
            }
            if bytes[j] == b'"' || is_raw_string_start(bytes, j) {
                let (end, _) = scan_rust_string(bytes, j).ok_or_else(|| {
                    "unterminated string inside format!/write!/writeln!".to_owned()
                })?;
                j = end;
                continue;
            }
            match bytes[j] {
                b'(' => stack.push(b')'),
                b'[' => stack.push(b']'),
                b'{' => stack.push(b'}'),
                b')' | b']' | b'}' => {
                    if stack.last() == Some(&bytes[j]) {
                        stack.pop();
                    } else {
                        return Err("mismatched delimiter inside format!/write!/writeln!".into());
                    }
                    if stack.is_empty() {
                        let tail = clean[arg_start..j].trim();
                        if !tail.is_empty() {
                            args.push(tail.to_owned());
                        }
                        break;
                    }
                }
                b',' if stack.len() == 1 => {
                    args.push(clean[arg_start..j].trim().to_owned());
                    arg_start = j + 1;
                }
                _ => {}
            }
            j += 1;
        }
        if !stack.is_empty() {
            return Err("unterminated format!/write!/writeln! macro call".into());
        }
        let tpl_idx = usize::from(is_write);
        if let Some(tpl_raw) = args.get(tpl_idx) {
            if let Some((end, tpl)) = scan_rust_string(tpl_raw.as_bytes(), 0) {
                if end == tpl_raw.len() && (tpl.contains("<script") || tpl.contains("<style")) {
                    let value_args = args.get(tpl_idx + 1..).unwrap_or(&[]).to_vec();
                    calls.push((
                        i,
                        FormatCall {
                            template: tpl,
                            value_args,
                        },
                    ));
                }
            }
        }
        i = open;
    }
    Ok(calls)
}

/// Returns byte ranges `(body_start, body_end)` inside `template` belonging to `<tag...>` bodies.
fn raw_text_tag_bodies(template: &str, tag: &str) -> Vec<(usize, usize)> {
    let lower = template.to_ascii_lowercase();
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}");
    let mut ranges = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(&open_pat) {
        let tag_start = pos + rel;
        let after_name = tag_start + open_pat.len();
        if !matches!(
            lower.as_bytes().get(after_name),
            Some(b'>' | b' ' | b'\t' | b'\n' | b'{')
        ) {
            pos = after_name;
            continue;
        }
        let Some(gt_rel) = lower[after_name..].find('>') else {
            break;
        };
        let body_start = after_name + gt_rel + 1;
        let body_end = lower[body_start..]
            .find(&close_pat)
            .map_or(template.len(), |c| body_start + c);
        ranges.push((body_start, body_end));
        pos = body_end;
    }
    ranges
}

/// Extracts every Rust format placeholder `(byte_offset, raw_slot)` across the ENTIRE `template`,
/// skipping escaped `{{` and `}}`.
fn template_placeholders(template: &str) -> Vec<(usize, String)> {
    let bytes = template.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes.get(i..i + 2) == Some(b"{{") || bytes.get(i..i + 2) == Some(b"}}") {
            i += 2;
            continue;
        }
        if bytes[i] == b'{' {
            let start = i;
            if let Some(end_rel) = template[i + 1..].find('}') {
                out.push((start, template[i + 1..i + 1 + end_rel].to_owned()));
                i = i + 1 + end_rel + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn lint_publisher_source(path: &std::path::Path, text: &str) -> Result<(), String> {
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    for (lineno, line) in text.lines().enumerate() {
        let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
        for pat in [
            "setAttribute('href',",
            "setAttribute(\"href\",",
            "setAttribute(`href`,",
            "setAttribute('xlink:href',",
            "setAttribute(\"xlink:href\",",
            "setAttributeNS(",
        ] {
            if let Some((_, rhs)) = compact.split_once(pat) {
                let is_href = !pat.ends_with('(') || rhs.contains("href");
                if is_href && !rhs.starts_with("routeHref(") && !rhs.starts_with("$href(") {
                    return Err(format!(
                        "{}:{}: unguarded {pat}: {line}",
                        path.display(),
                        lineno + 1
                    ));
                }
            }
        }
        if (compact.contains(".href=")
            || compact.contains("['href']=")
            || compact.contains("[\"href\"]="))
            && !compact.contains("location.href=")
            && !compact.contains("url.href=")
        {
            return Err(format!(
                "{}:{}: unguarded direct .href assignment: {line}",
                path.display(),
                lineno + 1
            ));
        }
    }
    if path.extension().and_then(|e| e.to_str()) != Some("rs") {
        return Ok(());
    }

    let clean = strip_rust_comments(text)
        .ok_or_else(|| format!("{}: unterminated string or comment", path.display()))?;
    let calls = extract_format_calls(&clean).map_err(|e| format!("{}: {e}", path.display()))?;
    const SCRIPT_ESCAPERS: &[&str] = &[
        "escape_inline_script",
        "crate::sanitize::escape_inline_script",
        "quote",
        "crate::resource::quote",
    ];
    const STYLE_ESCAPERS: &[&str] = &[
        "escape_inline_style",
        "crate::sanitize::escape_inline_style",
    ];

    for (offset, call) in calls {
        let code_before = &clean[..offset];
        let script_bodies = raw_text_tag_bodies(&call.template, "script");
        let style_bodies = raw_text_tag_bodies(&call.template, "style");
        let mut pos_index = 0usize;
        for (at, slot) in template_placeholders(&call.template) {
            let (name_raw, spec_opt) = match slot.split_once(':') {
                Some((n, s)) => (n, Some(s)),
                None => (slot.as_str(), None),
            };
            let name = name_raw.trim();
            // Skip optional fill+align prefix (`[fill](<|^|>)`) before checking for dynamic
            // precision (`.*`), which consumes one extra positional argument in Rust `format_args!`.
            let star_prec = if let Some(spec) = spec_opt {
                let mut chars = spec.chars();
                let after_align = match (chars.next(), chars.next()) {
                    (Some(_), Some('<' | '^' | '>')) => chars.as_str(),
                    _ => spec,
                };
                if after_align.contains(".*") {
                    true
                } else if after_align.contains('*') {
                    return Err(format!(
                        "{}: unsupported dynamic format spec {{{slot}}}",
                        path.display()
                    ));
                } else {
                    false
                }
            } else {
                false
            };
            if star_prec {
                pos_index += 1;
            }
            let this_pos = if name.is_empty() {
                let cur = pos_index;
                pos_index += 1;
                Some(cur)
            } else {
                None
            };
            let in_script = script_bodies.iter().any(|&(s, e)| at >= s && at < e);
            let in_style = style_bodies.iter().any(|&(s, e)| at >= s && at < e);
            if !in_script && !in_style {
                continue;
            }
            if in_script && matches!(file_name, "regions.rs" | "viewport_topology.rs") {
                continue;
            }
            let escapers = if in_script {
                SCRIPT_ESCAPERS
            } else {
                STYLE_ESCAPERS
            };
            let kind = if in_script { "<script>" } else { "<style>" };
            let check_expr = |expr: &str| -> bool {
                let expr = expr.trim();
                is_escaped_expr(expr, escapers)
                    || (is_ident(expr) && latest_binding_escaped(code_before, expr, escapers))
            };
            let guarded = if let Some(idx) = this_pos {
                call.value_args.get(idx).is_some_and(|arg| check_expr(arg))
            } else if let Ok(idx) = name.parse::<usize>() {
                call.value_args.get(idx).is_some_and(|arg| check_expr(arg))
            } else {
                let explicit = call.value_args.iter().find_map(|arg| {
                    let (k, v) = arg.split_once('=')?;
                    (!v.starts_with('=') && k.trim() == name).then_some(v.trim())
                });
                if let Some(expr) = explicit {
                    check_expr(expr)
                } else {
                    let style_const = in_style
                        && file_name == "output.rs"
                        && matches!(
                            name,
                            "COVERING_CSS" | "TABPANEL_COVERING_CSS" | "DOCUMENT_BASE_CSS"
                        );
                    let route_launch_js = in_script
                        && file_name == "route_requests.rs"
                        && matches!(
                            name,
                            "definitions"
                                | "helpers"
                                | "transport"
                                | "formatters"
                                | "boot"
                                | "dev_cold"
                                | "caught"
                                | "top"
                                | "calls"
                        );
                    style_const
                        || route_launch_js
                        || latest_binding_escaped(code_before, name, escapers)
                }
            };
            if !guarded {
                return Err(format!(
                    "{}: unescaped {kind} interpolation {{{slot}}}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn publisher_lint_has_zero_unguarded_href_or_raw_script_or_style_writes() {
    fn scan(dir: &std::path::Path) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path);
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.ends_with("_tests.rs") || name == "tests.rs" || name == "sanitize.rs" {
                continue;
            }
            if !matches!(path.extension().and_then(|e| e.to_str()), Some("rs" | "js")) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            if let Err(err) = lint_publisher_source(&path, &text) {
                panic!("{err}");
            }
        }
    }
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    scan(&src);
    let resource_rs = std::fs::read_to_string(src.join("resource.rs")).unwrap();
    assert!(
        resource_rs.contains("crate::sanitize::escape_inline_script"),
        "resource::quote must delegate to sanitize::escape_inline_script"
    );
    let shapes_rs = std::fs::read_to_string(src.join("shapes.rs")).unwrap();
    let seeded_shapes = shapes_rs.replace("crate::sanitize::escape_inline_script(", "(");
    assert_ne!(seeded_shapes, shapes_rs);
    assert!(
        lint_publisher_source(&src.join("shapes.rs"), &seeded_shapes).is_err(),
        "removing escape_inline_script from shapes.rs must fail lint"
    );
    let output_rs = std::fs::read_to_string(src.join("output.rs")).unwrap();
    let seeded_output = output_rs.replace("crate::sanitize::escape_inline_style(", "(");
    assert_ne!(seeded_output, output_rs);
    assert!(
        lint_publisher_source(&src.join("output.rs"), &seeded_output).is_err(),
        "removing escape_inline_style from output.rs must fail lint"
    );
    for (name, bad) in [
        (
            "raw_script.rs",
            "format!(\"<script>const x = {user};</script>\")",
        ),
        (
            "comment_only_escape.rs",
            "// escape_inline_script(user)\nformat!(\"<script>const x = {user};</script>\")",
        ),
        (
            "comment_only_style.rs",
            "// escape_inline_style(css)\nformat!(\"<style>{css}</style>\")",
        ),
        (
            "unrelated_escape.rs",
            "let other = escape_inline_script(a);\nformat!(\"<script>const x = {user};</script>\")",
        ),
        (
            "prefix_collision.rs",
            "let user_safe = escape_inline_script(a);\nformat!(\"<script>const x = {user};</script>\")",
        ),
        (
            "same_line_later_escape.rs",
            "let user = raw; let _ = escape_inline_script(other);\nformat!(\"<script>const x = {user};</script>\")",
        ),
        (
            "mixed_positional.rs",
            "format!(\"<script>const a={}; const b={};</script>\", quote(a), b)",
        ),
        (
            "raw_first_positional.rs",
            "format!(\"<script>{}</script>\", raw, escape_inline_script(other))",
        ),
        (
            "pre_script_positional_offset.rs",
            "format!(\"<div>{}</div><script>{}</script>\", quote(safe), raw)",
        ),
        (
            "escaper_suffix_concat.rs",
            "format!(\"<script>{}</script>\", escape_inline_script(\"\") + raw)",
        ),
        (
            "escaper_suffix_method.rs",
            "format!(\"<script>{}</script>\", quote(a).replace(\"x\", \"y\"))",
        ),
        (
            "explicit_named_override.rs",
            "let user = escape_inline_script(safe);\nformat!(\"<script>{user}</script>\", user = raw)",
        ),
        (
            "explicit_allowlist_override.rs",
            "format!(\"<script>{definitions}</script>\", definitions = raw)",
        ),
        (
            "shadowed_binding.rs",
            "let user = escape_inline_script(a);\nlet user = raw;\nformat!(\"<script>{user}</script>\")",
        ),
        (
            "reassigned_binding.rs",
            "let mut user = escape_inline_script(a);\nuser = raw;\nformat!(\"<script>{user}</script>\")",
        ),
        (
            "raw_string_with_url.rs",
            "format!(r#\"<script>const u=\"https://a\";const x={raw};</script>\"#)",
        ),
        (
            "unterminated_raw_string.rs",
            "format!(r#\"<script>https://unterminated",
        ),
        (
            "writeln_raw_script.rs",
            "writeln!(out, \"<script>{raw}</script>\");",
        ),
        (
            "whitespace_bracket_format.rs",
            "format! [\"<script>{raw}</script>\"];",
        ),
        (
            "closed_scope_escaped_binding.rs",
            "let user = raw;\n{\n    let user = escape_inline_script(\"\");\n}\nformat!(\"<script>{user}</script>\");",
        ),
        (
            "conditional_outer_upgrade.rs",
            "let mut user = raw;\nif cond {\n    user = escape_inline_script(\"\");\n}\nformat!(\"<script>{user}</script>\");",
        ),
        (
            "conditional_outer_taint.rs",
            "let mut user = escape_inline_script(\"\");\nif cond {\n    user = raw;\n}\nformat!(\"<script>{user}</script>\");",
        ),
        (
            "dynamic_precision_script.rs",
            "format!(\"<p>{:.*}</p><script>{}</script>\", 0, escape_inline_script(\"\"), raw);",
        ),
        (
            "dynamic_precision_style.rs",
            "format!(\"<p>{:.*}</p><style>{}</style>\", 0, escape_inline_style(\"\"), raw);",
        ),
        (
            "named_dynamic_precision_script.rs",
            "format!(\"<p>{x:.*}</p><script>{}</script>\", 0, raw, x = \"hi\");",
        ),
        ("raw_href.js", "node['href'] = userUrl;"),
    ] {
        let path = if name == "explicit_allowlist_override.rs" {
            std::path::Path::new("route_requests.rs")
        } else {
            std::path::Path::new(name)
        };
        assert!(
            lint_publisher_source(path, bad).is_err(),
            "negative seed {name} must fail lint"
        );
    }
    // Positive seed: an inner raw shadowing binding must not invalidate an escaped outer binding
    // after the inner scope closes.
    assert!(
        lint_publisher_source(
            std::path::Path::new("inner_raw_shadow_restored.rs"),
            "let user = escape_inline_script(\"\");\n{\n    let user = raw;\n}\nformat!(\"<script>{user}</script>\");",
        )
        .is_ok(),
        "escaped outer binding should remain valid after inner raw shadow closes"
    );
}

#[test]
fn routed_constant_backslash_hrefs_match_between_static_html_and_live_rows() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("app.contract"),
        r#"routes nav
  home "/" render=build
  notes "/notes" render=build
  sub "/notes/sub" render=build
  notfound render=build

component App
  state count = 0
  derive current = top(nav)
  derive a = searchParam(current, "a")
  action inc
    count = count + 1
  action go(url: string)
    nav = go(nav, url)
  view
    column navigationKey=current.url navigate=go
      text `${count} ${a}`
      button press=inc
        text "Inc"
      link href="\\notes"
        text "A"
      link href=" \\notes"
        text "B"
      link href="\\notes\\sub?a=\\b"
        text "C"
      link href="\\notes#x"
        text "D"
      link href=" /notes"
        text "E"
"#,
    )
    .unwrap();
    let out = dir.path().join("site");
    let built = crate::build(&crate::Build {
        app: dir.path().to_path_buf(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    let script_region = std::fs::read_dir(out.join("regions"))
        .ok()
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    let all_js = format!("{html}\n{script_region}");
    for expected in ["/notes", "/notes/sub?a=%5Cb", "/notes#x"] {
        assert!(
            html.contains(&format!("href=\"{expected}\"")),
            "static HTML missing canonical href {expected}: {html}"
        );
        assert!(
            all_js.contains(&format!("href:\"{expected}\"")),
            "live row missing canonical href {expected}: {all_js}"
        );
    }
    assert!(
        !all_js.contains(r#"href:"\\notes"#) && !all_js.contains(r#"href:" /notes"#),
        "live row must never retain unnormalized backslash/leading-space routed href"
    );
}

#[test]
fn seeded_dynamic_svg_css_and_mathml_sinks_refuse_exfil_and_escape_vectors() {
    // Dynamic SVG: 11 core + 4 local-defs allowed; nested <svg>, foreignObject, use, filter, mask, pattern refused.
    assert!(admit_dynamic_svg_tag("svg", 0).is_ok());
    assert_eq!(
        admit_dynamic_svg_tag("svg", 1),
        Err(DynamicSanitizeRefusal::NestedSvg)
    );
    for ok in [
        "g",
        "path",
        "rect",
        "text",
        "defs",
        "linearGradient",
        "stop",
        "clipPath",
    ] {
        assert!(admit_dynamic_svg_tag(ok, 1).is_ok(), "tag {ok} should pass");
    }
    for bad in [
        "foreignObject",
        "use",
        "filter",
        "mask",
        "pattern",
        "script",
        "image",
        "a",
    ] {
        assert_eq!(
            admit_dynamic_svg_tag(bad, 1),
            Err(DynamicSanitizeRefusal::ForbiddenTag),
            "tag {bad} must be refused"
        );
    }

    // Namespaced <defs> IDs and local url(#...) references.
    let grad_ref = svg_local_ref(7, "grad-1").unwrap();
    assert_eq!(grad_ref, "url(#x3a-7-grad-1)");
    assert!(admit_dynamic_svg_attr("fill", &grad_ref).is_ok());
    assert!(namespace_svg_def_id(7, "bad id!").is_err());

    for (attr, val) in [
        ("onclick", "alert(1)"),
        ("xlink:href", "#x"),
        ("href", "https://evil.example/x"),
        ("data-symbol", "x"),
        ("style", "fill:red"),
        ("filter", "url(#f)"),
        ("mask", "url(#m)"),
        ("fill", "url(https://evil.example/leak.svg#a)"),
        ("clip-path", "url(#a) url(https://evil.example/x)"),
    ] {
        assert!(
            admit_dynamic_svg_attr(attr, val).is_err(),
            "SVG attr {attr}={val} must be refused"
        );
    }

    // Dynamic CSS custom properties / values refuse url(), @import, escapes, control chars.
    for ok in ["#2563eb", "16px", "calc(100% - 8px)", "rgb(10, 20, 30)"] {
        assert!(admit_dynamic_css_value(ok).is_ok(), "css {ok} should pass");
    }
    for bad in [
        "url(https://evil.example/leak)",
        "URL( https://evil.example/leak )",
        r"u\72 l(https://evil.example/leak)",
        "image-set(url(x) 1x)",
        "@import 'https://evil.example/a.css'",
        "expression(alert(1))",
        "red; background: url(x)",
        "12px\0",
    ] {
        assert_eq!(
            admit_dynamic_css_value(bad),
            Err(DynamicSanitizeRefusal::UnsafeCssValue),
            "CSS value {bad} must be refused"
        );
    }

    // MathML Core allow-list refuses annotation-xml, maction, href, xlink:href.
    assert!(admit_mathml_tag_and_attr("math", Some(("display", "block"))).is_ok());
    assert!(admit_mathml_tag_and_attr("mfrac", Some(("linethickness", "1px"))).is_ok());
    for bad_tag in [
        "annotation-xml",
        "maction",
        "mglyph",
        "script",
        "foreignObject",
        "svg",
    ] {
        assert_eq!(
            admit_mathml_tag_and_attr(bad_tag, None),
            Err(DynamicSanitizeRefusal::ForbiddenTag),
            "MathML tag {bad_tag} must be refused"
        );
    }
    for (attr, val) in [
        ("href", "javascript:alert(1)"),
        ("xlink:href", "https://evil.example"),
        ("onclick", "alert(1)"),
        ("style", "background:url(https://evil.example)"),
    ] {
        assert!(
            admit_mathml_tag_and_attr("mrow", Some((attr, val))).is_err(),
            "MathML attr {attr}={val} must be refused"
        );
    }
}
