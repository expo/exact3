//! The checker (LLP 1121 D3–D5, D7): names, kinds, ranges, cycles, the
//! mode key, the `under scheme=dark` rules and completeness, folding every
//! token for every full app tuple as it goes.

mod fold_tokens;
#[cfg(test)]
mod influence_tests;
mod inherit;
mod pairs;
mod scope;

use crate::bound::Walk;
use crate::fold::{self, FoldError, Folded, Half, Named, Names};
use crate::measure::{self, Kind, Length, Value};
use crate::syntax::{role_spelling, At, Design, DialKind, Token};
use crate::{css, Diagnostic, Vocab};
use exact_color::Rgba8;
use scope::Scope;
use std::collections::{BTreeSet, HashMap, HashSet};

/// A design's tuples are capped (LLP 1121 D5).
pub const MAX_TUPLES: usize = 64;

/// A checked token: its values, one per full app tuple.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    /// The token's name as the design writes it, or the role it overrides
    /// as a row writes it (`-exact-secondary-label`, `Canvas`).
    pub name: String,
    /// The role it overrides, by the schema's name, if it does.
    pub role: Option<String>,
    /// Its kind (D3): written, or inferred from its value.
    pub kind: Kind,
    /// Its value for each full app tuple, in tuple order.
    pub values: Vec<Value>,
    /// The dials it depends on, in declaration order.
    pub dials: Vec<String>,
    /// The dials its own values name, in declaration order: what it reads
    /// itself, where `dials` is every dial its value moves with, through
    /// the tokens it names too.
    pub reads: Vec<String>,
    /// The tokens its values name, the default's and every `when` line's,
    /// by their names here, in declaration order.
    pub names: Vec<String>,
    /// The base names its own values read unset, bare (a length, a type's
    /// size), the default's and every `when` line's, a value no tuple
    /// selects included, first time each (stage 11 D's `bases`).
    pub bases: Vec<String>,
    /// What its value names in each full app tuple, as it folds there
    /// (stage 13 D4, `explain`'s `bases_by_tuple`), in a [`crate::traced`] check;
    /// empty when no value names anything, and in any other check.
    pub by_tuple: crate::ByTuple,
    /// Marked `scheme=fixed`: one colour in every scheme by design, which the
    /// one-scheme warning leaves alone.
    pub fixed: bool,
    /// What it is drawn on (`pair=`, D3): colour tokens by their names here,
    /// or roles by their rows, in the order written.
    pub pairs: Vec<String>,
}

/// A dial's folded default.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DialValue {
    Inherited(DialKind),
    Color(Folded),
    Number(f64),
    Length(f64),
}

struct Checker<'a> {
    inherited: bool,
    design: &'a Design,
    errors: Vec<Diagnostic>,
    /// Token index by every name it answers to.
    names: HashMap<String, usize>,
    /// Role by every spelling a value may use, to the row's spelling.
    roles: HashMap<String, (String, String)>,
    dials: HashMap<&'a str, (usize, DialValue)>,
    /// Axis index and value index by name.
    axes: HashMap<&'a str, (usize, HashMap<&'a str, usize>)>,
    radix: Vec<usize>,
    /// Each tuple's [`Checker::digits`], made once: axes are many where each
    /// has one value.
    table: Vec<std::rc::Rc<[usize]>>,
    /// Folded (token, tuple), or `None` when it refused.
    memo: HashMap<(usize, usize), Option<Value>>,
    /// Per token, its kind: written, or inferred from its value.
    kinds: Vec<Kind>,
    /// Whether a word is a named length the kernel reads (a text style,
    /// `-exact-hairline`).
    named_length: &'a dyn Fn(&str) -> bool,
    /// The vocabulary's base names (`Vocab::bases`).
    bases: &'a [String],
    used: Vec<BTreeSet<usize>>,
    /// Per token, the tokens its values named as they folded.
    refs: Vec<BTreeSet<usize>>,
    /// Per token, the unset base names its values read, in fold order.
    based: Vec<Vec<String>>,
    /// Each token's dials its own values name, by index.
    reads: Vec<BTreeSet<usize>>,
    stack: Vec<usize>,
    /// Whether it records [`Checked::by_tuple`] ([`crate::traced`]).
    traced: bool,
    /// The tuple each frame of `stack` folds a token's value at, `None`
    /// where it checks a value no tuple selects (`unselected`), or where
    /// it records none.
    at: Vec<Option<usize>>,
    /// Per token and tuple, the tokens and unset base names its value
    /// there named as it folded ([`Checked::by_tuple`]).
    tuple_refs: HashMap<(usize, usize), (Vec<u32>, Vec<String>)>,
    /// The icons' names (D10), each a row's `symbol:`, no value's.
    icons: HashSet<&'a str>,
    /// Tokens refused as declared, which are not folded.
    refused: Vec<bool>,
    /// Names of refused tokens and dials: a use says nothing more.
    refused_names: HashSet<String>,
    /// Per token, the values (`None` the default, else a `when`) some
    /// tuple selected.
    selected: Vec<BTreeSet<Option<usize>>>,
    selected_by_tuple: HashMap<(usize, usize), [Option<usize>; 2]>,
}

