//! Token value folding and dial-influence checking on [`Checker`] (split from `check.rs`).
use super::*;

impl<'a> Checker<'a> {
    /// Token `i`'s value for `tuple`, folded once; refusals reported.
    pub(super) fn value(&mut self, mut i: usize, tuple: usize) -> Option<Value> {
        let mut levels = Vec::new();
        let folded = loop {
            if let Some(v) = self.memo.get(&(i, tuple)) {
                break v.clone();
            }
            let Some(level) = self.enter(i, tuple) else {
                break None;
            };
            levels.push(level);
            let t = &self.design.tokens[i];
            let digits = self.digits(tuple);
            let chosen = self.select(t, &digits, false);
            self.selected[i].insert(chosen);
            if self.traced {
                self.selected_by_tuple.insert((i, tuple), [chosen, chosen]);
            }
            let value = match chosen {
                Some(w) if t.whens[w].conds.iter().any(|(a, _)| self.under(a)) => {
                    let base = self.select(t, &digits, true);
                    self.selected[i].insert(base);
                    if self.traced {
                        self.selected_by_tuple.insert((i, tuple), [base, chosen]);
                    }
                    break self.under_value(i, tuple, w, base).map(Value::Color);
                }
                Some(w) => &t.whens[w].value,
                None => &t.value,
            };
            let Some(next) = self.alias(i, &value.value) else {
                break self.fold_kind(tuple, value, self.kinds[i]);
            };
            self.note_token(next);
            i = next;
        };
        // Each alias costs one level just as a computed reference does, without
        // holding a Rust call frame for every name. They all share the same value.
        for _level in levels {
            if let Some(v) = &folded {
                self.note_bases(v);
            }
            let token = self.stack.pop().expect("one token per level");
            self.at.pop();
            self.memo.insert((token, tuple), folded.clone());
        }
        folded
    }

    fn alias(&self, i: usize, value: &str) -> Option<usize> {
        let &j = self.names.get(value)?;
        let kind = self.kinds[i];
        if !matches!(kind, Kind::Color | Kind::Length | Kind::Number)
            || self.kinds[j] != kind
            || kind == Kind::Length && (self.named_length)(value)
        {
            return None;
        }
        matches!(css::parse(value).ok()?.as_slice(), [css::Item::Ident(name)] if name == value)
            .then_some(j)
    }

    fn enter(&mut self, i: usize, tuple: usize) -> Option<crate::bound::Deeper> {
        let design = self.design;
        let t = &design.tokens[i];
        if let Some(start) = self.stack.iter().position(|&s| s == i) {
            let mut chain: Vec<&str> = self.stack[start..]
                .iter()
                .map(|&s| design.tokens[s].name.value.as_str())
                .collect();
            chain.push(&t.name.value);
            // (a long one said by its ends: its words stay short)
            if chain.len() > 12 {
                chain.splice(6..chain.len() - 6, ["…"]);
            }
            self.at(
                &t.name,
                "forma-cycle",
                format!("a cycle: {}", chain.join(" → ")),
            );
            return None;
        }
        let Some(level) = crate::bound::deeper() else {
            let (id, why) = crate::bound::too_deep();
            self.at(&t.name, id, why);
            self.memo.insert((i, tuple), None);
            return None;
        };
        self.stack.push(i);
        self.at.push(self.traced.then_some(tuple));
        Some(level)
    }

    /// A value no tuple selects is still checked (folded at the first).
    pub(super) fn unselected(&mut self, i: usize) {
        let t = &self.design.tokens[i];
        let tuples: usize = self.radix.iter().product();
        for which in std::iter::once(None).chain((0..t.whens.len()).map(Some)) {
            if self.selected[i].contains(&which) {
                continue;
            }
            // In a tuple where its conditions hold, so a hidden `when` is
            // checked against the value it would keep there.
            let conds = which.map_or(&[][..], |w| &t.whens[w].conds[..]);
            let tuple = (0..tuples)
                .find(|&n| {
                    let digits = self.digits(n);
                    conds.iter().all(|c| self.holds(c, &digits))
                })
                .unwrap_or(0);
            let digits = self.digits(tuple);
            self.stack.push(i);
            self.at.push(None);
            let folded = match which {
                // A hidden `when` on an axis `under scheme=dark` is checked
                // as one: its light side against the value it would keep.
                Some(w) if t.whens[w].conds.iter().any(|(a, _)| self.under(a)) => {
                    let base = self.select(t, &digits, true);
                    self.under_value(i, tuple, w, base).map(Value::Color)
                }
                Some(w) => self.fold_kind(tuple, &t.whens[w].value, self.kinds[i]),
                None => self.fold_kind(tuple, &t.value, self.kinds[i]),
            };
            if let Some(v) = folded {
                self.note_bases(&v);
            }
            self.stack.pop();
            self.at.pop();
        }
    }

