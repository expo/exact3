//! CSS `text-transform` (CSS Text 3 §2.1): the case mapping a run's string
//! takes before anything measures or paints it.
//!
//! @ref LLP 1064 D5 — applied once, where the kernel produces a paragraph's
//! runs ([`crate::arena::Arena::text_runs`]), so every measurer and every
//! painter that reads runs reads the same string. Full Unicode mappings with
//! no language tailoring, as a browser maps a page with no `lang`: `ß`
//! uppercases to `SS`, a final `Σ` lowercases to `ς`.

use crate::schema::TextTransform;
use icu_properties::{props::WordBreak, CodePointMapData};
use std::borrow::Cow;

/// The case mapping, once linked ([`link`]). Only a wasm artifact reads
/// it: every other build maps directly.
#[cfg(target_arch = "wasm32")]
static LINKED: std::sync::OnceLock<Shown> = std::sync::OnceLock::new();

/// [`TextTransform::apply_after`]'s signature.
#[cfg(target_arch = "wasm32")]
type Shown = for<'t> fn(TextTransform, &'t str, WordBoundary) -> Cow<'t, str>;

/// [`lowercase_bounded`] and [`uppercase_bounded`], once linked: the
/// roster's `toLowerCase` and `toUpperCase` reach the case tables only
/// through these pointers on the web (LLP 1088 D2).
#[cfg(target_arch = "wasm32")]
static LOWERCASE: std::sync::OnceLock<CaseMapping> = std::sync::OnceLock::new();
#[cfg(target_arch = "wasm32")]
static UPPERCASE: std::sync::OnceLock<CaseMapping> = std::sync::OnceLock::new();

/// [`lowercase_bounded`]'s and [`uppercase_bounded`]'s signature.
pub type CaseMapping = fn(&str, usize) -> Option<String>;

/// Link `text-transform`'s case mapping (LLP 1047 D2, linked by use): its
/// Unicode case and word-boundary tables are also reached by an app's
/// `<option>` labels through their runs. A web artifact links it when its
/// plan binds the row or calls `toLowerCase` or `toUpperCase` (LLP 1088 D2), and a plan that
/// does either unlinked is refused at boot (D6), so an unlinked artifact
/// never holds a transform but `none`. Native artifacts and the compiler map
/// without it.
pub fn link() {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = LINKED.set(TextTransform::apply_after);
        let _ = LOWERCASE.set(lowercase_bounded);
        let _ = UPPERCASE.set(uppercase_bounded);
    }
}

/// The roster's `toLowerCase`, once [`link`]ed on the web, directly
/// elsewhere; `None` when an artifact never linked the case tables (the
/// runner traps — the plan was refused at boot first).
pub fn linked_lowercase() -> Option<CaseMapping> {
    #[cfg(target_arch = "wasm32")]
    return LOWERCASE.get().copied();
    #[cfg(not(target_arch = "wasm32"))]
    Some(lowercase_bounded)
}

/// The roster's `toUpperCase`, linked as [`linked_lowercase`] is.
pub fn linked_uppercase() -> Option<CaseMapping> {
    #[cfg(target_arch = "wasm32")]
    return UPPERCASE.get().copied();
    #[cfg(not(target_arch = "wasm32"))]
    Some(uppercase_bounded)
}

pub use exact_stdlib::text::{lowercase_bounded, uppercase_bounded};

/// `text` as `transform` shows it in a run: [`TextTransform::apply_after`],
/// on the web once [`link`]ed.
pub fn shown(transform: TextTransform, text: &str, boundary: WordBoundary) -> Cow<'_, str> {
    if transform == TextTransform::None {
        return Cow::Borrowed(text);
    }
    #[cfg(target_arch = "wasm32")]
    return LINKED.get().map_or(Cow::Borrowed(text), |shown| {
        shown(transform, text, boundary)
    });
    #[cfg(not(target_arch = "wasm32"))]
    transform.apply_after(text, boundary)
}

impl TextTransform {
    /// `text` as this transform shows it. `before` is the paragraph's text
    /// ahead of this run, so `capitalize` sees a word split across two runs
    /// as one word.
    pub fn apply<'a>(self, text: &'a str, before: &str) -> Cow<'a, str> {
        let mut boundary = WordBoundary::default();
        boundary.push(before);
        self.apply_after(text, boundary)
    }

    pub fn apply_after(self, text: &str, boundary: WordBoundary) -> Cow<'_, str> {
        let mapped = match self {
            TextTransform::None => return Cow::Borrowed(text),
            TextTransform::Uppercase => text.to_uppercase(),
            TextTransform::Lowercase => text.to_lowercase(),
            TextTransform::Capitalize => capitalize(text, boundary),
        };
        if mapped == text {
            Cow::Borrowed(text)
        } else {
            Cow::Owned(mapped)
        }
    }
}

