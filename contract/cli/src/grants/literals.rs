//! The string literals of a data-module source, which is where a grant line
//! is written, and the keys each `device.<name> <key>` in them names. A
//! warning fires only on what is certain, so every form this does not model
//! makes the answer unknown rather than a guess: a regex literal that does not
//! close on its line, a Rust raw string, an unterminated literal or comment,
//! and a grant line joined to
//! more text (`+`, a literal beside it on the same statement, a template's
//! `${…}`, a Rust `concat!` argument or a `format!` string with a
//! placeholder) or ending without its key.

/// A string literal as written (escapes kept), and whether more text is
/// joined to its end: `+ …` or another literal after it (past a comment; in
/// TypeScript a literal after a line break is the next statement), a
/// template's `${…}`, or a Rust macro that builds a string of it.
#[derive(Debug, PartialEq)]
pub(super) struct Lit {
    pub text: String,
    pub joined: bool,
    pub grant: bool,
}

/// Words after which a `/` begins a regex literal, not a division.
const BEFORE_REGEX: &[&str] = &[
    "return", "typeof", "case", "do", "else", "in", "of", "new", "delete", "void", "throw",
    "yield", "await",
];

/// Words whose parenthesised condition a statement follows: a `/` after its
/// `)` begins a regex (`if (x) /re/.test(s)`), where one after any other `)`
/// divides.
const CONTROL: &[&str] = &["if", "while", "for", "with"];

/// How a Rust macro joins the literals among its arguments.
#[derive(Clone, Copy, PartialEq)]
enum Join {
    No,
    /// `concat!`: every literal is a piece of one string.
    All,
    /// `format!`: its format string, still to come, is extended by a
    /// placeholder; a plain literal argument is as written.
    Format,
}

/// What a `(` opened.
struct Paren {
    /// A control word's condition.
    control: bool,
    joins: Join,
}

/// Past the regex literal opening at `i` and its flags (ECMA-262 §12.9.5:
/// an escape takes the next character, and a `/` inside a class `[…]` does
/// not close it), or `None` when it does not close on its line.
fn regex_end(s: &[char], mut i: usize) -> Option<usize> {
    let mut class = false;
    i += 1;
    loop {
        let c = *s.get(i)?;
        if line_terminator(c) {
            return None;
        }
        match c {
            '\\' => i += 1,
            '[' => class = true,
            ']' => class = false,
            '/' if !class => break,
            _ => {}
        }
        i += 1;
    }
    i += 1;
    while s.get(i).is_some_and(|c| c.is_alphanumeric()) {
        i += 1;
    }
    Some(i)
}

/// ECMAScript's line terminators (ECMA-262 §12.3), each a statement boundary
/// for automatic semicolon insertion and the end of a line comment.
fn line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Past the block comment opening at `i` (Rust's nest, TypeScript's do
/// not), or `None` when it never closes.
fn block_comment_end(s: &[char], mut i: usize, typescript: bool) -> Option<usize> {
    let mut depth = 0;
    loop {
        if i + 1 >= s.len() {
            return None;
        }
        if s[i] == '/' && s[i + 1] == '*' && (depth == 0 || !typescript) {
            depth += 1;
            i += 2;
        } else if s[i] == '*' && s[i + 1] == '/' {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return Some(i);
            }
        } else {
            i += 1;
        }
    }
}

/// Rust's white space: Unicode `Pattern_White_Space`, which holds both directional marks and
/// lacks the other spaces `char::is_whitespace` accepts.
fn rust_white_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{B}'
            | '\u{C}'
            | '\r'
            | ' '
            | '\u{85}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

/// Past the Rust white space and comments from `i`: the index of the next token, or `None`
/// when a block comment never closes.
fn rust_token(s: &[char], mut i: usize) -> Option<usize> {
    loop {
        match (s.get(i), s.get(i + 1)) {
            (Some('/'), Some('/')) => {
                i = s[i..]
                    .iter()
                    .position(|&c| c == '\n')
                    .map_or(s.len(), |end| i + end);
            }
            (Some('/'), Some('*')) => i = block_comment_end(s, i, false)?,
            (Some(&c), _) if rust_white_space(c) => i += 1,
            _ => return Some(i),
        }
    }
}

