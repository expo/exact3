//! Tuple resolution and import planning for DTCG sources (split from `dtcg.rs`).
use super::*;

/// One mode tuple: the scheme's side and a value of each axis.
pub(super) type Tuple = (bool, Vec<String>);

/// A tuple as a report names it: `dark, brand=loud`.
fn tuple_name(t: &Tuple, scheme: bool, axes: &[(String, Vec<String>)]) -> String {
    let mut parts = Vec::new();
    if scheme {
        parts.push(if t.0 { "dark" } else { "light" }.to_string());
    }
    for ((a, _), v) in axes.iter().zip(&t.1) {
        parts.push(format!("{a}={v}"));
    }
    match parts.is_empty() {
        true => "the base".into(),
        false => parts.join(", "),
    }
}

/// Import `files` (each its path and JSON) under `prefix`, planned against
/// `design`.
pub fn import(
    files: &[(String, String)],
    prefix: &str,
    design: &Design,
) -> Result<Import, Vec<Diagnostic>> {
    import_with(files, prefix, design, &crate::Vocab::default())
}

/// [`import`], the design checked against `vocab` where the import lands.
pub fn import_with(
    files: &[(String, String)],
    prefix: &str,
    design: &Design,
    vocab: &crate::Vocab,
) -> Result<Import, Vec<Diagnostic>> {
    let _work = crate::budget::Work::begin(crate::budget::IMPORT);
    let read = read(files).map_err(|m| vec![Diagnostic::new("forma-import-source", m, 1, 1)])?;
    planned(read, prefix, design, vocab)
}

/// The import a source's layers make (DTCG's, or another format read into
/// them: `pen`), planned against `design`; inside the caller's budget.
pub(super) fn planned(
    read: Read,
    prefix: &str,
    design: &Design,
    vocab: &crate::Vocab,
) -> Result<Import, Vec<Diagnostic>> {
    super::super::bounded(planned_unbounded(read, prefix, design, vocab))
}

