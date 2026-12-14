//! Import settings beside an asset (`art/keeper.png.import`) and the game's
//! manifest (`assets/manifest`), in the scenes' text format (LLP 1183.004 K2):
//! one setting a line, words and quoted strings, `//` to the end of a line. An
//! unknown setting is refused with the nearest known one.

use crate::Fault;
use exact_game_asset::model_picture::Encoding;
use exact_game_asset::Sampling;

/// Model-picture encodings emitted by the bake (LLP 1232.006 D1).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum PictureEncodings {
    /// Default: version-1 uncompressed RGBA8 only (byte-identical to v1 catalogues).
    #[default]
    Rgba8,
    /// One encoding for every model picture (no `EXCV1` trailer).
    Single(Encoding),
    /// Multi-variant encoding set emitted with an `EXCV1` catalogue trailer.
    Variants(Vec<Encoding>),
}

impl PictureEncodings {
    /// Returns the non-empty deduplicated list of encodings to bake, with the
    /// base catalogue encoding at index `0` (`Rgba8` when present, else the first
    /// listed encoding) and remaining variants in canonical `Encoding` order.
    pub fn resolved(&self) -> Vec<Encoding> {
        match self {
            Self::Rgba8 => vec![Encoding::Rgba8],
            Self::Single(enc) => vec![*enc],
            Self::Variants(list) => {
                let mut unique = Vec::new();
                for &enc in list {
                    if !unique.contains(&enc) {
                        unique.push(enc);
                    }
                }
                if unique.is_empty() {
                    return vec![Encoding::Rgba8];
                }
                let base = if unique.contains(&Encoding::Rgba8) {
                    Encoding::Rgba8
                } else {
                    unique[0]
                };
                let mut rest: Vec<Encoding> = unique.into_iter().filter(|&e| e != base).collect();
                rest.sort_unstable();
                let mut out = Vec::with_capacity(1 + rest.len());
                out.push(base);
                out.extend(rest);
                out
            }
        }
    }
}

/// What a picture's or a sound's settings say; what they leave unsaid takes
/// the kind's and the manifest's default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Settings {
    pub grid: Option<[u32; 2]>,
    /// Each named rectangle: its name, x, y, width, height and pivot.
    pub rects: Vec<(String, [u32; 4], [i32; 2])>,
    /// JSON array export and shared animation timeline.
    pub aseprite: Option<(String, String)>,
    pub filter: Option<Sampling>,
    /// `tiles` or `glyphs`: the picture is its producer's own texture.
    pub whole: Option<&'static str>,
    /// `keepers N`: the producers that keep a picture kept whole, each in an
    /// array of its own; one unless stated.
    pub keepers: Option<u32>,
    pub group: Option<String>,
    /// The line that requests packed samples, for a refusal beside a non-WAV.
    pub pack_pcm: Option<u32>,
}

pub const SETTINGS: [&str; 9] = [
    "grid", "rect", "filter", "tiles", "glyphs", "keepers", "group", "aseprite", "pack-pcm",
];

/// The game's manifest: a layer's size, the default sampling, the layers each
/// array holds (by default, every group's at once), the most layers any target
/// allows, and the delivered budgets, the whole's and each group's.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Manifest {
    pub layer: u32,
    pub filter: Sampling,
    pub pool: Option<u32>,
    pub limit: u32,
    pub delivered: Option<u64>,
    pub groups: Vec<(String, u64)>,
    pub model_pictures: PictureEncodings,
}

pub const MANIFEST: [&str; 6] = ["layer", "filter", "pool", "limit", "delivered", "pictures"];