/// The Rust attribute whose body begins at `i` (past its `#[` or `#![`), as its tokens with
/// white space and comments removed: `#![cfg /* note */ (test)]` reads `cfg(test)`. None when
/// the attribute does not end.
fn rust_attribute(s: &[char], mut i: usize) -> Option<String> {
    let (mut text, mut depth) = (String::new(), 0usize);
    loop {
        let c = *s.get(i)?;
        let next = s.get(i + 1).copied();
        match c {
            '/' if next == Some('/') => {
                i = s[i..].iter().position(|&c| c == '\n').map(|end| i + end)?;
            }
            '/' if next == Some('*') => i = block_comment_end(s, i, false)?,
            '"' => {
                // A string's text is the attribute's, with its escapes.
                let mut close = i + 1;
                while *s.get(close)? != '"' {
                    close += 1 + usize::from(s[close] == '\\');
                }
                text.extend(&s[i..=close]);
                i = close + 1;
            }
            ']' if depth == 0 => return Some(text),
            _ => {
                match c {
                    '[' => depth += 1,
                    ']' => depth -= 1,
                    _ => {}
                }
                if !rust_white_space(c) {
                    text.push(c);
                }
                i += 1;
            }
        }
    }
}

/// Whether the literal `text` that ends at index `j` is joined to more text:
/// by the macro around it, or by what follows past white space and
/// comments: `+`, or another literal on the same statement (TypeScript ends
/// a statement at a line terminator before one, a comment's included).
fn joined(s: &[char], j: usize, typescript: bool, parens: &mut [Paren], text: &str) -> bool {
    if let Some(p) = parens.last_mut() {
        if p.joins == Join::Format {
            p.joins = Join::No;
            return text.contains('{');
        }
    }
    if parens.iter().any(|p| p.joins == Join::All) {
        return true;
    }
    let Some((at, broke_line)) = tail(s, j, typescript) else {
        return true;
    };
    match s.get(at) {
        Some('+') => true,
        Some('"') => !(typescript && broke_line),
        Some('\'' | '`') => typescript && !broke_line,
        _ => false,
    }
}

fn tail(s: &[char], mut j: usize, typescript: bool) -> Option<(usize, bool)> {
    let mut broke_line = false;
    loop {
        while j < s.len() && s[j].is_whitespace() {
            broke_line |= line_terminator(s[j]);
            j += 1;
        }
        match (s.get(j), s.get(j + 1)) {
            (Some('/'), Some('/')) => {
                while j < s.len() && !(line_terminator(s[j]) && (typescript || s[j] == '\n')) {
                    j += 1;
                }
            }
            (Some('/'), Some('*')) => match block_comment_end(s, j, typescript) {
                Some(end) => {
                    broke_line |= s[j..end].iter().copied().any(line_terminator);
                    j = end;
                }
                None => return None,
            },
            _ => return Some((j, broke_line)),
        }
    }
}

fn ends_grant(s: &[char], at: usize, typescript: bool) -> bool {
    let Some((at, newline)) = tail(s, at, typescript) else {
        return false;
    };
    if !typescript {
        return s.get(at) == Some(&'}');
    }
    if matches!(s.get(at), None | Some(';')) {
        return true;
    }
    if !newline {
        return false;
    }
    // A following declaration ends the TypeScript initializer by automatic
    // semicolon insertion. Punctuation could extend the initializer.
    let keyword: String = s[at..]
        .iter()
        .copied()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
        .collect();
    matches!(
        keyword.as_str(),
        "const" | "let" | "var" | "function" | "class" | "export" | "import" | "interface" | "type"
    )
}

fn ts_grant_value(s: &[char], at: usize) -> Option<usize> {
    let word = |at, word: &str| {
        let end = at + word.len();
        (s.get(at..end)?.iter().copied().eq(word.chars())
            && !s
                .get(end)
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '$')))
        .then_some(end)
    };
    let (at, _) = tail(s, word(at, "export")?, true)?;
    let (at, _) = tail(s, word(at, "const")?, true)?;
    let (mut at, _) = tail(s, word(at, "grants")?, true)?;
    if s.get(at) == Some(&':') {
        let (ty, _) = tail(s, at + 1, true)?;
        (at, _) = tail(s, word(ty, "string")?, true)?;
    }
    if s.get(at) != Some(&'=') {
        return None;
    }
    tail(s, at + 1, true).map(|(value, _)| value)
}