    /// Which dials move which tokens (D4's completeness, the IR's per-token
    /// list): each dial set to other values, every token refolded, and a
    /// token that changes is moved by it. A dial read only where nothing
    /// shows (a discarded `light-dark()` side) moves nothing.
    pub(super) fn influence(&mut self, tuples: usize) {
        let design = self.design;
        let baseline = self.memo.clone();
        let errors = self.errors.len();
        // Only a token that reads a dial, or names one that does, can move
        // with it (the names each fold read): refolded alone, each probe
        // (the checker's work in dial counts: every token at every dial
        // was dials x tokens).
        let n = design.tokens.len();
        let mut named_by = vec![Vec::new(); n];
        let mut readers = vec![Vec::new(); design.dials.len()];
        for i in 0..n {
            self.refs[i].iter().for_each(|&j| named_by[j].push(i));
            self.reads[i].iter().for_each(|&d| readers[d].push(i));
        }
        // Mark each token's visit with the dial's index, avoiding a cleared visit table
        // for every dial.
        let mut moving = vec![usize::MAX; n];
        for (d, dial) in design.dials.iter().enumerate() {
            #[cfg(test)]
            let readers = &influence_tests::every_token(&readers, n);
            let mut todo = readers[d].clone();
            let mut reach = Vec::new();
            while let Some(i) = todo.pop() {
                if std::mem::replace(&mut moving[i], d) != d {
                    reach.push(i);
                    todo.extend(&named_by[i]);
                }
            }
            // Refolded in the design's order, as every token was: a token's names folded
            // before it (a chain read from its far end passed the depth bound).
            reach.sort_unstable();
            let Some((_, value)) = self.dials.get(dial.name.value.as_str()).cloned() else {
                continue;
            };
            // Probes: opaque and translucent colours and a modern one, and
            // numbers across the range, so a dial seen only through its
            // alpha or between its ends still shows.
            let colour =
                |r, g, b, a| DialValue::Color(Folded::One(Half::legacy(Rgba8 { r, g, b, a })));
            let range = dial
                .range
                .as_ref()
                .and_then(|(lo, hi)| Some((number(lo, dial.kind)?, number(hi, dial.kind)?)));
            let across = |lo: f64, hi: f64| {
                [0.0, 0.13, 0.29, 0.5, 0.71, 0.87, 1.0].map(|f| lo + (hi - lo) * f)
            };
            let others: Vec<DialValue> = match (&value, range) {
                (DialValue::Inherited(DialKind::Color), _) => vec![colour(51, 102, 153, 1.0)],
                (DialValue::Inherited(DialKind::Length), _) => {
                    vec![DialValue::Length(range.map_or(1.0, |(lo, _)| lo))]
                }
                (DialValue::Inherited(DialKind::Number), _) => {
                    vec![DialValue::Number(range.map_or(1.0, |(lo, _)| lo))]
                }
                (DialValue::Color(_), _) => vec![
                    colour(0, 0, 0, 1.0),
                    colour(255, 255, 255, 1.0),
                    colour(51, 102, 153, 0.5),
                    colour(200, 30, 90, 0.0),
                    DialValue::Color(Folded::One(Half::Wide(exact_color::Wide {
                        space: exact_color::Space::Oklch,
                        c: [0.7, 0.15, 140.0],
                        alpha: 0.8,
                        missing: [false; 4],
                    }))),
                ],
                (DialValue::Number(_), Some((lo, hi))) => {
                    across(lo, hi).map(DialValue::Number).to_vec()
                }
                (DialValue::Length(_), Some((lo, hi))) => {
                    across(lo, hi).map(DialValue::Length).to_vec()
                }
                _ => Vec::new(),
            };
            for other in others {
                if other == value {
                    continue;
                }
                self.dials.insert(dial.name.value.as_str(), (d, other));
                for &i in &reach {
                    for tuple in 0..tuples {
                        self.memo.remove(&(i, tuple));
                    }
                }
                for &i in &reach {
                    if self.refused[i] {
                        continue;
                    }
                    for tuple in 0..tuples {
                        // A probe the fold refuses is no evidence either way.
                        let base = baseline.get(&(i, tuple)).cloned().flatten();
                        if self.value(i, tuple).is_some_and(|v| Some(v) != base) {
                            self.used[i].insert(d);
                        }
                    }
                }
            }
            self.dials.insert(dial.name.value.as_str(), (d, value));
            for &i in &reach {
                for tuple in 0..tuples {
                    match baseline.get(&(i, tuple)) {
                        Some(v) => drop(self.memo.insert((i, tuple), v.clone())),
                        None => drop(self.memo.remove(&(i, tuple))),
                    }
                }
            }
        }
        self.memo = baseline;
        self.errors.truncate(errors);
    }