impl Default for Manifest {
    /// A 1,024-pixel layer, linear sampling, and 256 layers: the layer limit
    /// every adapter the engine runs on allows.
    fn default() -> Manifest {
        Manifest {
            layer: 1024,
            filter: Sampling::Linear,
            pool: None,
            limit: 256,
            delivered: None,
            groups: Vec::new(),
            model_pictures: PictureEncodings::Rgba8,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
}

/// A line's number and its tokens.
type Line = (u32, Vec<Tok>);

/// Each nonempty line.
fn lines(text: &str) -> Result<Vec<Line>, (u32, Fault)> {
    let mut out = Vec::new();
    for (n, line) in (1..).zip(text.lines()) {
        let (mut toks, mut chars) = (Vec::new(), line.chars().peekable());
        while let Some(c) = chars.next() {
            match c {
                ' ' | '\t' | '\r' => {}
                '/' if chars.peek() == Some(&'/') => break,
                '"' => {
                    let mut s = String::new();
                    loop {
                        match (chars.next(), chars.peek()) {
                            (Some('"'), _) => break,
                            (Some('\\'), Some('"' | '\\')) => s.extend(chars.next()),
                            (Some(c), _) => s.push(c),
                            (None, _) => return Err((n, syntax("a string with no closing `\"`"))),
                        }
                    }
                    toks.push(Tok::Str(s));
                }
                c if c.is_alphanumeric() || "_.-".contains(c) => {
                    let mut w = c.to_string();
                    while let Some(c) = chars.next_if(|c| c.is_alphanumeric() || "_.-".contains(*c))
                    {
                        w.push(c);
                    }
                    toks.push(Tok::Word(w));
                }
                c => return Err((n, syntax(&format!("`{c}`")))),
            }
        }
        if !toks.is_empty() {
            out.push((n, toks));
        }
    }
    Ok(out)
}

fn syntax(found: &str) -> Fault {
    let fix = "write one setting a line: a word, then its numbers, words or quoted strings";
    Fault::new("A-syntax", format!("{found} is not allowed here"), fix)
}

/// The numbers of a setting written `shape`, refused unless they are as many as
/// one of `counts`.
fn args(line: &[Tok], shape: &str, counts: &[usize]) -> Result<Vec<i64>, Fault> {
    let wrong = || {
        let fix = format!("write `{shape}`");
        Fault::new(
            "A-setting",
            format!("`{shape}` is not written as its form"),
            &fix,
        )
    };
    let mut out = Vec::new();
    for t in line {
        match t {
            Tok::Word(w) if w == "pivot" => {}
            Tok::Word(w) => out.push(w.parse::<i64>().map_err(|_| wrong())?),
            Tok::Str(_) => return Err(wrong()),
        }
    }
    counts.contains(&out.len()).then_some(out).ok_or_else(wrong)
}

fn unsigned(v: i64) -> Result<u32, Fault> {
    let fix = "write a whole number from 0 to 4294967295";
    u32::try_from(v).map_err(|_| Fault::new("A-setting", format!("`{v}` is out of range"), fix))
}

fn unknown(word: &str, known: &[&str]) -> Fault {
    let near = crate::nearest(word, known.iter().copied());
    let fix = format!("write one of {}", known.join(", "));
    Fault::new("A-setting", format!("`{word}` is not a setting"), &fix).nearest(near)
}

fn filter(line: &[Tok]) -> Result<Sampling, Fault> {
    match line {
        [Tok::Word(w)] if w == "nearest" => Ok(Sampling::Nearest),
        [Tok::Word(w)] if w == "linear" => Ok(Sampling::Linear),
        _ => Err(Fault::new(
            "A-setting",
            "`filter` takes `nearest` or `linear`".into(),
            "write `filter nearest` or `filter linear`",
        )),
    }
}

fn picture_encodings(line: &[Tok]) -> Result<PictureEncodings, Fault> {
    let wrong = || {
        Fault::new(
            "A-setting",
            "`pictures` takes one or more of `rgba8`, `astc4x4`, `astc8x8`, `bc7`".into(),
            "write e.g. `pictures astc4x4 bc7 rgba8`",
        )
    };
    if line.is_empty() {
        return Err(wrong());
    }
    let mut list = Vec::with_capacity(line.len());
    for tok in line {
        let Tok::Word(w) = tok else {
            return Err(wrong());
        };
        let enc = match w.as_str() {
            "rgba8" => Encoding::Rgba8,
            "astc4x4" => Encoding::Astc4x4,
            "astc8x8" => Encoding::Astc8x8,
            "bc7" => Encoding::Bc7,
            _ => return Err(wrong()),
        };
        if !list.contains(&enc) {
            list.push(enc);
        }
    }
    Ok(match list.as_slice() {
        [Encoding::Rgba8] => PictureEncodings::Rgba8,
        [single] => PictureEncodings::Single(*single),
        _ => PictureEncodings::Variants(list),
    })
}

/// An asset's settings, or each line's refusal.
pub fn settings(text: &str) -> Result<Settings, Vec<(u32, Fault)>> {
    let mut s = Settings::default();
    let mut faults = Vec::new();
    let mut keepers = 0;
    for (n, line) in lines(text).map_err(|f| vec![f])? {
        let got = match (&line[0], &line[1..]) {
            (Tok::Word(w), [Tok::Str(file), Tok::Word(t), Tok::Str(group)])
                if w == "aseprite" && t == "timeline" && !file.is_empty() && !group.is_empty() =>
            {
                if s.aseprite.is_some() {
                    Err(Fault::new(
                        "A-setting",
                        "duplicate Aseprite export".into(),
                        "select one export per picture",
                    ))
                } else {
                    s.aseprite = Some((file.clone(), group.clone()));
                    Ok(())
                }
            }
            (Tok::Word(w), _) if w == "aseprite" => Err(Fault::new(
                "A-setting",
                "invalid Aseprite setting".into(),
                "write aseprite \"body.json\" timeline \"hero\"",
            )),
            (Tok::Word(w), rest) if w == "grid" => {
                args(rest, "grid COLUMNS ROWS", &[2]).and_then(|a| {
                    s.grid = Some([unsigned(a[0])?, unsigned(a[1])?]);
                    Ok(())
                })
            }
            (Tok::Word(w), [Tok::Str(name), rest @ ..]) if w == "rect" => {
                args(rest, "rect \"NAME\" X Y W H pivot PX PY", &[4, 6]).and_then(|a| {
                    let r = [
                        unsigned(a[0])?,
                        unsigned(a[1])?,
                        unsigned(a[2])?,
                        unsigned(a[3])?,
                    ];
                    let pivot = match a.len() {
                        6 => [a[4], a[5]].map(|v| v.clamp(i32::MIN.into(), i32::MAX.into()) as i32),
                        _ => [(r[2] / 2) as i32, (r[3] / 2) as i32],
                    };
                    s.rects.push((name.clone(), r, pivot));
                    Ok(())
                })
            }
            (Tok::Word(w), rest) if w == "filter" => filter(rest).map(|f| s.filter = Some(f)),
            (Tok::Word(w), []) if w == "tiles" || w == "glyphs" => {
                s.whole = SETTINGS.iter().copied().find(|k| k == w);
                Ok(())
            }
            (Tok::Word(w), [Tok::Str(g)]) if w == "group" => {
                s.group = Some(g.clone());
                Ok(())
            }
            (Tok::Word(w), []) if w == "pack-pcm" && s.pack_pcm.is_none() => {
                s.pack_pcm = Some(n);
                Ok(())
            }
            (Tok::Word(w), _) if w == "pack-pcm" => Err(Fault::new(
                "A-setting",
                "duplicate or malformed `pack-pcm`".into(),
                "write `pack-pcm` once on a line of its own",
            )),
            (Tok::Word(w), rest) if w == "keepers" => args(rest, "keepers N", &[1]).and_then(|a| {
                let most = exact_game_asset::KEPT.len() as i64;
                if !(1..=most).contains(&a[0]) {
                    let fix = format!(
                        "write a count from 1 to {most}: the arrays a renderer keeps pictures in"
                    );
                    return Err(Fault::new(
                        "A-setting",
                        format!("`keepers {}` is out of range", a[0]),
                        &fix,
                    ));
                }
                s.keepers = Some(a[0] as u32);
                keepers = n;
                Ok(())
            }),
            (Tok::Word(w), _) if SETTINGS.contains(&w.as_str()) => {
                let fix = "see the settings' forms: `grid 4 2`, `rect \"idle\" 0 0 32 48 pivot 16 44`, `filter linear`, `tiles`, `glyphs`, `keepers 2`, `group \"camp\"`";
                Err(Fault::new(
                    "A-setting",
                    format!("`{w}` is not written as its form"),
                    fix,
                ))
            }
            (Tok::Word(w), _) => Err(unknown(w, &SETTINGS)),
            (Tok::Str(_), _) => Err(syntax("a string")),
        };
        if let Err(f) = got {
            faults.push((n, f));
        }
    }
    if s.keepers.is_some() && s.whole.is_none() {
        let fix = "write `tiles` or `glyphs` beside it, or no `keepers`: a picture in an array is kept once whoever draws it";
        let message =
            "`keepers` counts the producers that keep a picture whole, and this one is not".into();
        faults.push((keepers, Fault::new("A-setting", message, fix)));
    }
    faults.is_empty().then_some(s).ok_or(faults)
}

/// The game's manifest, or each line's refusal.
pub fn manifest(text: &str) -> Result<Manifest, Vec<(u32, Fault)>> {
    let mut m = Manifest::default();
    let mut faults = Vec::new();
    for (n, line) in lines(text).map_err(|f| vec![f])? {
        let one = |shape| args(&line[1..], shape, &[1]).and_then(|a| unsigned(a[0]));
        let got = match &line[0] {
            Tok::Word(w) if w == "layer" => one("layer SIZE").map(|v| m.layer = v),
            Tok::Word(w) if w == "pool" => one("pool LAYERS").map(|v| m.pool = Some(v)),
            Tok::Word(w) if w == "limit" => one("limit LAYERS").map(|v| m.limit = v),
            Tok::Word(w) if w == "filter" => filter(&line[1..]).map(|f| m.filter = f),
            Tok::Word(w) if w == "delivered" => match &line[1..] {
                [Tok::Str(g), rest @ ..] => args(rest, "delivered \"GROUP\" BYTES", &[1])
                    .map(|a| m.groups.push((g.clone(), a[0].max(0) as u64))),
                rest => args(rest, "delivered BYTES", &[1])
                    .map(|a| m.delivered = Some(a[0].max(0) as u64)),
            },
            Tok::Word(w) if w == "pictures" => {
                picture_encodings(&line[1..]).map(|p| m.model_pictures = p)
            }
            Tok::Word(w) => Err(unknown(w, &MANIFEST)),
            Tok::Str(_) => Err(syntax("a string")),
        };
        if let Err(f) = got {
            faults.push((n, f));
        }
    }
    if m.layer == 0 || m.layer > 16_384 {
        let fix = "write `layer 1024`, or another size from 1 to 16384";
        faults.push((
            0,
            Fault::new("A-setting", format!("a layer of {} pixels", m.layer), fix),
        ));
    }
    faults.is_empty().then_some(m).ok_or(faults)
}