/// The string literals of `text`, TypeScript when `typescript` and Rust
/// otherwise, with comments left out; `None` when it holds a form this does
/// not model.
pub(super) fn literals(text: &str, typescript: bool) -> Option<Vec<Lit>> {
    let s: Vec<char> = text.chars().collect();
    let n = s.len();
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut lits = Vec::new();
    // Each template `${` open: the depth of braces inside it.
    let mut holes: Vec<usize> = Vec::new();
    // Each `(` open, and whether the last significant character closed a
    // control word's condition.
    let mut parens: Vec<Paren> = Vec::new();
    let mut after_control = false;
    // The last significant character of code, the word it ends, and the
    // word before the last punctuation (`concat` at `concat!(`).
    let (mut last, mut word, mut before) = (None::<char>, String::new(), String::new());
    // `last` ends `++` or `--`: an operand's postfix, after which `/` divides
    // (a prefix one cannot take a regex).
    let mut postfix = false;
    let mut i = 0;
    let rust_grants = |at: usize| {
        let Some(end) = s[..at].iter().rposition(|c| !c.is_whitespace()) else {
            return false;
        };
        let start = s[..=end]
            .iter()
            .rposition(|&c| c == '\n')
            .map_or(0, |i| i + 1);
        let prefix: String = s[start..=end]
            .iter()
            .filter(|c| !c.is_whitespace())
            .collect();
        let signature = prefix.strip_prefix("pub").unwrap_or(&prefix);
        matches!(
            signature,
            "fngrants(&self)->&str{" | "fngrants()->&'staticstr{"
        )
    };
    // A quoted literal from `i` (its quote) to past its close.
    let quoted = |i: &mut usize| -> Option<String> {
        let q = s[*i];
        let start = *i + 1;
        *i += 1;
        while *i < n && s[*i] != q {
            if s[*i] == '\\' {
                *i += 1;
            } else if s[*i] == '\n' && typescript {
                return None;
            }
            *i += 1;
        }
        if *i >= n {
            return None;
        }
        *i += 1;
        Some(s[start..*i - 1].iter().collect())
    };
    // A template's text from `i` to its close or its next `${`; whether it closed.
    let template =
        |i: &mut usize, lits: &mut Vec<Lit>, parens: &mut [Paren], grant| -> Option<bool> {
            let start = *i;
            while *i < n && s[*i] != '`' && !(s[*i] == '$' && s.get(*i + 1) == Some(&'{')) {
                *i += if s[*i] == '\\' { 2 } else { 1 };
            }
            if *i >= n {
                return None;
            }
            let text: String = s[start..*i].iter().collect();
            if s[*i] == '`' {
                *i += 1;
                let joined = joined(&s, *i, typescript, parens, &text);
                let grant = grant && ends_grant(&s, *i, typescript);
                lits.push(Lit {
                    text,
                    joined,
                    grant,
                });
                Some(true)
            } else {
                *i += 2;
                lits.push(Lit {
                    text,
                    joined: true,
                    grant: false,
                });
                Some(false)
            }
        };
    let mut depth = 0usize;
    let mut grant_value = None;
    // A Rust item under a `cfg` that names `test` (not `not(test)`) is not
    // the provider a build links: the depth its body opened at while inside
    // one (`usize::MAX` for a whole file), and whether such an attribute
    // waits for its item's body.
    let (mut test_item, mut test_attribute) = (None::<usize>, false);
    while i < n {
        let c = s[i];
        let next = s.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < n && !(line_terminator(s[i]) && (typescript || s[i] == '\n')) {
                i += 1;
            }
            continue;
        }
        if c == '/' && next == Some('*') {
            i = block_comment_end(&s, i, typescript)?;
            continue;
        }
        let keyword = after_control || BEFORE_REGEX.contains(&word.as_str());
        let regex = typescript
            && c == '/'
            && ((last.is_none_or(|l| "(,=:[!&|?{};+-*%<>~^}".contains(l)) && !postfix) || keyword);
        if regex {
            // After a `}` a block's end begins a regex and an object's or a
            // function expression's divides: which, this does not model.
            if last == Some('}') && !keyword {
                return None;
            }
            i = regex_end(&s, i)?;
            (last, word) = (Some('"'), String::new());
            continue;
        }
        if !c.is_whitespace() {
            after_control = false;
        }
        // A raw string (`r"…"`, `r#"…"#`, `br"…"`, `cr"…"`), or a raw identifier.
        let raw_at = |j: usize| matches!(s.get(j), Some('"' | '#'));
        let after_ident = i > 0 && ident(s[i - 1]);
        if !typescript
            && !after_ident
            && ((c == 'r' && raw_at(i + 1))
                || (matches!(c, 'b' | 'c') && next == Some('r') && raw_at(i + 2)))
        {
            return None;
        }
        if typescript
            && c == 'e'
            && depth == 0
            && parens.is_empty()
            && holes.is_empty()
            && !i.checked_sub(1).is_some_and(|before| ident(s[before]))
            && last != Some('.')
        {
            grant_value = ts_grant_value(&s, i).or(grant_value);
        }
        let ts_grant = grant_value == Some(i);
        // An attribute's `#`, `!` and `[` may have white space and comments between them.
        let bang = (!typescript && c == '#')
            .then(|| rust_token(&s, i + 1))
            .flatten();
        let inner = bang.is_some_and(|b| s.get(b) == Some(&'!'));
        let open = match bang {
            Some(b) if inner => rust_token(&s, b + 1),
            _ => bang,
        };
        if let Some(open) = open.filter(|&open| s.get(open) == Some(&'[')) {
            let attribute = rust_attribute(&s, open + 1)?;
            // Only the whole predicate `not(test)` is a production build's;
            // any other `cfg(...)` or `cfg_attr(...)` naming `test` (except `cfg_attr(test, ...)`,
            // which is a no-op in production builds) withholds its item's grants.
            let test = (attribute.starts_with("cfg(")
                || (attribute.starts_with("cfg_attr(")
                    && !attribute.starts_with("cfg_attr(test,")))
                && attribute.contains("test")
                && attribute != "cfg(not(test))";
            if !inner {
                test_attribute |= test;
            } else if test && test_item.is_none() {
                // An inner attribute is its enclosing item's: the rest of
                // the body it is in, or the whole file at its top.
                test_item = Some(depth.checked_sub(1).unwrap_or(usize::MAX));
            }
        }
        match c {
            '"' => {
                let grant = if typescript {
                    ts_grant
                } else {
                    test_item.is_none() && rust_grants(i)
                };
                let text = quoted(&mut i)?;
                let grant = grant && ends_grant(&s, i, typescript);
                let joined = joined(&s, i, typescript, &mut parens, &text);
                lits.push(Lit {
                    text,
                    joined,
                    grant,
                });
                (last, word) = (Some('"'), String::new());
                continue;
            }
            '\'' if typescript => {
                let text = quoted(&mut i)?;
                let grant = ts_grant && ends_grant(&s, i, typescript);
                let joined = joined(&s, i, typescript, &mut parens, &text);
                lits.push(Lit {
                    text,
                    joined,
                    grant,
                });
                (last, word) = (Some('"'), String::new());
                continue;
            }
            '(' => parens.push(Paren {
                control: CONTROL.contains(&word.as_str()),
                joins: match before.as_str() {
                    _ if typescript || last != Some('!') => Join::No,
                    "concat" => Join::All,
                    "format" => Join::Format,
                    _ => Join::No,
                },
            }),
            ')' => after_control = parens.pop().is_some_and(|p| p.control),
            // A Rust character (`'"'`, `'\''`), else a lifetime.
            '\'' => {
                if next == Some('\\') {
                    // Past the escaped character, which may itself be `'`.
                    let close = s.get(i + 3..)?.iter().take(12).position(|c| *c == '\'')?;
                    i += close + 4;
                } else if s.get(i + 2) == Some(&'\'') {
                    i += 3;
                } else {
                    i += 1;
                }
                (last, word) = (Some('\''), String::new());
                continue;
            }
            '`' if typescript => {
                i += 1;
                if !template(&mut i, &mut lits, &mut parens, ts_grant)? {
                    holes.push(0);
                }
                (last, word) = (Some('"'), String::new());
                continue;
            }
            '{' => {
                if std::mem::take(&mut test_attribute) && test_item.is_none() {
                    test_item = Some(depth);
                }
                depth += 1;
                if let Some(depth) = holes.last_mut() {
                    *depth += 1;
                }
            }
            ';' if !typescript => test_attribute = false,
            '}' if holes.last() == Some(&0) => {
                holes.pop();
                i += 1;
                if !template(&mut i, &mut lits, &mut parens, false)? {
                    holes.push(0);
                }
                (last, word) = (Some('"'), String::new());
                continue;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if test_item == Some(depth) {
                    test_item = None;
                }
                if let Some(depth) = holes.last_mut() {
                    *depth -= 1;
                }
            }
            '[' if typescript => depth += 1,
            ']' if typescript => depth = depth.saturating_sub(1),
            _ => {}
        }
        if !c.is_whitespace() {
            if ident(c) {
                if !last.is_some_and(ident) {
                    word.clear();
                }
                word.push(c);
            } else if !word.is_empty() {
                before = std::mem::take(&mut word);
            }
            postfix = matches!(c, '+' | '-') && last == Some(c) && i > 0 && s[i - 1] == c;
            last = Some(c);
        }
        i += 1;
    }
    holes.is_empty().then_some(lits)
}