/// The checked tokens, the tuple count and the dials' values, or the diagnostics.
type CheckResult = Result<(Vec<Checked>, usize, Vec<DialValue>), (Vec<Diagnostic>, Vec<Kind>)>;

/// Check `design` against the schema's vocabulary.
pub(crate) fn check(design: &Design, vocab: &Vocab) -> CheckResult {
    // A base name the design leaves unset, bare, is a named length too:
    // kept as written, each host's (stage 11 B). One the design sets is its
    // token, folded as any is, so its value wins everywhere and its edits
    // re-fold what reads it.
    let unset_bases: Vec<&str> = vocab
        .bases
        .iter()
        .map(String::as_str)
        .filter(|b| !design.tokens.iter().any(|t| t.name.value == *b))
        .collect();
    let unset = |w: &str| unset_bases.contains(&w);
    let named_length = |w: &str| {
        vocab
            .named_lengths
            .iter()
            .any(|n| n.eq_ignore_ascii_case(w))
            || unset(w)
    };
    let mut c = Checker {
        inherited: false,
        traced: crate::trace::on(),
        design,
        errors: Vec::new(),
        names: HashMap::new(),
        roles: HashMap::new(),
        dials: HashMap::new(),
        axes: HashMap::new(),
        radix: Vec::new(),
        table: Vec::new(),
        memo: HashMap::new(),
        kinds: vec![Kind::Color; design.tokens.len()],
        named_length: &named_length,
        bases: &vocab.bases,
        used: vec![BTreeSet::new(); design.tokens.len()],
        refs: vec![BTreeSet::new(); design.tokens.len()],
        based: vec![Vec::new(); design.tokens.len()],
        reads: vec![BTreeSet::new(); design.tokens.len()],
        stack: Vec::new(),
        at: Vec::new(),
        tuple_refs: HashMap::new(),
        icons: design.icons.iter().map(|i| i.name.value.as_str()).collect(),
        refused: vec![false; design.tokens.len()],
        refused_names: HashSet::new(),
        selected: vec![BTreeSet::new(); design.tokens.len()],
        selected_by_tuple: HashMap::new(),
    };
    for r in &vocab.roles {
        let row = if r.system {
            r.name.clone()
        } else {
            format!("-exact-{}", r.name)
        };
        c.roles
            .insert(row.to_ascii_lowercase(), (r.name.clone(), row));
    }
    let tuples = c.axes();
    c.dials();
    c.declare();
    // A chain of names past the bound, met inferring kinds: refused there,
    // and nothing folded (each fold would follow it again).
    if let Some(i) = c.kinds() {
        let (id, why) = crate::bound::too_deep();
        c.at(&design.tokens[i].name, id, why);
        let kinds = c.kinds.clone();
        return Err((c.finish(), kinds));
    }
    let Some(tuples) = tuples else {
        let kinds = c.kinds.clone();
        return Err((c.finish(), kinds));
    };
    let mut out = Vec::new();
    for (i, t) in design.tokens.iter().enumerate() {
        c.whens(t);
        if c.refused[i] {
            continue;
        }
        let mut values = Vec::new();
        for tuple in 0..tuples {
            if let Some(v) = c.value(i, tuple) {
                values.push(v);
            }
        }
        c.unselected(i);
        let fixed = c.scheme(t, &values);
        let pairs = c.pairs(i, t);
        let role = c.role_key(&t.name.value).map(|(name, _)| name);
        out.push((
            i,
            Checked {
                name: c
                    .role_key(&t.name.value)
                    .map_or(t.name.value.clone(), |(_, row)| row),
                role,
                kind: c.kinds[i],
                values,
                dials: Vec::new(),
                reads: Vec::new(),
                names: Vec::new(),
                bases: Vec::new(),
                by_tuple: crate::ByTuple::default(),
                fixed,
                pairs,
            },
        ));
    }
    // Influence needs every token folded; with refusals there is no
    // completeness to judge, so forma-dial-inert waits for them.
    let judged = c.errors.is_empty();
    if judged {
        c.influence(tuples);
    }
    let out: Vec<Checked> = out
        .into_iter()
        .map(|(i, mut token)| {
            token.dials = c.used[i]
                .iter()
                .map(|&d| design.dials[d].name.value.clone())
                .collect();
            token.reads = c.reads[i]
                .iter()
                .map(|&d| design.dials[d].name.value.clone())
                .collect();
            token.bases = c.based[i].clone();
            // (none for a token whose values name nothing, most of a large
            // import; each distinct reading once, a tuple its index)
            if c.traced && (!c.refs[i].is_empty() || !c.based[i].is_empty()) {
                let none = (Vec::new(), Vec::new());
                for t in 0..tuples {
                    let read = c.tuple_refs.get(&(i, t)).unwrap_or(&none);
                    let at = match token.by_tuple.reads.iter().position(|r| r == read) {
                        Some(at) => at,
                        None => {
                            token.by_tuple.reads.push(read.clone());
                            token.by_tuple.reads.len() - 1
                        }
                    };
                    token.by_tuple.at.push(at as u8);
                }
            }
            if c.traced {
                token.by_tuple.selected = (0..tuples)
                    .map(|t| {
                        c.selected_by_tuple
                            .get(&(i, t))
                            .copied()
                            .unwrap_or([None, None])
                    })
                    .collect();
            }
            token.names = c.refs[i]
                .iter()
                .map(|&j| {
                    let name = &design.tokens[j].name.value;
                    c.role_key(name).map_or(name.clone(), |(_, row)| row)
                })
                .collect();
            token
        })
        .collect();
    if judged {
        c.completeness();
    }
    c.exports();
    let dials = design
        .dials
        .iter()
        .map(|d| c.dials.get(d.name.value.as_str()).map(|(_, v)| v.clone()))
        .collect::<Option<Vec<_>>>();
    // A refusal carries each token's kind, written or inferred, so the
    // caller can say what else is wrong (`forma-base-kind`).
    let kinds = c.kinds.clone();
    let errors = c.finish();
    match dials {
        Some(dials) if errors.is_empty() => Ok((out, tuples, dials)),
        _ => Err((errors, kinds)),
    }
}

