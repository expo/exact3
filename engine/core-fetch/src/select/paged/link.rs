use super::{Counts, PageFailure, PageReply};
use url::Url;

const BAD_LINK: PageFailure =
    PageFailure::Link("MalformedLink", "send a Link like </items?p=2>; rel=next");

pub(in crate::select) fn next(
    reply: &PageReply<'_>,
    counts: &mut Counts,
    repeat_header: bool,
) -> Result<Option<String>, PageFailure> {
    let current = request_url(reply.current_url);
    let mut next = None;
    for (name, header) in reply.headers {
        if !name.eq_ignore_ascii_case("link") {
            continue;
        }
        #[cfg(all(test, debug_assertions))]
        {
            counts.link_fields += 1;
        }
        let mut reader = Header {
            tail: header,
            counts,
        };
        if repeat_header {
            reader.span(|_| true);
            reader.tail = header;
        }
        loop {
            reader.span(|ch| matches!(ch, ' ' | '\t' | ','));
            if reader.tail.is_empty() {
                break;
            }
            let reference = reader.reference()?;
            let (mut rel, mut anchor) = (None, None);
            reader.space();
            while reader.take(';') {
                reader.space();
                let name = reader.token()?;
                reader.space();
                let value = if reader.take('=') {
                    reader.space();
                    reader.parameter()?
                } else {
                    String::new()
                };
                if name.eq_ignore_ascii_case("rel") && rel.is_none() {
                    if value.is_empty() {
                        return Err(BAD_LINK);
                    }
                    rel = Some(value);
                } else if name.eq_ignore_ascii_case("anchor") && anchor.is_none() {
                    anchor = Some(value);
                }
                reader.space();
            }
            if !reader.tail.is_empty() && !reader.tail.starts_with(',') {
                return Err(BAD_LINK);
            }
            if rel.is_some_and(|rel| {
                rel.split_ascii_whitespace()
                    .any(|r| r.eq_ignore_ascii_case("next"))
            }) {
                let current = current.as_ref().ok_or(PageFailure::InvalidRequestUrl)?;
                if anchor.is_some_and(|anchor| current.join(&anchor).as_ref() != Ok(current)) {
                    continue;
                }
                if next.replace((reference, current)).is_some() {
                    return Err(PageFailure::Link("MultipleNextLinks", "send one next Link"));
                }
            }
        }
    }
    next.map(|(reference, current)| resolve(reply.first_url, current, reference))
        .transpose()
}

struct Header<'a, 'work> {
    tail: &'a str,
    counts: &'work mut Counts,
}

impl<'a> Header<'a, '_> {
    fn take_if(&mut self, accepts: impl FnOnce(char) -> bool) -> Option<char> {
        let ch = self.tail.chars().next().filter(|&ch| accepts(ch))?;
        self.tail = &self.tail[ch.len_utf8()..];
        let _ = &self.counts;
        #[cfg(all(test, debug_assertions))]
        {
            self.counts.link_bytes += ch.len_utf8();
        }
        Some(ch)
    }

    fn take(&mut self, expected: char) -> bool {
        self.take_if(|ch| ch == expected).is_some()
    }

    fn span(&mut self, accepts: impl Fn(char) -> bool) -> &'a str {
        let input = self.tail;
        while self.take_if(&accepts).is_some() {}
        &input[..input.len() - self.tail.len()]
    }

    fn space(&mut self) {
        self.span(|ch| matches!(ch, ' ' | '\t'));
    }

    fn token(&mut self) -> Result<&'a str, PageFailure> {
        let token = self.span(|ch| ch.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(ch));
        (!token.is_empty()).then_some(token).ok_or(BAD_LINK)
    }

    fn reference(&mut self) -> Result<&'a str, PageFailure> {
        self.take('<').then_some(()).ok_or(BAD_LINK)?;
        let input = self.tail;
        while !self.take('>') {
            let ch = self
                .take_if(|ch| ch.is_ascii_graphic() && !"<>\"\\^`{|}".contains(ch))
                .ok_or(BAD_LINK)?;
            if ch == '%' {
                for _ in 0..2 {
                    self.take_if(|ch| ch.is_ascii_hexdigit()).ok_or(BAD_LINK)?;
                }
            }
        }
        Ok(&input[..input.len() - self.tail.len() - 1])
    }

    fn parameter(&mut self) -> Result<String, PageFailure> {
        if !self.take('"') {
            return self.token().map(str::to_owned);
        }
        let mut value = String::new();
        while !self.take('"') {
            self.take('\\');
            let ch = self
                .take_if(|ch| !ch.is_ascii_control() || ch == '\t')
                .ok_or(BAD_LINK)?;
            value.push(ch);
        }
        Ok(value)
    }
}

pub(in crate::select) fn request_url(url: &str) -> Option<Url> {
    let parsed = Url::parse(url).ok()?;
    (matches!(parsed.scheme(), "http" | "https") && authority_ok(url)).then_some(parsed)
}

// Keep the admitted authority spelling strict before the HTTP URL parser normalizes it.
fn authority_ok(reference: &str) -> bool {
    let head = reference.split(['/', '?', '#']).next().unwrap_or_default();
    let address = match reference.strip_prefix("//") {
        Some(address) => address,
        None if head.contains(':') => match reference.split_once("://") {
            Some((_, address)) => address,
            None => return false,
        },
        None => return true,
    };
    let authority = address.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty() && !authority.contains('@') && !authority.ends_with(':')
}

fn resolve(first: &str, current: &Url, reference: &str) -> Result<String, PageFailure> {
    if reference.contains('#') {
        return Err(PageFailure::Link(
            "FragmentNext",
            "remove the next Link fragment",
        ));
    }
    let first = request_url(first).ok_or(PageFailure::InvalidRequestUrl)?;
    if !authority_ok(reference) {
        return Err(BAD_LINK);
    }
    let target = current.join(reference).map_err(|_| BAD_LINK)?;
    let (first, origin) = (first.origin(), target.origin());
    if origin != first {
        let fix = "send a next Link on the first request's scheme, host and port";
        return Err(PageFailure::CrossOriginNext(
            first.ascii_serialization(),
            origin.ascii_serialization(),
            fix,
        ));
    }
    Ok(target.into())
}