/// Decode the selected static grant literal before handing it to the grant grammar.
pub(super) fn decode_grant(text: &str, typescript: bool) -> Option<String> {
    let mut chars = text.chars().peekable();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()? {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '0' if !typescript || !chars.peek().is_some_and(char::is_ascii_digit) => '\0',
            'b' if typescript => '\u{8}',
            'f' if typescript => '\u{c}',
            'v' if typescript => '\u{b}',
            'x' => {
                let value = 16 * chars.next()?.to_digit(16)? + chars.next()?.to_digit(16)?;
                if !typescript && value > 0x7f {
                    return None;
                }
                char::from_u32(value)?
            }
            'u' if chars.next_if_eq(&'{').is_some() => {
                let mut value = 0u32;
                let mut digits = 0;
                while let Some(c) = chars.next_if(|&c| c != '}') {
                    if c != '_' || typescript {
                        value = value.checked_mul(16)?.checked_add(c.to_digit(16)?)?;
                        digits += 1;
                    }
                }
                if chars.next() != Some('}') || digits == 0 || (!typescript && digits > 6) {
                    return None;
                }
                char::from_u32(value)?
            }
            'u' if typescript => {
                let mut value = 0;
                for _ in 0..4 {
                    value = 16 * value + chars.next()?.to_digit(16)?;
                }
                char::from_u32(value)?
            }
            c @ ('\r' | '\n') => {
                if c == '\r' {
                    chars.next_if_eq(&'\n');
                }
                if !typescript {
                    while chars.next_if(|c| c.is_ascii_whitespace()).is_some() {}
                }
                continue;
            }
            c if typescript && line_terminator(c) => continue,
            c if matches!(c, '\\' | '\'' | '"') || (typescript && !c.is_ascii_digit()) => c,
            _ => return None,
        });
    }
    Some(out)
}