impl<'a> Checker<'a> {
    /// Note unset base name `name` on the token folding at its tuple
    /// ([`Checked::by_tuple`]), where it folds at one.
    fn note_base(&mut self, name: &str) {
        if let (Some(&i), Some(&Some(t))) = (self.stack.last(), self.at.last()) {
            let bases = &mut self.tuple_refs.entry((i, t)).or_default().1;
            if !bases.iter().any(|b| b == name) {
                bases.push(name.to_string());
            }
        }
    }

    /// Whether `t` is marked `scheme=fixed`, refusing the mark on a token
    /// whose value differs between the schemes in some tuple (a pair with two
    /// sides, a role or a platform colour, which follow the scheme) and any
    /// other `scheme=` word.
    fn scheme(&mut self, t: &Token, values: &[Value]) -> bool {
        let words: Vec<&String> = t
            .meta
            .iter()
            .filter(|(k, _)| k == "scheme")
            .map(|(_, v)| v)
            .collect();
        let Some(&word) = words.first() else {
            return false;
        };
        let (line, col) = (t.name.line, t.name.col);
        if words.len() > 1 {
            self.errors.push(Diagnostic::new(
                "forma-scheme-fixed",
                format!(
                    "`{}` says `scheme=` more than once: write `scheme=fixed` once",
                    t.name.value
                ),
                line,
                col,
            ));
            return false;
        }
        if word != "fixed" {
            self.errors.push(Diagnostic::new(
                "forma-scheme-fixed",
                format!("`scheme={word}`: the one mark is `scheme=fixed`, a token one colour in every scheme"),
                line,
                col,
            ));
            return false;
        }
        if values.iter().any(|v| v.color().is_none()) {
            self.errors.push(Diagnostic::new(
                "forma-scheme-fixed",
                format!(
                    "`{}` is a {}: `scheme=fixed` marks a colour",
                    t.name.value,
                    values[0].kind().name()
                ),
                line,
                col,
            ));
            return false;
        }
        let differs = values.iter().filter_map(Value::color).any(|v| match v {
            Folded::One(_) => false,
            Folded::Pair(light, dark) => !same(*light, *dark),
            Folded::Host(_) => true,
        });
        if differs {
            self.errors.push(Diagnostic::new(
                "forma-scheme-fixed",
                format!("`{}` is marked `scheme=fixed` but its value differs between light and dark: drop the mark, or give it one colour", t.name.value),
                line,
                col,
            ));
            return false;
        }
        true
    }