    /// A token's value at `tuple`, folded as its kind.
    pub(super) fn fold_kind(
        &mut self,
        tuple: usize,
        value: &At<String>,
        kind: Kind,
    ) -> Option<Value> {
        if let Some(inherited) = self.inherited_value(tuple, value, kind) {
            return inherited;
        }
        if kind == Kind::Color {
            return self.fold_at(tuple, value).map(Value::Color);
        }
        // A shadow list's commas are its own, and a family's: their folds
        // split the text.
        let shadow = matches!(
            kind,
            Kind::BoxShadow | Kind::TextShadow | Kind::Type | Kind::Family
        );
        let items = match css::parse(&value.value) {
            Ok(items) => items,
            Err(_) if shadow => Vec::new(),
            Err(m) => {
                self.at(value, css::refusal_id(&value.value, &m), m);
                return None;
            }
        };
        let named_length = self.named_length;
        let mut scope = Scope {
            checker: self,
            tuple,
        };
        let folded = match kind {
            Kind::Length => measure::length(&items, &mut scope, named_length).map(Value::Length),
            Kind::BoxShadow | Kind::TextShadow => {
                crate::shadow::fold(&value.value, kind == Kind::TextShadow, &mut scope)
                    .map(Value::Shadow)
            }
            Kind::Duration => crate::motion::duration(&items, &mut scope).map(Value::Duration),
            Kind::Easing => crate::motion::easing(&items, &mut scope).map(Value::Easing),
            Kind::Type => {
                crate::typeface::fold(&value.value, &mut scope, named_length).map(Value::Type)
            }
            Kind::Family => crate::typeface::family(&value.value, &mut scope).map(Value::Family),
            _ => measure::number(&items, &mut scope).map(Value::Number),
        };
        match folded {
            Ok(v) => Some(v),
            Err(e) if e.id.is_empty() => None,
            Err(e) => {
                self.at(value, e.id, e.message);
                None
            }
        }
    }

    fn note_bases(&mut self, v: &Value) {
        // An unset base name it reads bare, noted on the token folding.
        // And each an expression over base names reads (stage 12 B2),
        // and a shadow's lengths (B3).
        let named: Vec<&str> = match v {
            Value::Length(Length::Named(n)) => vec![n],
            Value::Length(Length::Base(r)) => r.bases(),
            Value::Shadow(s) => s.bases(),
            Value::Type(t) => match &t.size {
                Length::Named(n) => vec![n],
                _ => return,
            },
            _ => return,
        };
        if let Some(&i) = self.stack.last() {
            for n in named {
                if self.bases.iter().any(|b| b == n) {
                    self.note_base(n);
                    if !self.based[i].iter().any(|b| b == n) {
                        self.based[i].push(n.to_string());
                    }
                }
            }
        }
    }

