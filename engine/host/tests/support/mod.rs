use exact_engine_host::{canonical_url, web_entry_url};
use exact_location::Refusal;
use exact_plan::Plan;

#[derive(Clone, Copy, Debug)]
pub enum Entry {
    Strict,
    Web,
}
impl Entry {
    pub fn open(self, plan: &Plan, raw: &str) -> Result<String, Refusal> {
        match self {
            Self::Strict => canonical_url(plan, Some(raw)),
            Self::Web => web_entry_url(plan, raw),
        }
    }
    pub fn expected(self, plan: &Plan, raw: &str) -> Result<String, Refusal> {
        if matches!(self, Self::Web) && raw.contains('#') {
            return exact_location::web_entry_query(raw, |_| false);
        }
        let filtered = reference(plan, raw);
        canonical_url(
            plan,
            Some(match self {
                Self::Strict => raw,
                Self::Web => &filtered,
            }),
        )
    }
    pub fn agrees(self, plan: &Plan, raw: &str, actual: &Result<String, Refusal>) -> bool {
        *actual == self.expected(plan, raw)
    }
}

// The reference preserves retained bytes and decodes names independently of location.
fn reference(plan: &Plan, raw: &str) -> String {
    let Some((path, query)) = raw.split_once('?') else {
        return raw.into();
    };
    if raw.contains('#') {
        return raw.into();
    }
    let pairs: Vec<_> = query
        .split('&')
        .filter(|pair| {
            let key = pair.split_once('=').map_or(*pair, |(key, _)| key);
            let Some(key) = decode_name(key) else {
                return false;
            };
            key.starts_with('_') || plan.query_params.iter().any(|q| plan.str(q.name) == key)
        })
        .collect();
    if pairs.is_empty() {
        path.into()
    } else {
        format!("{path}?{}", pairs.join("&"))
    }
}
fn decode_name(raw: &str) -> Option<String> {
    let mut bytes = raw.bytes();
    let mut decoded = vec![];
    while let Some(b) = bytes.next() {
        decoded.push(if b == b'%' {
            let a = char::from(bytes.next()?).to_digit(16)?;
            let b = char::from(bytes.next()?).to_digit(16)?;
            (a * 16 + b) as u8
        } else {
            if !(0x21..=0x7e).contains(&b) {
                return None;
            }
            b
        });
    }
    String::from_utf8(decoded).ok()
}

pub fn variants(plan: &Plan, raw: &str) -> [String; 9] {
    let declared = plan.query_params.first().map(|q| plan.str(q.name));
    let beside = declared.map_or(String::new(), |name| format!("{name}=storage&"));
    let append = |query: &str| {
        let separator = if raw.contains('?') && !raw.ends_with('?') {
            '&'
        } else if raw.ends_with('?') {
            '\0'
        } else {
            '?'
        };
        if separator == '\0' {
            format!("{raw}{query}")
        } else {
            format!("{raw}{separator}{query}")
        }
    };
    [
        raw.into(),
        append("campaign=tag"),
        append(&format!("campaign=tag&{}", beside.trim_end_matches('&')))
            .trim_end_matches('&')
            .into(),
        append(&format!("{beside}campaign=tag")),
        append("campaign=%ZZ"),
        append("_campaign=tag"),
        append("campaign"),
        append("%ZZ=%FF"),
        append(""),
    ]
}