    fn finish(mut self) -> Vec<Diagnostic> {
        self.errors
            .sort_by(|a, b| (a.line, a.col, a.id).cmp(&(b.line, b.col, b.id)));
        self.errors.dedup();
        self.errors
    }

    fn at<T>(&mut self, at: &At<T>, id: &'static str, message: impl Into<String>) {
        self.errors
            .push(Diagnostic::new(id, message, at.line, at.col));
    }

    /// The role a token's key overrides: its schema name and its row
    /// spelling. `-exact-secondary-label`, LLP 1095 D4's bare
    /// `secondary-label`, or a CSS system colour's name.
    fn role_key(&self, key: &str) -> Option<(String, String)> {
        let lower = key.to_ascii_lowercase();
        if let Some(r) = self.roles.get(&lower) {
            return Some(r.clone());
        }
        if role_spelling(key).is_some() {
            return None;
        }
        self.roles.get(&format!("-exact-{lower}")).cloned()
    }

    /// Whether a token or dial may take `name`: not a CSS colour keyword,
    /// a CSS-wide keyword, or a word CSS's colour functions read.
    fn reserved(name: &str) -> bool {
        matches!(
            name.to_ascii_lowercase().as_str(),
            "none"
                | "from"
                | "in"
                | "alpha"
                | "transparent"
                | "currentcolor"
                | "inherit"
                | "initial"
                | "unset"
                | "revert"
                | "revert-layer"
        ) || exact_color::parse(name).is_some()
    }

    fn axes(&mut self) -> Option<usize> {
        let design = self.design;
        let mut tuples = 1usize;
        for (i, axis) in design.axes.iter().enumerate() {
            if matches!(
                axis.name.value.as_str(),
                "scheme" | "contrast" | "color-scheme"
            ) {
                self.at(&axis.name, "forma-axis-host", format!("`{}` is the host's trait, not an app axis: a token varies by it through `light-dark()` or a role (D5)", axis.name.value));
            }
            let mut values = HashMap::new();
            for (j, v) in axis.values.iter().enumerate() {
                if values.insert(v.as_str(), j).is_some() {
                    self.at(
                        &axis.name,
                        "forma-duplicate",
                        format!("`{}` lists `{v}` twice", axis.name.value),
                    );
                }
            }
            if self
                .axes
                .insert(axis.name.value.as_str(), (i, values))
                .is_some()
            {
                self.at(
                    &axis.name,
                    "forma-duplicate",
                    format!("a second axis `{}`", axis.name.value),
                );
            }
            tuples = tuples.saturating_mul(axis.values.len());
            self.radix.push(axis.values.len());
        }
        if tuples > MAX_TUPLES {
            let named: Vec<String> = design
                .axes
                .iter()
                .map(|a| format!("{} ({})", a.name.value, a.values.len()))
                .collect();
            let first = &design.axes[0].name;
            self.at(
                first,
                "forma-tuples",
                format!(
                    "the axes {} make {tuples} tuples; a design has at most {MAX_TUPLES}",
                    named.join(" × ")
                ),
            );
            return None;
        }
        self.table = (0..tuples).map(|n| self.digits_of(n).into()).collect();
        Some(tuples)
    }