/// Chrome carries the last source character across runs, skipping empty
/// ones. An apostrophe joins letters within a run, but not across its end.
#[derive(Clone, Copy, Default)]
pub struct WordBoundary(Option<char>);

impl WordBoundary {
    pub fn push(&mut self, text: &str) {
        if let Some(last) = text.chars().next_back() {
            self.0 = Some(last);
        }
    }
}

/// The first letter of each word in titlecase, everything else untouched.
/// Chrome joins letters across apostrophes and `·`, but breaks at `.` and
/// `:`. Digits and `_` keep a word together; UAX #29 WB4 characters preserve
/// the preceding context within a run, including around a joiner.
fn capitalize(text: &str, boundary: WordBoundary) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut last, mut prior) = (boundary.0.filter(|c| !word_ignored(*c)), None::<char>);
    for c in text.chars() {
        if word_ignored(c) {
            out.push(c);
            continue;
        }
        let joined = match (prior, last) {
            (_, Some(l)) if word(l) => true,
            (Some(p), Some(l)) => joiner(l) && p.is_alphabetic() && c.is_alphabetic(),
            _ => false,
        };
        if c.is_alphabetic() && !joined {
            titlecase(c, &mut out);
        } else {
            out.push(c);
        }
        (prior, last) = (last, Some(c));
    }
    out
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn joiner(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}' | '\u{b7}')
}

fn word_ignored(c: char) -> bool {
    matches!(
        CodePointMapData::<WordBreak>::new().get(c),
        WordBreak::Format | WordBreak::Extend | WordBreak::ZWJ
    )
}

/// Unicode's titlecase mapping: the uppercase one, except where
/// `SpecialCasing.txt`/`UnicodeData.txt` give titlecase its own (the Latin
/// digraphs, `ß` and the ligatures, Armenian ligatures, Greek with
/// ypogegrammeni) or none at all (Georgian, whose uppercase is Mtavruli).
fn titlecase(c: char, out: &mut String) {
    let special: &str = match c {
        '\u{1c4}'..='\u{1c6}' => "\u{1c5}",
        '\u{1c7}'..='\u{1c9}' => "\u{1c8}",
        '\u{1ca}'..='\u{1cc}' => "\u{1cb}",
        '\u{1f1}'..='\u{1f3}' => "\u{1f2}",
        'ß' => "Ss",
        '\u{fb00}' => "Ff",
        '\u{fb01}' => "Fi",
        '\u{fb02}' => "Fl",
        '\u{fb03}' => "Ffi",
        '\u{fb04}' => "Ffl",
        '\u{fb05}' | '\u{fb06}' => "St",
        '\u{587}' => "\u{535}\u{582}",
        '\u{fb13}' => "\u{544}\u{576}",
        '\u{fb14}' => "\u{544}\u{565}",
        '\u{fb15}' => "\u{544}\u{56b}",
        '\u{fb16}' => "\u{54e}\u{576}",
        '\u{fb17}' => "\u{544}\u{56d}",
        '\u{1fb2}' => "\u{1fba}\u{345}",
        '\u{1fb4}' => "\u{386}\u{345}",
        '\u{1fb7}' => "\u{391}\u{342}\u{345}",
        '\u{1fc2}' => "\u{1fca}\u{345}",
        '\u{1fc4}' => "\u{389}\u{345}",
        '\u{1fc7}' => "\u{397}\u{342}\u{345}",
        '\u{1ff2}' => "\u{1ffa}\u{345}",
        '\u{1ff4}' => "\u{38f}\u{345}",
        '\u{1ff7}' => "\u{3a9}\u{342}\u{345}",
        // With ypogegrammeni: the titlecase letter is the prosgegrammeni
        // form, 8 above the small letter in each block; it maps to itself.
        '\u{1f80}'..='\u{1faf}' => {
            out.push(char::from_u32(c as u32 | 8).unwrap_or(c));
            return;
        }
        '\u{1fb3}' | '\u{1fbc}' => "\u{1fbc}",
        '\u{1fc3}' | '\u{1fcc}' => "\u{1fcc}",
        '\u{1ff3}' | '\u{1ffc}' => "\u{1ffc}",
        '\u{10d0}'..='\u{10fa}' | '\u{10fd}'..='\u{10ff}' => {
            out.push(c);
            return;
        }
        _ => {
            out.extend(c.to_uppercase());
            return;
        }
    };
    out.push_str(special);
}