/// The key (or target) each `<line> <key>` in `lits` names, for a line such
/// as `device.camera` or `auth.passkey`. A line built otherwise (joined to
/// more text, its key missing or cut short) is left out; `None` when no
/// certain key remains and such a line was seen, since the grant may be in
/// it.
pub(super) fn keys(lits: &[Lit], line: &str) -> Option<Vec<String>> {
    let key_char = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_');
    let (family, name) = line.split_at(line.find('.').map_or(0, |i| i + 1));
    let mut keys = Vec::new();
    let mut uncertain = false;
    for lit in lits {
        let t = &lit.text;
        for (at, _) in t.match_indices(family) {
            // A grant line begins the literal, or follows white space or an escape (`\n`).
            let head = &t[..at];
            let begins = head.is_empty()
                || head.ends_with(char::is_whitespace)
                || head.ends_with("\\n")
                || head.ends_with("\\t");
            if !begins {
                continue;
            }
            let rest = &t[at + family.len()..];
            let device: String = rest.chars().take_while(|c| key_char(*c)).collect();
            let after = &rest[device.len()..];
            if after.is_empty() && lit.joined {
                uncertain = true;
                continue;
            }
            if device != name {
                continue;
            }
            let Some(spelled) = after.strip_prefix([' ', '\t']) else {
                uncertain = true;
                continue;
            };
            let spelled = spelled.trim_start_matches([' ', '\t']);
            let key: String = spelled.chars().take_while(|c| key_char(*c)).collect();
            let end = &spelled[key.len()..];
            let certain = !key.is_empty()
                && !key.ends_with('.')
                && !(end.is_empty() && lit.joined)
                && end
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || c == '\\');
            if !certain {
                uncertain = true;
                continue;
            }
            keys.push(key);
        }
    }
    if keys.is_empty() && uncertain {
        return None;
    }
    Some(keys)
}

#[cfg(test)]
mod tests {
    use super::{keys, literals};

    fn read(source: &str, typescript: bool) -> Option<Vec<String>> {
        keys(&literals(source, typescript)?, "device.midi")
    }

    fn key(k: &str) -> Option<Vec<String>> {
        Some(vec![k.to_string()])
    }