    fn dials(&mut self) {
        let design = self.design;
        for (i, d) in design.dials.iter().enumerate() {
            self.refused_names.insert(d.name.value.clone());
            if Self::reserved(&d.name.value) {
                self.at(
                    &d.name,
                    "forma-name-reserved",
                    format!("`{}` is a CSS word; name the dial otherwise", d.name.value),
                );
                continue;
            }
            let value = if d.value.value.trim() == "inherit" {
                DialValue::Inherited(d.kind)
            } else {
                match d.kind {
                    DialKind::Color => {
                        let folded = css::parse(&d.value.value)
                            .map_err(|m| FoldError {
                                id: css::refusal_id(&d.value.value, &m),
                                message: m,
                            })
                            .and_then(|items| {
                                fold::color(&items, &mut Literal { roles: &self.roles })
                            });
                        match folded {
                            Ok(Folded::Host(h)) => {
                                let what = Folded::Host(h).css();
                                self.at(
                                    &d.value,
                                    "forma-dial",
                                    format!(
                                    "`{what}` is the host's; a dial is a colour the design sets"
                                ),
                                );
                                continue;
                            }
                            Ok(f) => DialValue::Color(f),
                            Err(e) => {
                                self.at(&d.value, e.id, e.message);
                                continue;
                            }
                        }
                    }
                    kind => match number(&d.value.value, kind) {
                        Some(n) if kind == DialKind::Number => DialValue::Number(n),
                        Some(n) => DialValue::Length(n),
                        None => {
                            let shape = if kind == DialKind::Number {
                                "a number"
                            } else {
                                "a length in px"
                            };
                            self.at(
                                &d.value,
                                "forma-dial",
                                format!(
                                    "`{}`: a {} dial's value is {shape}",
                                    d.value.value,
                                    kind.name()
                                ),
                            );
                            continue;
                        }
                    },
                }
            };
            match (&d.range, &value) {
                (Some(_), DialValue::Color(_)) => {
                    self.at(&d.name, "forma-dial-range", "a colour dial has no range");
                    continue;
                }
                (None, DialValue::Number(_) | DialValue::Length(_)) => {
                    self.at(
                        &d.name,
                        "forma-dial-range",
                        format!(
                            "a {} dial has a closed range: `in low..high`",
                            d.kind.name()
                        ),
                    );
                    continue;
                }
                (Some((lo, hi)), DialValue::Number(v) | DialValue::Length(v)) => {
                    match (number(lo, d.kind), number(hi, d.kind)) {
                        (Some(lo), Some(hi)) if lo <= hi => {
                            if !(lo..=hi).contains(v) {
                                self.at(&d.value, "forma-dial-range", format!("`{}` is outside `{}`'s range; a value out of range is refused, not clamped", d.value.value, d.name.value));
                                continue;
                            }
                        }
                        _ => {
                            self.at(
                                &d.name,
                                "forma-dial-range",
                                format!(
                                    "`in {lo}..{hi}`: a range is two {}s, low first",
                                    if d.kind == DialKind::Number {
                                        "number"
                                    } else {
                                        "px length"
                                    }
                                ),
                            );
                            continue;
                        }
                    }
                }
                _ => {}
            }
            self.inherited |= matches!(value, DialValue::Inherited(_));
            self.refused_names.remove(&d.name.value);
            if self
                .dials
                .insert(d.name.value.as_str(), (i, value))
                .is_some()
            {
                self.at(
                    &d.name,
                    "forma-duplicate",
                    format!("a second dial `{}`", d.name.value),
                );
            }
        }
    }

