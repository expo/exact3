//! Pure CSS `corner-shape` and `-exact-continuous` grammar (LLP 1210.000 D1).

#[cfg(target_arch = "wasm32")]
static LINKED: std::sync::OnceLock<fn(&str) -> Option<CornerShape>> = std::sync::OnceLock::new();

/// Link the corner grammar on wasm (LLP 1047 D2). Native hosts parse directly.
pub fn link() {
    #[cfg(target_arch = "wasm32")]
    let _ = LINKED.set(|css| CornerShape::check(css).ok());
}

/// One corner's shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Corner {
    /// `superellipse(K)`; the keywords are values of K.
    Superellipse(f32),
    /// `-exact-continuous`.
    AppleContinuous,
}

const ROUND: Corner = Corner::Superellipse(1.0);

/// The row: top-left, top-right, bottom-right, bottom-left, as CSS orders
/// the shorthand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CornerShape(pub [Corner; 4]);

impl Default for CornerShape {
    fn default() -> Self {
        Self([ROUND; 4])
    }
}

/// The keywords, each with its kind (LLP 1081 D8): CSS's, as values of K,
/// and the one Exact adds.
pub const KEYWORDS: [(&str, Corner, &str); 7] = [
    ("round", Corner::Superellipse(1.0), "css CSS Borders 4"),
    ("squircle", Corner::Superellipse(2.0), "css CSS Borders 4"),
    ("bevel", Corner::Superellipse(0.0), "css CSS Borders 4"),
    ("scoop", Corner::Superellipse(-1.0), "css CSS Borders 4"),
    (
        "square",
        Corner::Superellipse(f32::INFINITY),
        "css CSS Borders 4",
    ),
    (
        "notch",
        Corner::Superellipse(f32::NEG_INFINITY),
        "css CSS Borders 4",
    ),
    (
        "-exact-continuous",
        Corner::AppleContinuous,
        "exact LLP 1077",
    ),
];

/// Apple's curve reaches this many radii along each side from the corner.
pub const APPLE_EXTENT: f32 = 1.528_664_8;

/// The web's stand-in for `-exact-continuous`: `superellipse(K)` with the
/// radius scaled. The worst distance from Apple's curve is 3% of the radius
/// (0.5 pt at 16 pt), declared in LLP 1001.
pub const APPLE_ON_THE_WEB: (f32, f32) = (1.6, 1.52);

impl CornerShape {
    /// The row's parse, as every codec's: `None` for anything not drawn.
    pub fn parse(css: &str) -> Option<Self> {
        #[cfg(target_arch = "wasm32")]
        return LINKED.get().and_then(|parse| parse(css));
        #[cfg(not(target_arch = "wasm32"))]
        Self::check(css).ok()
    }

    /// One to four corner values, expanded as `border-radius` expands.
    pub fn check(css: &str) -> Result<Self, &'static str> {
        let mut values = Vec::new();
        let mut rest = css.trim();
        while !rest.is_empty() {
            let (word, after) = match rest.find('(') {
                Some(open) if !rest[..open].contains(char::is_whitespace) => {
                    let close = rest.find(')').ok_or("superellipse( needs its )")?;
                    (&rest[..=close], &rest[close + 1..])
                }
                _ => rest.split_at(rest.find(char::is_whitespace).unwrap_or(rest.len())),
            };
            values.push(corner(word)?);
            rest = after.trim_start();
        }
        let [tl, tr, br, bl] = match values[..] {
            [a] => [a, a, a, a],
            [a, b] => [a, b, a, b],
            [a, b, c] => [a, b, c, b],
            [a, b, c, d] => [a, b, c, d],
            _ => return Err("one to four corner shapes"),
        };
        Ok(Self([tl, tr, br, bl]))
    }

    /// Canonical CSS, also the wire form: one value when all four agree.
    pub fn css(&self) -> String {
        let one = |c: Corner| match KEYWORDS.iter().find(|(_, v, _)| *v == c) {
            Some((name, ..)) => (*name).to_string(),
            None => match c {
                Corner::Superellipse(k) => {
                    exact_num::text!("superellipse({})", exact_num::Shortest32(k))
                }
                Corner::AppleContinuous => unreachable!("a keyword"),
            },
        };
        let [a, b, c, d] = self.0;
        if a == b && b == c && c == d {
            return one(a);
        }
        [a, b, c, d].map(one).join(" ")
    }

    /// Whether every corner is `round`: the hosts' arc path applies.
    pub fn is_round(&self) -> bool {
        self.0.iter().all(|c| *c == ROUND)
    }

    /// Whether every corner is `-exact-continuous`.
    pub fn is_apple_continuous(&self) -> bool {
        self.0.iter().all(|c| *c == Corner::AppleContinuous)
    }
}

fn corner(word: &str) -> Result<Corner, &'static str> {
    if let Some((_, c, _)) = KEYWORDS
        .iter()
        .find(|(name, ..)| word.eq_ignore_ascii_case(name))
    {
        return Ok(*c);
    }
    let lower = word.to_ascii_lowercase();
    let arg = lower
        .strip_prefix("superellipse(")
        .and_then(|a| a.strip_suffix(')'))
        .ok_or("round, squircle, square, bevel, scoop, notch, superellipse(<number>) or -exact-continuous")?
        .trim();
    let k = match arg {
        "infinity" => f32::INFINITY,
        "-infinity" => f32::NEG_INFINITY,
        // Through exact-num, never `str::parse`: std's float reader (its
        // tables) would ride every web core, since every style write can
        // reach this check.
        n => exact_num::parse_f32(n)
            .ok()
            .filter(|k| k.is_finite())
            .ok_or("superellipse() takes a number, infinity or -infinity")?,
    };
    Ok(Corner::Superellipse(k))
}