    #[test]
    fn a_written_grant_is_its_key() {
        assert_eq!(
            read("export const grants = 'device.midi purpose.midi';", true),
            key("purpose.midi")
        );
        assert_eq!(
            read(
                "const g = 'net.fetch https://x/\\ndevice.midi purpose.midi\\nsecret.keep k';",
                true
            ),
            key("purpose.midi")
        );
        assert_eq!(
            read(
                "fn grants(&self) -> &str { \"device.midi purpose.midi\" }",
                false
            ),
            key("purpose.midi")
        );
        // The scaffold's template with a substitution, a division and a
        // Rust lifetime and character are modelled.
        let scaffold = "export const grants = 'device.midi purpose.midi';\nconst s = { greeting: ([name]) => ({ text: `Hello from ${name}.` }) };\nconst half = total / 2;";
        assert_eq!(read(scaffold, true), key("purpose.midi"));
        assert_eq!(
            read("fn f<'a>(x: &'a str) -> char { let q = '\"'; let e = '\\''; q }\nconst G: &str = \"device.midi purpose.midi\";", false),
            key("purpose.midi")
        );
        // A nested template is followed to its end.
        assert_eq!(
            read("const a = `x ${`y ${1}` + '/*'} z`;\nexport const grants = 'device.midi purpose.midi';", true),
            key("purpose.midi")
        );
    }

    /// The grant literals `source` holds, read as Rust.
    fn rust_grants(source: &str) -> Vec<String> {
        let lits = literals(source, false).unwrap();
        lits.into_iter()
            .filter(|l| l.grant)
            .map(|l| l.text)
            .collect()
    }

    #[test]
    fn a_test_only_grants_function_is_no_grant() {
        let grant = "fn grants() -> &'static str {\n    \"secret.keep k\"\n}\n";
        assert_eq!(rust_grants(grant), ["secret.keep k"]);
        for inactive in [
            format!("#[cfg(test)]\n{grant}"),
            format!("#[cfg(all(test, unix))]\npub {grant}"),
            format!("#[cfg(test)]\nmod tests {{\n    {grant}}}\n"),
            format!("#[cfg(test)]\nimpl Data {{\n    {grant}}}\n"),
        ] {
            assert!(rust_grants(&inactive).is_empty(), "{inactive}");
            // The provider after a test item is still read.
            assert_eq!(
                rust_grants(&format!("{inactive}{grant}")),
                ["secret.keep k"],
                "{inactive}"
            );
        }
        // An inner attribute is its module's: the rest of that body, or a
        // whole file at its top.
        let inner = format!("mod tests {{\n    #![cfg(test)]\n    {grant}}}\n");
        assert!(rust_grants(&inner).is_empty(), "{inner}");
        assert_eq!(rust_grants(&format!("{inner}{grant}")), ["secret.keep k"]);
        let file = format!("#![cfg(test)]\n{grant}{grant}");
        assert!(rust_grants(&file).is_empty(), "{file}");
        // Comments between an attribute's tokens are white space, `]` in one included.
        for commented in [
            format!("#![cfg /* note */ (test)]\n{grant}"),
            format!("#![cfg // note ]\n(test)]\n{grant}"),
            format!("mod tests {{\n    #![cfg /* ] */ (test)]\n    {grant}}}\n"),
            format!("#[cfg /* note */ (test)]\n{grant}"),
            format!("#! /* note */ [cfg(test)]\n{grant}"),
            format!("# /* note */ [cfg(test)]\n{grant}"),
            format!("# /* note */ ! // note\n [cfg(test)]\n{grant}"),
            format!("mod tests {{\n    #! /* /* nested */ */ [cfg(test)]\n    {grant}}}\n"),
            // Rust's white space is Pattern_White_Space, both directional marks included.
            format!("# /* note */\u{200E}[cfg(test)]\n{grant}"),
            format!("#\u{200F}!\u{200E}/* note */\u{200F}[\u{200E}cfg\u{200F}(test)]\n{grant}"),
            // A compound predicate that names `test` is withheld whatever it means.
            format!("#[cfg(not(not(test)))]\n{grant}"),
            format!("#[cfg(not(not(\u{200E}test)))]\n{grant}"),
            format!("#[cfg(all(test, unix))]\n{grant}"),
            format!("#[cfg_attr(not(test), cfg(test))]\n{grant}"),
            format!("#[cfg_attr(unix, cfg(test))]\n{grant}"),
        ] {
            assert!(rust_grants(&commented).is_empty(), "{commented}");
        }
        for active in [
            format!("#[cfg(not(test))]\n{grant}"),
            format!("#[cfg_attr(test, cfg(test))]\n{grant}"),
            format!("#[cfg(test)]\nuse std::fmt;\n{grant}"),
            format!("#[inline]\n{grant}"),
            format!("#![cfg(not(test))]\n{grant}"),
            format!("#![allow(dead_code)]\n{grant}"),
            format!("mod tests {{\n    #![allow(dead_code)]\n    {grant}}}\n"),
            format!("#! /* note */ [cfg(not(test))]\n{grant}"),
            format!("# /* note */ [inline]\n{grant}"),
        ] {
            assert_eq!(rust_grants(&active), ["secret.keep k"], "{active}");
        }
    }