    /// Every token's names; duplicates and reserved names refused.
    fn declare(&mut self) {
        let design = self.design;
        for (i, t) in design.tokens.iter().enumerate() {
            self.refused[i] = true;
            let key = &t.name.value;
            let role = self.role_key(key);
            let spellings = match &role {
                // A role answers to its row spelling and to the key's.
                Some((name, row)) => vec![row.to_ascii_lowercase(), name.to_ascii_lowercase()],
                None => vec![key.clone()],
            };
            self.refused_names.extend(spellings.iter().cloned());
            if role.is_none() && role_spelling(key).is_some() {
                self.at(
                    &t.name,
                    "forma-unknown-role",
                    format!("`{key}` names no role"),
                );
                continue;
            }
            if role.is_none() && Self::reserved(key) {
                self.at(
                    &t.name,
                    "forma-name-reserved",
                    format!("`{key}` is a CSS word; name the token otherwise"),
                );
                continue;
            }
            if self.dials.contains_key(key.as_str()) {
                self.at(
                    &t.name,
                    "forma-duplicate",
                    format!("`{key}` is a dial's name"),
                );
                continue;
            }
            match t.kind.as_deref() {
                None | Some("color") => {}
                Some("length" | "number" | "box-shadow" | "text-shadow") if role.is_some() => {
                    self.at(
                        &t.name,
                        "forma-kind",
                        format!("`{key}` overrides a colour role, so it is a colour"),
                    );
                    continue;
                }
                // A motion token is substituted at build: one value (D3).
                Some("duration" | "easing") if !t.whens.is_empty() => {
                    self.at(&t.name, "forma-motion-axis", "a duration or an easing is written into its `transition` or `animation` at build, so it has one value: no `when` (vary the row instead)");
                    continue;
                }
                Some(
                    "length" | "number" | "type" | "family" | "box-shadow" | "text-shadow"
                    | "duration" | "easing",
                ) if t
                    .whens
                    .iter()
                    .any(|w| w.conds.iter().any(|(a, _)| self.under(a))) =>
                {
                    self.at(&t.name, "forma-under-kind", "only a colour may vary by an axis `under scheme=dark`: the kernel picks a length's slice without knowing the scheme");
                    continue;
                }
                Some(
                    "length" | "number" | "box-shadow" | "text-shadow" | "duration" | "easing"
                    | "type" | "family",
                ) => {}
                // An icon under `theme` is the icons check's to refuse.
                Some("icon") => continue,
                Some(other) => {
                    self.at(&t.name, "forma-syntax", format!("`{other}` is not a kind"));
                    continue;
                }
            }
            self.refused[i] = false;
            for s in &spellings {
                self.refused_names.remove(s);
            }
            for s in spellings {
                if let Some(&j) = self.names.get(&s) {
                    if j != i {
                        self.refused[i] = true;
                        self.at(
                            &t.name,
                            "forma-duplicate",
                            format!(
                                "`{key}` is declared twice (line {})",
                                design.tokens[j].name.line
                            ),
                        );
                    }
                    continue;
                }
                self.names.insert(s, i);
            }
        }
    }

    /// Each token's kind: written, else inferred from its default value
    /// (§3), a lone name taking the kind of what it names; else a colour.
    fn kinds(&mut self) -> Option<usize> {
        let design = self.design;
        let mut walk = Walk {
            on: vec![false; design.tokens.len()],
            known: vec![None; design.tokens.len()],
            depth: 0,
            deep: None,
        };
        for i in 0..design.tokens.len() {
            self.kinds[i] = self.kind_of(i, &mut walk);
            if walk.deep.is_some() {
                return walk.deep;
            }
            let t = &design.tokens[i];
            if !self.refused[i]
                && matches!(self.kinds[i], Kind::Duration | Kind::Easing)
                && !t.whens.is_empty()
            {
                self.refused[i] = true;
                self.at(&t.name, "forma-motion-axis", "a duration or an easing is written into its `transition` or `animation` at build, so it has one value: no `when` (vary the row instead)");
                continue;
            }
            // A row reads a dotted word as the token wherever it stands: no
            // CSS property, keyframes name or easing keyword has a dot.
            if !self.refused[i]
                && matches!(self.kinds[i], Kind::Duration | Kind::Easing)
                && !t.name.value.contains('.')
            {
                self.refused[i] = true;
                let name = &t.name.value;
                let group = if self.kinds[i] == Kind::Duration {
                    "duration"
                } else {
                    "easing"
                };
                self.at(&t.name, "forma-motion-name", format!("`{name}`: a duration's or an easing's name is dotted (`{group}.{name}`), so a `transition` or `animation` reads it as the token wherever it stands, never as a property, a keyframes name or a keyword"));
                continue;
            }
            // A shadow's kind is written: two rows read alike values.
            if !self.refused[i]
                && self.kinds[i] == Kind::Color
                && t.kind.is_none()
                && crate::shadow::looks(
                    &t.value.value,
                    &mut |name| self.named_kind(name, i, &mut walk) == Kind::Length,
                    self.named_length,
                )
            {
                self.refused[i] = true;
                self.at(&t.name, "forma-kind", format!("`{}` reads as a shadow: write its kind, `{}: box-shadow` or `{}: text-shadow`", t.name.value, t.name.value, t.name.value));
                continue;
            }
            // A role override is a colour, written or inferred.
            if !self.refused[i]
                && self.kinds[i] != Kind::Color
                && self.role_key(&t.name.value).is_some()
            {
                self.refused[i] = true;
                self.at(
                    &t.name,
                    "forma-kind",
                    format!(
                        "`{}` overrides a colour role, so it is a colour",
                        t.name.value
                    ),
                );
            }
        }
        walk.deep
    }