fn planned_unbounded(
    read: Read,
    prefix: &str,
    design: &Design,
    vocab: &crate::Vocab,
) -> Result<Import, Vec<Diagnostic>> {
    for d in &read.defs {
        let mut strings = Vec::new();
        super::super::json_strings(&d.value, &mut strings);
        super::super::source_bound(strings.into_iter().map(|v| (d.path.as_str(), v)))?;
    }
    let refuse = |id: &'static str, m: String| vec![Diagnostic::new(id, m, 1, 1)];
    let defs = &read.defs;
    // The dimensions: the scheme, and each axis with its values in order.
    // Two axes, or two values of one, written differently but one
    // identifier: no proposal can tell them apart.
    for ((axis, value), written) in &read.written {
        if written.len() > 1 {
            let what = match value {
                None => format!("the axis `{axis}`"),
                Some(v) => format!("the value `{v}` of `{axis}`"),
            };
            let all: Vec<&str> = written.iter().map(String::as_str).collect();
            return Err(refuse(
                "forma-import-axis",
                format!(
                    "{what} is written {}: name them apart in the source",
                    all.join(" and ")
                ),
            ));
        }
    }
    let has_scheme = read.layers.iter().any(|l| {
        l.scopes
            .iter()
            .flat_map(Scope::flat)
            .any(|s| matches!(s, Scope::Scheme(_)))
    });
    let mut axes: Vec<(String, Vec<String>)> = read.dims.clone();
    for l in &read.layers {
        for scope in l.scopes.iter().flat_map(Scope::flat) {
            if let Scope::Axis(a, v) = scope {
                match axes.iter_mut().find(|(n, _)| n == a) {
                    Some((_, vs)) if !vs.contains(v) => vs.push(v.clone()),
                    Some(_) => {}
                    None => axes.push((a.clone(), vec![v.clone()])),
                }
            }
        }
    }
    // An axis the host owns, or one the design has with another default:
    // no proposal can make it.
    for (a, vs) in &axes {
        if matches!(a.as_str(), "scheme" | "contrast" | "color-scheme") {
            return Err(refuse(
                "forma-import-axis",
                format!("a mode `{a}` is the host's trait, not an app axis: name it otherwise in the source"),
            ));
        }
        if let Some(have) = design.axes.iter().find(|x| x.name.value == *a) {
            if have.under_dark {
                return Err(refuse(
                    "forma-import-axis",
                    format!("the design's axis `{a}` is `under scheme=dark`, which the source's modes are not"),
                ));
            }
            if have.values.first() != vs.first() {
                return Err(refuse(
                    "forma-import-axis",
                    format!(
                        "the design's axis `{a}` defaults to `{}`, the source's to `{}`",
                        have.values.first().cloned().unwrap_or_default(),
                        vs[0]
                    ),
                ));
            }
        }
    }
    // The tuples, the default first; their count capped as a design's is.
    let sides: &[bool] = if has_scheme { &[false, true] } else { &[false] };
    let others: usize = design
        .axes
        .iter()
        .filter(|a| !axes.iter().any(|(n, _)| *n == a.name.value))
        .map(|a| a.values.len())
        .product();
    // Each axis as reconcile leaves it: the design's values and the source's.
    let app_tuples = axes.iter().try_fold(others, |acc, (a, vs)| {
        let have = design
            .axes
            .iter()
            .find(|x| x.name.value == *a)
            .map_or(Vec::new(), |x| x.values.clone());
        acc.checked_mul(have.len() + vs.iter().filter(|v| !have.contains(v)).count())
    });
    if app_tuples.is_none_or(|t| t > crate::MAX_TUPLES) {
        return Err(refuse(
            "forma-import-tuples",
            format!(
                "the proposed axes would take the design past {} tuples",
                crate::MAX_TUPLES
            ),
        ));
    }
    let mut tuples: Vec<Tuple> = sides.iter().map(|s| (*s, Vec::new())).collect();
    for (_, vs) in &axes {
        tuples = tuples
            .iter()
            .flat_map(|(s, picked)| {
                vs.iter().map(move |v| {
                    let mut p = picked.clone();
                    p.push(v.clone());
                    (*s, p)
                })
            })
            .collect();
    }
    // Names: each path's segments as identifiers; a collision reported.
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut taken: BTreeMap<String, String> = BTreeMap::new();
    let mut collided: BTreeMap<String, String> = BTreeMap::new();
    // (a def no layer uses makes no name, nor takes one; each name made charged)
    let unused: BTreeSet<usize> = read.unused.iter().map(|(i, _)| *i).collect();
    for (i, d) in defs.iter().enumerate() {
        if unused.contains(&i) || names.contains_key(&d.path) || collided.contains_key(&d.path) {
            continue;
        }
        crate::budget::spend(2 * (prefix.len() + d.path.len()) as u64)
            .map_err(|m| refuse("forma-import-source", m))?;
        let name = std::iter::once(prefix.to_string())
            .chain(d.path.split('.').map(segment))
            .collect::<Vec<_>>()
            .join(".");
        match taken.get(&name) {
            Some(first) => {
                collided.insert(d.path.clone(), first.clone());
            }
            None => {
                taken.insert(name.clone(), d.path.clone());
                names.insert(d.path.clone(), name);
            }
        }
    }
    // Each tuple's winners: its layers merged in order, a later one winning
    // whatever its kind.
    let active = |t: &Tuple, scopes: &[Scope]| scopes.iter().any(|scope| scope.holds(t, &axes));
    // (each entry charged: a tuple holds every path, so tuples times paths are kept)
    let mut winners: Vec<BTreeMap<&str, usize>> = Vec::with_capacity(tuples.len());
    for t in &tuples {
        let mut w = BTreeMap::new();
        // A colliding path still resolves; only its name is not made.
        for l in read.layers.iter().filter(|l| active(t, &l.scopes)) {
            for &i in l.defs.iter().filter(|i| !unused.contains(i)) {
                crate::budget::spend(1).map_err(|m| refuse("forma-import-source", m))?;
                w.insert(defs[i].path.as_str(), i);
            }
        }
        winners.push({
            // A token and a group at one path: the later layer's stands,
            // the other's tokens go (a token replaces a group, a group a
            // token).
            // (each path against its own dotted ancestors, not every other path)
            let paths: BTreeMap<&str, usize> = if read.flat {
                BTreeMap::new()
            } else {
                w.clone()
            };
            for (q, j) in &paths {
                for (at, _) in q.match_indices('.') {
                    match paths.get(&q[..at]) {
                        Some(i) if j < i => {
                            w.remove(q);
                        }
                        Some(i) if i < j => {
                            w.remove(&q[..at]);
                        }
                        _ => {}
                    }
                }
            }
            w
        });
    }
    // Every path's colour in every tuple, or why it makes no token.
    let paths: Vec<&str> = names.keys().map(String::as_str).collect();
    let mut values: BTreeMap<&str, Vec<Colour>> = BTreeMap::new();
    // Each path's kind besides colour.
    let mut kinds_of: BTreeMap<&str, &'static str> = BTreeMap::new();
    let mut fates: BTreeMap<&str, String> = BTreeMap::new();
    let mut resolvers: Vec<Resolve> = winners
        .iter()
        .map(|w| Resolve {
            defs,
            w,
            names: &names,
            memo: HashMap::new(),
            types: RefCell::new(HashMap::new()),
        })
        .collect();
    for &path in &paths {
        let mut per = Vec::new();
        let mut failure: Option<String> = None;
        let mut first: Option<&'static str> = None;
        for ((t, w), r) in tuples.iter().zip(&winners).zip(resolvers.iter_mut()) {
            // (named only for a failure's words: not made for every path in every tuple)
            let label = || tuple_name(t, has_scheme, &axes);
            if !w.contains_key(path) {
                failure.get_or_insert(format!(
                    "not set in {}, and no value of it is invented",
                    label()
                ));
                continue;
            }
            let ty = r.type_of(path);
            let k = match kind(ty.as_deref()) {
                Kind::Colour => "colour",
                Kind::Other(k) => k,
                Kind::Reported(_) => "",
            };
            if let Some(f) = first.replace(k).filter(|f| *f != k) {
                let one = match (f, k) {
                    ("colour", _) | (_, "colour") => "colour",
                    ("", k) => k,
                    (f, _) => f,
                };
                failure.get_or_insert(format!("a {one} in some modes, another kind in others"));
            }
            match kind(ty.as_deref()) {
                Kind::Colour => match r.seen(path, &mut BTreeSet::from([path.to_string()])) {
                    Ok(v) => per.push(v),
                    Err(why) => {
                        failure.get_or_insert(format!("{why} ({})", label()));
                    }
                },
                Kind::Other(k) => {
                    let found = r
                        .raw(path, &mut BTreeSet::from([path.to_string()]))
                        .and_then(|v| kinds::text(ty.as_deref().unwrap_or_default(), &v));
                    match found {
                        Ok(v) => {
                            // (kept twice a tuple, as a colour's names are: charged)
                            crate::budget::spend(2 * v.len() as u64)
                                .map_err(|m| refuse("forma-import-source", m))?;
                            per.push((v.clone(), v, None))
                        }
                        Err(why) => {
                            failure.get_or_insert(format!("{why} ({})", label()));
                        }
                    }
                    kinds_of.insert(path, k);
                }
                _ => {
                    failure.get_or_insert(String::new());
                }
            }
        }
        // One value on both sides of the scheme, but for a colour.
        // (each tuple's value beside its axis values' other side: one pass, not every pair)
        if failure.is_none() && kinds_of.contains_key(path) {
            let mut side: HashMap<&[String], (bool, &str)> = HashMap::new();
            let sided = tuples.iter().zip(&per).any(|(t, v)| {
                match side.insert(&t.1, (t.0, v.0.as_str())) {
                    Some((dark, x)) => dark != t.0 && x != v.0,
                    None => false,
                }
            });
            if sided {
                failure = Some(other::SIDED.to_string());
            }
        }
        match failure {
            None => {
                values.insert(path, per);
            }
            Some(why) => {
                // (a why names a tuple: kept, so charged)
                crate::budget::spend(why.len() as u64)
                    .map_err(|m| refuse("forma-import-source", m))?;
                fates.insert(path, why);
            }
        }
    }
    // A walk the budget ran out in is the import's refusal, not a value's. A reference to a token
    // not made is written as its colour; one round a cycle of tokens too.
    crate::budget::spend(1).map_err(|m| refuse("forma-import-source", m))?;
    let made: BTreeSet<&str> = values.keys().copied().collect();
    let mut graph: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (path, per) in values.iter_mut() {
        for v in per.iter_mut() {
            if let Some(target) = v.2.clone() {
                if made.contains(target.as_str()) {
                    graph.entry(path).or_default().insert(target);
                } else {
                    *v = (v.1.clone(), v.1.clone(), None);
                }
            }
        }
    }
    // (each step charged: a long chain walked from every link is a square of it)
    let reaches = |from: &str| -> Result<bool, String> {
        let mut stack: Vec<String> = graph
            .get(from)
            .map_or(Vec::new(), |s| s.iter().cloned().collect());
        let mut visited = BTreeSet::new();
        while let Some(n) = stack.pop() {
            crate::budget::spend(1)?;
            if n == from {
                return Ok(true);
            }
            if visited.insert(n.clone()) {
                stack.extend(graph.get(n.as_str()).into_iter().flatten().cloned());
            }
        }
        Ok(false)
    };
    let mut cyclic: BTreeSet<&str> = BTreeSet::new();
    for p in graph.keys().copied() {
        if reaches(p).map_err(|m| refuse("forma-import-source", m))? {
            cyclic.insert(p);
        }
    }
    for (path, per) in values.iter_mut() {
        if cyclic.contains(path) {
            for v in per.iter_mut() {
                *v = (v.1.clone(), v.1.clone(), None);
            }
        }
    }
    // The tokens: the default tuple's value, and a `when` line for each other
    // tuple Forma would not otherwise select its value in.
    let pair = |l: &str, d: &str| match l == d {
        true => l.to_string(),
        false => format!("light-dark({l}, {d})"),
    };
    // (each tuple's place found once: a path's lines ask it for every combination)
    let place: HashMap<(bool, &[String]), usize> = tuples
        .iter()
        .enumerate()
        .map(|(i, t)| ((t.0, t.1.as_slice()), i))
        .collect();
    let value_at = |per: &Vec<Colour>, combo: &Vec<String>| {
        let at = |dark: bool| {
            place
                .get(&(dark, combo.as_slice()))
                .map(|&i| per[i].0.clone())
                .unwrap_or_default()
        };
        match has_scheme {
            true => pair(&at(false), &at(true)),
            false => at(false),
        }
    };
    let default_combo: Vec<String> = axes.iter().map(|(_, vs)| vs[0].clone()).collect();
    let mut combos: Vec<&Vec<String>> = tuples
        .iter()
        .filter(|t| !t.0 && t.1 != default_combo)
        .map(|t| &t.1)
        .collect();
    // Fewer conditions first: a line naming more axes is added only where the
    // ones naming fewer leave the value wrong or ambiguous.
    combos.sort_by_key(|c| c.iter().zip(&default_combo).filter(|(a, b)| a != b).count());
    let mut tokens = Vec::new();
    let mut made: Vec<&str> = Vec::new();
    for (path, per) in &values {
        let value = value_at(per, &default_combo);
        let mut whens: Vec<(Vec<(String, String)>, String)> = Vec::new();
        for combo in &combos {
            // (each combination's lines weighed against those made so far: charged)
            crate::budget::spend(1 + whens.len() as u64)
                .map_err(|m| refuse("forma-import-source", m))?;
            let conds: Vec<(String, String)> = axes
                .iter()
                .zip(combo.iter())
                .filter(|((_, vs), v)| **v != vs[0])
                .map(|((a, _), v)| (a.clone(), v.clone()))
                .collect();
            let want = value_at(per, combo);
            let holding: Vec<&(Vec<(String, String)>, String)> = whens
                .iter()
                .filter(|(c, _)| c.iter().all(|x| conds.contains(x)))
                .collect();
            let most = holding.iter().map(|(c, _)| c.len()).max();
            let top: Vec<&String> = holding
                .iter()
                .filter(|(c, _)| Some(c.len()) == most)
                .map(|(_, v)| v)
                .collect();
            let selected = match top.len() {
                0 => Some(&value),
                1 => Some(top[0]),
                _ => None,
            };
            if selected != Some(&want) {
                whens.push((conds, want));
            }
        }
        tokens.push(Mapped {
            name: names[*path].clone(),
            value,
            whens,
            kind: kinds_of.get(path).map(|k| other::written(k)),
        });
        made.push(path);
    }
    // Each of another kind that does not fold, and each colour that would not
    // hold where it lands, makes no token.
    let owned: Vec<&str> = axes.iter().map(|(a, _)| a.as_str()).collect();
    let why = other::refused(&tokens, (&axes, &owned), design, vocab).map_err(|d| vec![d])?;
    for (path, why) in made.iter().zip(&why) {
        if let Some(why) = why {
            let why = kinds_of
                .get(path)
                .map_or(why.clone(), |k| format!("not a {k} Forma folds: {why}"));
            fates.insert(path, why);
            values.remove(path);
        }
    }
    let mut at = 0;
    tokens.retain(|_| {
        at += 1;
        why[at - 1].is_none()
    });
    // Each def: mapped when it wins a tuple of a token made, else reported.
    let wins: BTreeSet<usize> = winners.iter().flat_map(|w| w.values().copied()).collect();
    let mut unmapped = Vec::new();
    let mut mapped = 0;
    // (indexed: a source of many unused defs is no square of them)
    let unused_why: HashMap<usize, &String> = read.unused.iter().map(|(i, w)| (*i, w)).collect();
    for (i, d) in defs.iter().enumerate() {
        let report = |why: String, token: Option<String>| Unmapped {
            block: d.file.clone(),
            name: d.path.clone(),
            value: match &d.value {
                Value::String(s) => s.clone(),
                v => v.to_string(),
            },
            why,
            token,
        };
        if let Some(why) = unused_why.get(&i) {
            unmapped.push(report((*why).clone(), None));
            continue;
        }
        if let Some(first) = collided.get(&d.path) {
            unmapped.push(report(
                format!("its name is `{first}`'s ({})", names[first]),
                None,
            ));
            continue;
        }
        if !wins.contains(&i) {
            unmapped.push(report(
                "declared again by a later layer, which wins".into(),
                None,
            ));
            continue;
        }
        if values.contains_key(d.path.as_str()) {
            mapped += 1;
            continue;
        }
        let token = names.get(&d.path).cloned();
        let ty =
            d.ty.clone()
                .or_else(|| resolvers.iter().find_map(|r| r.type_of(&d.path)));
        let why = match (&d.refused, kind(ty.as_deref())) {
            (Some(why), _) => why.clone(),
            (None, Kind::Reported(why)) => {
                unmapped.push(report(why.to_string(), None));
                continue;
            }
            (None, Kind::Colour | Kind::Other(_)) => fates
                .get(d.path.as_str())
                .cloned()
                .filter(|w| !w.is_empty())
                .unwrap_or_else(|| "a colour in some modes, another kind in others".into()),
        };
        unmapped.push(report(why, token));
    }
    let ops = reconcile(design, &axes, &owned, &tokens);
    let reported = unmapped.len();
    let counted = counted(defs.len(), mapped, reported)?;
    Ok(Import {
        ops,
        offers: Vec::new(),
        unmapped,
        counted,
        dials: Vec::new(),
        pins: Vec::new(),
        notes: Vec::new(),
    })
}