    pub(super) fn fold_at(&mut self, tuple: usize, value: &At<String>) -> Option<Folded> {
        let items = match css::parse(&value.value) {
            Ok(items) => items,
            Err(m) => {
                self.at(value, css::refusal_id(&value.value, &m), m);
                return None;
            }
        };
        let mut scope = Scope {
            checker: self,
            tuple,
        };
        match fold::color(&items, &mut scope) {
            Ok(f) => Some(f),
            Err(e) if e.id.is_empty() => None,
            Err(e) => {
                self.at(value, e.id, e.message);
                None
            }
        }
    }

    /// A value under a `when` naming an axis `under scheme=dark` (D5): the
    /// light side is the value's without such axes, the dark side the
    /// `when`'s.
    pub(super) fn under_value(
        &mut self,
        i: usize,
        tuple: usize,
        w: usize,
        base: Option<usize>,
    ) -> Option<Folded> {
        let t = &self.design.tokens[i];
        let when = &t.whens[w];
        let base_value = base.map_or(&t.value, |b| &t.whens[b].value);
        // The kernel picks a slice without knowing the scheme, so only a
        // colour may vary by such an axis.
        let measure = |items: Vec<css::Item>| match items.as_slice() {
            [css::Item::Func(f, ..)] => {
                matches!(f.as_str(), "calc" | "min" | "max" | "clamp" | "round")
            }
            [one] => matches!(
                one,
                css::Item::Number(_)
                    | css::Item::Percent(_)
                    | css::Item::Dim(..)
                    | css::Item::Str(_)
            ),
            _ => true,
        };
        if [base_value, &when.value]
            .iter()
            .any(|v| css::parse(&v.value).is_ok_and(measure))
        {
            let at = At {
                value: (),
                line: when.line,
                col: when.col,
            };
            self.at(&at, "forma-under-kind", "only a colour may vary by an axis `under scheme=dark`: the kernel picks a length's slice without knowing the scheme");
            return None;
        }
        let light = self.fold_at(tuple, base_value)?;
        let dark = self.fold_at(tuple, &when.value)?;
        let at = At {
            value: (),
            line: when.line,
            col: when.col,
        };
        let role = |f: &Folded| matches!(f, Folded::Host(_)).then(|| f.css());
        if let Some(host) = role(&light).or_else(|| role(&dark)) {
            self.at(&at, "forma-under-role", format!("`{host}` has no light side to keep under an axis `under scheme=dark`, and a `light-dark()` with a role as a side is refused until LLP 1095 D10: write the light and dark colours"));
            return None;
        }
        let keep = light.side(false).ok()?;
        let dark = match dark {
            Folded::One(h) => h,
            Folded::Pair(l, d) if same(l, keep) => d,
            Folded::Pair(l, _) => {
                self.at(&at, "forma-under-light", format!("the light side `{}` is not the default's `{}`: an axis `under scheme=dark` varies the dark side only", l.css(), keep.css()));
                return None;
            }
            Folded::Host(_) => return None,
        };
        Some(Folded::Pair(keep, dark))
    }

    pub(super) fn completeness(&mut self) {
        let design = self.design;
        let moving: BTreeSet<usize> = self.used.iter().flatten().copied().collect();
        for d in &design.dials {
            let Some(&(i, _)) = self.dials.get(d.name.value.as_str()) else {
                continue;
            };
            if !moving.contains(&i) {
                self.at(
                    &d.name,
                    "forma-dial-inert",
                    format!(
                        "`{}` moves no token; every dial moves at least one (D4)",
                        d.name.value
                    ),
                );
            }
        }
    }

    pub(super) fn exports(&mut self) {
        let Some(exports) = &self.design.exports else {
            return;
        };
        for e in exports {
            let key = self
                .role_key(&e.value)
                .map_or(e.value.clone(), |(_, row)| row.to_ascii_lowercase());
            // An icon may be exported too: generated bindings name it (D12).
            let icon = self.icons.contains(e.value.as_str());
            if !self.names.contains_key(&key) && !icon {
                self.at(
                    e,
                    "forma-unknown-token",
                    format!("`{}` is no token this design declares", e.value),
                );
            }
        }
    }
}