    /// Token `i`'s kind; `walk` holds the names followed to it, so a cycle
    /// (refused when it folds) ends as a colour, and each kind found, so a
    /// chain is followed once however many tokens read it, a cycle's too (its
    /// design is refused, and the walk's order is the build's and the
    /// check's alike: no 2^n over a cycle read twice a level). A chain past
    /// [`crate::bound::MAX_REFERENCE_DEPTH`] stops where it passes (`Walk::deep`).
    fn kind_of(&self, i: usize, walk: &mut Walk) -> Kind {
        let t = &self.design.tokens[i];
        if let Some(k) = t.kind.as_deref().and_then(Kind::parse) {
            return k;
        }
        if let Some(k) = walk.known[i] {
            return k;
        }
        if walk.on[i] {
            return Kind::Color;
        }
        if !walk.enter(i) {
            return Kind::Color;
        }
        walk.on[i] = true;
        let kind = self.inferred_kind(i, walk);
        walk.depth -= 1;
        walk.on[i] = false;
        walk.known[i] = Some(kind);
        kind
    }

    /// [`Checker::kind_of`] for a token whose kind is not written.
    fn inferred_kind(&self, i: usize, walk: &mut Walk) -> Kind {
        let t = &self.design.tokens[i];
        if let Some(k) = crate::typeface::inferred(&t.value.value, self.named_length) {
            return k;
        }
        let Ok(items) = css::parse(&t.value.value) else {
            return Kind::Color;
        };
        let kind = match items.as_slice() {
            // A function over numbers is a number, over a length a length:
            // a dimension, or a name of a length token or dial.
            [css::Item::Func(f, args, _)]
                if matches!(f.as_str(), "calc" | "min" | "max" | "clamp") =>
            {
                Some(match self.measures(args.iter().flatten(), i, walk) {
                    true => Kind::Length,
                    false => Kind::Number,
                })
            }
            // A declared token's or dial's name wins over a keyword's
            // spelling (an easing keyword, a named length).
            [css::Item::Ident(name)]
                if self.names.get(name.as_str()).is_some_and(|&j| j != i)
                    || self.dials.contains_key(name.as_str())
                    || !(self.named_length)(name)
                        && !crate::motion::KEYWORDS.contains(&name.as_str()) =>
            {
                Some(self.named_kind(name, i, walk))
            }
            _ => measure::inferred(&items, self.named_length)
                .or_else(|| crate::motion::inferred(&items)),
        };
        kind.unwrap_or(Kind::Color)
    }

    /// The kind of what `name` names: a token's (followed), a dial's; a
    /// colour otherwise.
    fn named_kind(&self, name: &str, i: usize, walk: &mut Walk) -> Kind {
        match self.names.get(name) {
            Some(&j) if j != i => self.kind_of(j, walk),
            _ => match self.dials.get(name) {
                Some((_, DialValue::Number(_))) => Kind::Number,
                Some((_, DialValue::Length(_))) => Kind::Length,
                Some((_, DialValue::Inherited(k))) => Kind::parse(k.name()).unwrap(),
                _ => Kind::Color,
            },
        }
    }