    #[test]
    fn a_built_grant_is_unknown() {
        for built in [
            "export const grants = `device.midi ${PURPOSE}`;",
            "export const grants = ['device.midi', 'purpose.midi'].join(' ');",
            "export const grants = 'device.midi ' + key;",
            "export const grants = `device.midi purpose.${name}`;",
            "export const grants = \"device.midi purpose.\" + \"midi\";",
            "export const grants = 'device.mi' + 'di purpose.midi';",
        ] {
            assert_eq!(read(built, true), None, "{built}");
        }
        // A Rust macro's arguments are one built string, however the grant line is cut; a
        // literal beside another and a `+` behind a comment join too.
        for built in [
            "const G: &str = concat!(\"device.midi purpose.\", \"midi\");",
            "const G: &str = concat!(\"device.midi purpose.midi\", \"-v2\");",
            "const G: &str = concat!(\"device.midi purpose.midi\");",
            "let g = format!(\"device.midi {}\", key);",
            "let g = format!(\"device.midi purpose.midi{}\", suffix(1));",
            "m!(\"device.midi purpose.midi\" \"-v2\")",
            "const G: &str = \"device.midi purpose.midi\" /* v2 */ + \"x\";",
        ] {
            assert_eq!(read(built, false), None, "{built}");
        }
        for built in [
            "export const grants = 'device.midi purpose.midi' // v2\n  + '-v2';",
            "export const grants = 'device.midi purpose.midi' /* v2 */ + '-v2';",
            "f('device.midi purpose.midi' '-v2')",
            "f('device.midi purpose.midi' `-v2`)",
        ] {
            assert_eq!(read(built, true), None, "{built}");
        }
        // Only a `format!` string with a placeholder is extended; a plain
        // literal argument, or a format string without one, is as written.
        assert_eq!(
            read(
                "let g = format!(\"{}\", \"device.midi purpose.midi\");",
                false
            ),
            key("purpose.midi")
        );
        assert_eq!(
            read("let g = format!(\"device.midi purpose.midi\");", false),
            key("purpose.midi")
        );
        assert_eq!(
            read(
                "let g = format!(\"device.midi purpose.{}\", \"midi\");",
                false
            ),
            None
        );
        // In TypeScript a literal after a line break is the next statement.
        assert_eq!(
            read(
                "export const grants = 'device.midi purpose.midi'\n'unrelated';",
                true
            ),
            key("purpose.midi")
        );
        // Rust's block comments nest on the way to a `+` too; TypeScript's
        // end at the first `*/`.
        assert_eq!(
            read(
                "fn grants() -> &'static str { \"device.midi purpose.midi\" /* a /* b */ + x */ }",
                false
            ),
            key("purpose.midi")
        );
        assert_eq!(
            read(
                "const g = 'device.midi purpose.midi' /* a /* b */ + '-v2';",
                true
            ),
            None
        );
        // A line terminator inside a comment, or any ECMAScript line
        // terminator, ends the statement too.
        assert_eq!(
            read(
                "export const grants = 'device.midi purpose.midi' /*\n*/ 'x';",
                true
            ),
            key("purpose.midi")
        );
        assert_eq!(
            read(
                "export const grants = 'device.midi purpose.midi'\u{2028}'x';",
                true
            ),
            key("purpose.midi")
        );
        assert_eq!(
            read(
                "export const grants = 'device.midi purpose.midi' /* a */ 'x';",
                true
            ),
            None
        );
        // A built line beside a written one, in another literal or the same,
        // leaves the written one's key.
        assert_eq!(
            read(
                "const g = 'device.midi purpose.midi\\ndevice.midi ' + name;",
                true
            ),
            key("purpose.midi")
        );
        assert_eq!(
            read(
                "const shown = 'device.midi ' + state;\nexport const grants = 'device.midi purpose.midi';",
                true
            ),
            key("purpose.midi")
        );
        // The `+` is read past a comment, so one in a comment alone is no join.
        assert_eq!(
            read(
                "export const grants = 'device.midi purpose.midi'; // + more\nconst n = 1;",
                true
            ),
            key("purpose.midi")
        );
        assert_eq!(
            read(
                "const g = ['device.midi purpose.midi', 'secret.keep k'];",
                true
            ),
            key("purpose.midi")
        );
        // A macro that builds no string leaves its argument as written.
        assert_eq!(
            read(
                "fn grants() -> &'static str { trim!(\"device.midi purpose.midi\") }",
                false
            ),
            key("purpose.midi")
        );
    }