    /// Whether a function's items hold a length: a dimension, or a name of
    /// a length token or dial, at any depth (each function a level of
    /// [`crate::bound::MAX_REFERENCE_DEPTH`], as each name followed is).
    fn measures<'i>(
        &self,
        items: impl Iterator<Item = &'i css::Item>,
        i: usize,
        walk: &mut Walk,
    ) -> bool {
        for item in items {
            let length = match item {
                css::Item::Dim(..) => true,
                css::Item::Ident(name) => {
                    (self.named_length)(name) || self.named_kind(name, i, walk) == Kind::Length
                }
                css::Item::Func(_, args, _) => {
                    if !walk.enter(i) {
                        return false;
                    }
                    let length = self.measures(args.iter().flatten(), i, walk);
                    walk.depth -= 1;
                    length
                }
                _ => false,
            };
            if length {
                return true;
            }
        }
        false
    }

    /// A `when` names declared axes and values, each axis once.
    fn whens(&mut self, t: &'a Token) {
        for w in &t.whens {
            let mut seen = BTreeSet::new();
            for (axis, value) in &w.conds {
                let at = At {
                    value: (),
                    line: w.line,
                    col: w.col,
                };
                match self.axes.get(axis.as_str()) {
                    None => self.at(
                        &at,
                        "forma-unknown-axis",
                        format!("`{axis}` is no declared axis"),
                    ),
                    Some((_, values)) if !values.contains_key(value.as_str()) => self.at(
                        &at,
                        "forma-unknown-axis",
                        format!("`{value}` is not a value of `{axis}`"),
                    ),
                    Some(_) if !seen.insert(axis) => {
                        self.at(&at, "forma-syntax", format!("`{axis}` twice in one `when`"))
                    }
                    Some(_) => {}
                }
            }
        }
    }

    /// The value index of each axis in `tuple` (first axis slowest).
    fn digits(&self, tuple: usize) -> std::rc::Rc<[usize]> {
        let made = self.table.get(tuple).cloned();
        made.unwrap_or_else(|| self.digits_of(tuple).into())
    }

    fn digits_of(&self, mut tuple: usize) -> Vec<usize> {
        let mut out = vec![0; self.radix.len()];
        for (i, r) in self.radix.iter().enumerate().rev() {
            out[i] = tuple % r;
            tuple /= r;
        }
        out
    }

    fn holds(&self, cond: &(String, String), digits: &[usize]) -> bool {
        self.axes
            .get(cond.0.as_str())
            .is_some_and(|(axis, values)| values.get(cond.1.as_str()) == Some(&digits[*axis]))
    }

    fn under(&self, axis: &str) -> bool {
        self.axes
            .get(axis)
            .is_some_and(|(i, _)| self.design.axes[*i].under_dark)
    }

    /// The `when` a tuple selects (the one naming the most axes among
    /// those that hold), skipping those that name an axis `under` when
    /// `base`. Two that hold and name as many are refused.
    fn select(&mut self, t: &'a Token, digits: &[usize], base: bool) -> Option<usize> {
        let holding: Vec<usize> = (0..t.whens.len())
            .filter(|&i| {
                let w = &t.whens[i];
                !(base && w.conds.iter().any(|(a, _)| self.under(a)))
                    && w.conds.iter().all(|c| self.holds(c, digits))
            })
            .collect();
        let most = holding.iter().map(|&i| t.whens[i].conds.len()).max()?;
        let mut best = holding
            .into_iter()
            .filter(|&i| t.whens[i].conds.len() == most);
        let first = best.next()?;
        for other in best {
            let w = &t.whens[other];
            let at = At {
                value: (),
                line: w.line,
                col: w.col,
            };
            self.at(
                &at,
                "forma-when-ambiguous",
                format!(
                    "this `when` and the one on line {} both hold and name as many axes",
                    t.whens[first].line
                ),
            );
        }
        Some(first)
    }
}

/// The same colour, whatever its form: `#ffffff` is `color(srgb 1 1 1)`.
fn same(a: Half, b: Half) -> bool {
    let (a, b) = (a.wide(), b.wide());
    let (x, y) = (a.linear_srgb(), b.linear_srgb());
    (a.alpha - b.alpha).abs() < 1e-9 && x.iter().zip(&y).all(|(p, q)| (p - q).abs() < 1e-9)
}

/// `1.5` for a number dial, `12px` for a length one (`0` too), in px.
fn number(text: &str, kind: DialKind) -> Option<f64> {
    match (css::parse(text).ok()?.as_slice(), kind) {
        ([css::Item::Number(n)], DialKind::Number) => Some(*n),
        ([css::Item::Dim(n, unit)], DialKind::Length) if unit == "px" => Some(*n),
        ([css::Item::Number(n)], DialKind::Length) if *n == 0.0 => Some(0.0),
        _ => None,
    }
}

/// A dial's default: literals only.
struct Literal<'r> {
    roles: &'r HashMap<String, (String, String)>,
}

impl Names for Literal<'_> {
    fn named(&mut self, name: &str) -> Result<Named, FoldError> {
        if exact_color::parse(name).is_some() {
            return Ok(Named::Unknown);
        }
        if let Some((_, row)) = self.roles.get(&name.to_ascii_lowercase()) {
            return Ok(Named::Role(row.clone()));
        }
        Err(FoldError {
            id: "forma-dial",
            message: format!("`{name}`: a dial's value is a literal"),
        })
    }
}