    #[test]
    fn a_join_after_a_line_comment_uses_the_sources_line_terminators() {
        for terminator in ['\n', '\r', '\u{2028}', '\u{2029}'] {
            let source = format!("\"device.midi purpose.midi\" // comment{terminator}+ \"x\"\n;");
            assert_eq!(read(&source, true), None, "TypeScript: {source:?}");
            let expected = if terminator == '\n' {
                None
            } else {
                key("purpose.midi")
            };
            assert_eq!(read(&source, false), expected, "Rust: {source:?}");
        }
    }

    #[test]
    fn a_form_not_modelled_is_unknown() {
        for (source, typescript) in [
            (
                "const r = /a[/\nb/; export const grants = 'device.midi purpose.midi';",
                true,
            ),
            // After a `}`, a block's end or an object's: which is unknown.
            (
                "if (x) { y() } /[/*]/.test(s); export const grants = 'device.midi purpose.midi'; // */",
                true,
            ),
            (
                "const R: &str = r#\"a /* b\"#; const G: &str = \"device.midi purpose.midi\";",
                false,
            ),
            (
                "const R: &str = r\"/*\"; const G: &str = \"device.midi purpose.midi\";",
                false,
            ),
            (
                "const R: &CStr = cr#\"a /* b\"#; const G: &str = \"device.midi purpose.midi\";",
                false,
            ),
            ("const s = 'unterminated", true),
            ("/* never closed", true),
        ] {
            assert_eq!(read(source, typescript), None, "{source}");
        }
        assert_eq!(
            read(
                "const h = (a + b) / 2; export const grants = 'device.midi purpose.midi';",
                true
            ),
            key("purpose.midi")
        );
        // A regex is read past, a `/` in its class or escaped included
        // so a pattern matching a share link cannot hide a following grant;
        // one straight after a control word's
        // condition too, where a `/` after any other `)` divides.
        for source in [
            "const r = /[/*]/; export const grants = 'device.midi purpose.midi'; // */",
            "const m = raw.match(/[?&]d=([^&]+)/) ?? raw.match(/p\\/([^/?#]+)\\/?$/i);\nexport const grants = 'device.midi purpose.midi';",
            "if (x) /[/*]/.test(s); export const grants = 'device.midi purpose.midi'; // */",
            "while (ok(x)) /\\/*/.exec(s); export const grants = 'device.midi purpose.midi'; // */",
            "const q = /'/g; export const grants = 'device.midi purpose.midi';",
            // A `/` after a postfix `++` or `--` divides (read as a regex, it swallowed the
            // grant).
            "const q=n++ / 2; export const grants=\"device.midi purpose.midi\"; const r=/x/;",
            "const q=n-- /2; export const grants=\"device.midi purpose.midi\"; const r=/x/;",
            // A unary `+` before a regex, and `+ +` that is no `++`.
            "const t = +/1/.test(s); export const grants = 'device.midi purpose.midi';",
            "const t = a + +/1/.test(s); export const grants = 'device.midi purpose.midi';",
        ] {
            assert_eq!(read(source, true), key("purpose.midi"), "{source}");
        }
        assert_eq!(
            read("const m = s.match(/x/);\nexport const grants = '';", true),
            Some(Vec::new())
        );
        assert_eq!(
            read(
                "if (x) { y = (a) / 2 } export const grants = 'device.midi purpose.midi';",
                true
            ),
            key("purpose.midi")
        );
    }

    #[test]
    fn comments_and_other_words_are_no_grant() {
        let none = Some(Vec::new());
        assert_eq!(
            read(
                "// device.midi grants instrument access\nexport const grants = '';",
                true
            ),
            none
        );
        assert_eq!(
            read(
                "/* device.midi purpose.midi */ export const grants = '';",
                true
            ),
            none
        );
        assert_eq!(
            read(
                "//! It grants device.midi purpose.midi\nfn grants() -> &'static str { \"\" }",
                false
            ),
            none
        );
        assert_eq!(
            read(
                "/* a /* nested */ device.midi purpose.midi */ fn f() {}",
                false
            ),
            none
        );
        assert_eq!(
            read(
                "const a = 'mydevice.midi x'; const b = 'device.midis x';",
                true
            ),
            none
        );
        assert_eq!(read("const p = 'Plug in the device.';", true), none);
        // A `//` in a string is no comment.
        assert_eq!(
            read(
                "const g = 'net.fetch https://x/ device.midi purpose.midi';",
                true
            ),
            key("purpose.midi")
        );
    }
}
