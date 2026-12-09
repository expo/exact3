//! DTCG export re-import and baseline diffing (split from `export.rs`).
use super::*;

/// A tuple: every axis and its value.
pub(super) type Modes = Vec<(String, String)>;

/// A line's contexts: each tuple, side and context name.
type Members<'a> = Vec<(&'a Modes, bool, &'a String)>;

/// The baseline an incoming export is compared with: the kept one its
/// header's digest names, or the design's own export when that is the
/// digest. With no header, the one candidate (a kept export, or the design's)
/// with the file's contexts; more than one is refused, since the file's
/// values cannot tell an edit from another export's.
fn baseline_for(incoming: &Value, kept: &[String], fresh: &str) -> Result<String, String> {
    if let Some(d) = header(incoming).and_then(|h| h["digest"].as_str()) {
        if let Some(b) = kept.iter().find(|b| digest(b).as_deref() == Some(d)) {
            return Ok(b.clone());
        }
        if digest(fresh).as_deref() == Some(d) {
            return Ok(fresh.to_string());
        }
        return Err(format!("no baseline for this export: it came from the design at digest {d}, which no kept export here and not the design as it is has; export again, and make the edits in that file"));
    }
    let keys = |doc: &Value| {
        doc["modifiers"]["mode"]["contexts"]
            .as_object()
            .map(|c| c.keys().cloned().collect::<Vec<_>>())
    };
    let theirs = keys(incoming);
    let mut found: Vec<&str> = Vec::new();
    let mut digests: Vec<Option<String>> = Vec::new();
    for b in kept.iter().map(String::as_str).chain([fresh]) {
        let doc: Value = serde_json::from_str(b).map_err(|e| format!("a baseline: {e}"))?;
        let d = digest(b);
        if keys(&doc) == theirs && !digests.contains(&d) {
            digests.push(d);
            found.push(b);
        }
    }
    match found.as_slice() {
        [one] => Ok(one.to_string()),
        [] => Err("no baseline for this export: its header is gone and no kept export, nor the design, has its contexts; export again".into()),
        _ => Err("no baseline for this export: its header is gone, and more than one export it could have come from is kept (the design changed since it was written); export again, and make the edits in that file".into()),
    }
}

/// Re-import a Forma export (`incoming`) against the baseline it came from
/// (one of `kept`, newest first; or a fresh export of `current`, the design
/// as it is). A token whose `$value` is unchanged in every context proposes
/// nothing, its source kept. A changed one edits the line that wins for the
/// changed tuples (D6's target branch), or, where that line's other tuples
/// did not change, adds the narrowest `when` that tells the changed ones
/// apart; a side the file did not change keeps the design's. The operations
/// are applied and folded as the design would take them, and a tuple they
/// reach that the file left alone is pinned to the design's value. A token
/// the design would refuse, alone or with the others, one the baseline lacks
/// or the file removes, one missing from a context, a context the export did
/// not have, or a value no colour is read from, is reported.
pub fn reimport(
    incoming: &str,
    kept: &[String],
    current: &str,
    vocab: &Vocab,
) -> Result<Import, Vec<Diagnostic>> {
    reimport_against(incoming, None, kept, current, vocab)
}

/// [`reimport`] against `explicit`, the export a client says it pulled
/// (stage 10b's `baseline`), when given: that one only, never another kept
/// one or the design's own, and only while its axes and contexts are the
/// design's (an export from before an axis moved is pulled again).
pub fn reimport_against(
    incoming: &str,
    explicit: Option<&str>,
    kept: &[String],
    current: &str,
    vocab: &Vocab,
) -> Result<Import, Vec<Diagnostic>> {
    let _work = crate::budget::Work::begin(crate::budget::REIMPORT);
    let planned = reimport_within(incoming, explicit, kept, current, vocab)?;
    // A search that stopped at the budget (the narrowest `when`'s) widened
    // nothing in silence: the re-import is refused in the budget's words.
    match crate::budget::spent() {
        Some(why) => Err(vec![Diagnostic::new("forma-export-import", why, 1, 1)]),
        None => Ok(planned),
    }
}

/// [`reimport_against`] within its budget.
fn reimport_within(
    incoming: &str,
    explicit: Option<&str>,
    kept: &[String],
    current: &str,
    vocab: &Vocab,
) -> Result<Import, Vec<Diagnostic>> {
    let refuse = |m: String| vec![Diagnostic::new("forma-export-import", m, 1, 1)];
    let doc: Value = crate::import::dtcg_doc(incoming, &refuse)?;
    let cur = crate::check(current, vocab)?;
    let fresh = dtcg(&cur, vocab)?;
    let baseline = match explicit {
        Some(b) => {
            let (theirs, ours): (Value, Value) = (
                crate::import::dtcg_doc(b, &|m| refuse(format!("the baseline: {m}")))?,
                serde_json::from_str(&fresh)
                    .map_err(|e| refuse(format!("the design's export: {e}")))?,
            );
            // Each context's name, tuple and scheme, and the axes, the design's
            // own: a recognised digest over a forged mapping plans nothing.
            let axes = |d: &Value| header(d).map(|h| h["axes"].clone());
            if context_map(&theirs).is_none()
                || context_map(&theirs) != context_map(&ours)
                || axes(&theirs) != axes(&ours)
            {
                return Err(refuse(
                    "pull first: the baseline's axes or contexts are not the design's".into(),
                ));
            }
            b.to_string()
        }
        None => baseline_for(&doc, kept, &fresh).map_err(refuse)?,
    };
    let base: Value = serde_json::from_str(&baseline)
        .map_err(|e| refuse(format!("the baseline: not JSON: {e}")))?;
    let contexts =
        context_map(&base).ok_or_else(|| refuse("the baseline is no Forma export".into()))?;
    let axes = header(&base)
        .and_then(|h| h["axes"].as_array())
        .cloned()
        .unwrap_or_default();
    let under: Vec<&str> = axes
        .iter()
        .filter(|a| a["under"] == "dark")
        .filter_map(|a| a["name"].as_str())
        .collect();
    let defaults: Vec<(&str, &str)> = axes
        .iter()
        .filter_map(|a| Some((a["name"].as_str()?, a["values"][0].as_str()?)))
        .collect();
    let theirs = tokens_by_context(&doc).map_err(refuse)?;
    let ours = tokens_by_context(&base).map_err(refuse)?;
    // Each context's tokens by name, read once: the last source that
    // declares one wins, as the resolver says.
    let (their, our) = (last_by_name(&theirs), last_by_name(&ours));
    fn value<'a>(tokens: &Lasts<'a>, context: &str, name: &str) -> Option<&'a Value> {
        tokens.get(context)?.get(name).map(|t| &t["$value"])
    }
    // The tuples, each its light and dark context; and a tuple's base, with
    // every axis under scheme=dark at its default, whose light side it shows.
    let mut tuples: Vec<(Modes, [String; 2])> = Vec::new();
    for (name, modes, dark) in &contexts {
        match tuples.iter_mut().find(|(m, _)| m == modes) {
            Some((_, sides)) => sides[usize::from(*dark)] = name.clone(),
            None => {
                let mut sides = [name.clone(), name.clone()];
                sides[usize::from(*dark)] = name.clone();
                tuples.push((modes.clone(), sides));
            }
        }
    }
    let base_of = |modes: &Modes| -> Modes {
        modes
            .iter()
            .map(|(a, v)| match under.contains(&a.as_str()) {
                true => (
                    a.clone(),
                    defaults
                        .iter()
                        .find(|(d, _)| *d == a)
                        .map_or(v.clone(), |(_, dv)| dv.to_string()),
                ),
                false => (a.clone(), v.clone()),
            })
            .collect()
    };
    let tuple_of = |modes: &Modes| tuples.iter().find(|(m, _)| m == modes);
    let modes_of = |context: &str| {
        tuples
            .iter()
            .find(|(_, s)| s.iter().any(|c| c == context))
            .map(|(m, _)| m.clone())
    };
    let mut names: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for all in theirs.values().chain(ours.values()) {
        for (n, _) in all {
            if seen.insert(n.as_str()) {
                names.push(n.clone());
            }
        }
    }
    let first = contexts
        .first()
        .map(|(n, ..)| n.clone())
        .unwrap_or_default();
    let in_base = |n: &str| {
        our.get(first.as_str())
            .is_some_and(|all| all.contains_key(n))
    };
    // The first context's first token of each name, and the design's own
    // tokens by name and by a role's spelling in any case, each the first.
    let mut first_of: HashMap<&str, &Value> = HashMap::new();
    for (n, t) in ours.get(&first).into_iter().flatten() {
        first_of.entry(n.as_str()).or_insert(t);
    }
    let (mut declared_as, mut declared_any) = (HashMap::new(), HashMap::new());
    for (i, (t, checked)) in cur.design.tokens.iter().zip(&cur.tokens).enumerate() {
        declared_as.entry(t.name.value.as_str()).or_insert(i);
        declared_any
            .entry(t.name.value.to_ascii_lowercase())
            .or_insert(i);
        if let Some(role) = &checked.role {
            declared_as.entry(checked.name.as_str()).or_insert(i);
            declared_any
                .entry(checked.name.to_ascii_lowercase())
                .or_insert(i);
            declared_any.entry(role.to_ascii_lowercase()).or_insert(i);
        }
    }
    let report = |unmapped: &mut Vec<Unmapped>, name: &str, block: &str, why: String| {
        unmapped.push(Unmapped {
            block: block.to_string(),
            name: name.to_string(),
            value: String::new(),
            why,
            token: Some(name.to_string()),
        });
    };
    let mut unmapped = Vec::new();
    // A context the export did not have: no tuple of the design.
    let extra: Vec<&String> = theirs
        .keys()
        .filter(|c| !contexts.iter().any(|(n, ..)| n == *c))
        .collect();
    for c in &extra {
        unmapped.push(Unmapped {
            block: (*c).clone(),
            name: (*c).clone(),
            value: String::new(),
            why: "a context the export did not have: its contexts are the design's tuples, and an axis is added to the design, not by re-import".into(),
            token: None,
        });
    }
    let mut accepted: Vec<(String, Vec<Op>)> = Vec::new();
    // Tokens whose every changed context is on a line that is one colour dial
    // alone, moved to one literal: the dial's change (D14; stage 10b).
    let mut dialed: Vec<crate::export_dials::Candidate> = Vec::new();
    // Each token's plan, or what the whole proposal's folding (`taken`)
    // makes of its lines (option B, `export_batch`).
    let plan = |name: &String, taken: Option<Taken>| -> Planned {
        let refuse = |block: &str, why: &str| Planned::Report(block.to_string(), why.to_string());
        if !in_base(name) {
            return refuse("", "not in the export it came from: a new token is added to the design, not by re-import");
        }
        let missing: Vec<&str> = contexts
            .iter()
            .filter(|(c, ..)| value(&their, c, name).is_none())
            .map(|(c, ..)| c.as_str())
            .collect();
        if missing.len() == contexts.len() {
            return refuse(
                "",
                "not in the incoming file: a token is removed in the design, not by re-import",
            );
        }
        if let Some(c) = missing.first() {
            return refuse(
                c,
                "missing from this context: each context of the export is a complete set",
            );
        }
        // The contexts the file changes, each read once (a context is asked
        // many times a token).
        let moved: std::collections::HashSet<&str> = contexts
            .iter()
            .map(|(c, ..)| c.as_str())
            .filter(|c| !matches!((value(&their, c, name), value(&our, c, name)), (Some(a), Some(b)) if same(a, b)))
            .collect();
        let changed = |context: &str| moved.contains(context);
        if !contexts.iter().any(|(c, ..)| changed(c)) {
            return Planned::Unchanged;
        }
        // The design's own spelling: exactly, or a role's row in any case.
        let overrides = first_of
            .get(name.as_str())
            .is_some_and(|t| t["$extensions"]["exact"]["overrides"].is_string());
        let declared = declared_as
            .get(name.as_str())
            .or_else(|| {
                overrides
                    .then(|| declared_any.get(&name.to_ascii_lowercase()))
                    .flatten()
            })
            .copied();
        let Some(index) = declared else {
            return refuse(
                "",
                "not in the design any more: a token is added to the design, not by re-import",
            );
        };
        let (now, decl) = (&cur.tokens[index], &cur.design.tokens[index]);
        let written = decl.name.value.clone();
        // Every other kind: one value a tuple, whatever the scheme (stage 6 G).
        if now.kind != crate::Kind::Color {
            let baseline = |context: &str| {
                our.get(context)
                    .and_then(|all| all.get(name.as_str()))
                    .map_or((Value::Null, Value::Null), |t| {
                        (t["$value"].clone(), t["$extensions"]["exact"].clone())
                    })
            };
            let incoming = |context: &str| {
                let t = (*their.get(context)?.get(name.as_str())?).clone();
                Some((
                    t["$type"].as_str()?.to_string(),
                    t["$value"].clone(),
                    t["$extensions"]["exact"].clone(),
                ))
            };
            return match crate::export_kinds::reimport_ops(
                decl,
                &written,
                &tuples,
                &under,
                &changed,
                &incoming,
                &baseline,
                &|modes| branch(decl, &under, modes, false),
                taken
                    .as_ref()
                    .map(|t| (t.folding, t.unchanged, &cur, index)),
                vocab,
            ) {
                Ok(ops) => Planned::Kind(index, ops),
                Err((block, why)) => Planned::Report(block, why),
            };
        }
        // What a context should be: the file's where it changed, the design's
        // as it is where it did not, as text and as the colour it renders.
        let now_side = |context: &str| -> Option<(String, Option<Wide>)> {
            let modes = modes_of(context)?;
            let dark = contexts.iter().any(|(n, _, d)| n == context && *d);
            let pins: Vec<(&str, &str)> = modes
                .iter()
                .map(|(a, v)| (a.as_str(), v.as_str()))
                .collect();
            let folded = now.values.get(cur.tuple(&pins)?)?.color()?;
            let text = match folded {
                Folded::One(_) | Folded::Pair(..) => {
                    // An opaque 8-bit colour as a design writes it, `#rrggbb`.
                    let css = folded.side(dark).ok()?.css();
                    match css.strip_suffix("ff") {
                        Some(short) if css.len() == 9 && css.starts_with('#') => short.to_string(),
                        _ => css,
                    }
                }
                Folded::Host(h) => Folded::Host(h.clone()).css(),
            };
            Some((text, side(folded, dark, vocab).map(|(h, _)| rendered(h))))
        };
        let want = |context: &str| -> Option<(String, Option<Wide>)> {
            if changed(context) {
                let v = value(&their, context, name)?.clone();
                Some((written_colour(&v)?, read(&v)))
            } else {
                now_side(context)
            }
        };
        // A line's source, and one side of it as written: a top-level
        // `light-dark(a, b)`'s, else the whole source.
        let text_of = |b: Option<usize>| {
            b.map_or(&decl.value.value, |w| &decl.whens[w].value.value)
                .trim()
                .to_string()
        };
        let side_text = |b: Option<usize>, dark: bool| {
            let source = text_of(b);
            sides_of(&source).map_or(source, |p| p[usize::from(dark)].clone())
        };
        // A side as a new line writes it: the file's where it changed, else
        // the side of the line that wins there, as written (an expression,
        // a reference), not its folded colour.
        let side_of = |modes: &Modes, context: &String, dark: bool| -> Option<String> {
            match changed(context) {
                true => want(context).map(|(t, _)| t),
                false => Some(side_text(branch(decl, &under, modes, dark), dark)),
            }
        };
        let line =
            |modes: &Modes, sides: &[String; 2], every: bool| -> Result<Op, (String, String)> {
                let light = tuple_of(&base_of(modes)).map_or(&sides[0], |(_, s)| &s[0]);
                let (Some(l), Some(d)) = (
                    side_of(modes, light, false),
                    side_of(modes, &sides[1], true),
                ) else {
                    return Err((
                        sides.join(" / "),
                        "a value this importer reads no colour from".into(),
                    ));
                };
                let off = modes.iter().any(|(a, v)| {
                    under.contains(&a.as_str())
                        && base_of(modes).iter().any(|(b, w)| b == a && w != v)
                });
                let when: Modes = modes
                    .iter()
                    .filter(|(a, _)| every || off || !under.contains(&a.as_str()))
                    .cloned()
                    .collect();
                Ok(Op::SetToken {
                    name: written.clone(),
                    when,
                    value: if l == d {
                        l
                    } else {
                        format!("light-dark({l}, {d})")
                    },
                    at: None,
                    comment: None,
                })
            };
        // A dial's change, if it is one; its literals are planned the same,
        // for when the dial cannot take it.
        let candidate = crate::export_dials::candidate(
            &cur,
            decl,
            &written,
            &tuples,
            &changed,
            &|c| want(c).map(|(t, _)| t),
            &|modes, dark| branch(decl, &under, modes, dark),
        );
        let mut token_ops: Vec<Op> = Vec::new();
        let mut why = None;
        // A light side under an axis under scheme=dark shows its base's: an
        // edit there alone is no value of the design.
        for (modes, sides) in &tuples {
            let light = tuple_of(&base_of(modes)).map_or(&sides[0], |(_, s)| &s[0]);
            if light != &sides[0] && changed(&sides[0]) && !changed(light) {
                why = Some((sides[0].clone(), format!("the light side here is `{light}`'s: an axis under scheme=dark varies the dark side only")));
                break;
            }
        }
        // D6's target branch: each context's side comes from the line that
        // wins for its tuple (`explain`), the default or a `when`. A branch
        // whose contexts on a side all changed, to one value, takes it there,
        // its other side kept. One some of whose contexts did not change
        // cannot move without moving them: its changed tuples get the
        // narrowest `when` that holds for them and for none of its others.
        let mut branches: Vec<(Option<usize>, Members)> = Vec::new();
        for (modes, sides) in &tuples {
            for dark in [false, true] {
                let b = branch(decl, &under, modes, dark);
                let member = (modes, dark, &sides[usize::from(dark)]);
                match branches.iter_mut().find(|(x, _)| *x == b) {
                    Some((_, all)) => all.push(member),
                    None => branches.push((b, vec![member])),
                }
            }
        }
        let mut narrow: Vec<&Modes> = Vec::new();
        for (b, members) in &branches {
            if why.is_some() {
                break;
            }
            if !members.iter().any(|(_, _, c)| changed(c)) {
                continue;
            }
            // Per side: none of its contexts changed (kept), or all to one value.
            let side_new = |dark: bool| -> Result<Option<String>, ()> {
                let on: Vec<&String> = members
                    .iter()
                    .filter(|(_, d, _)| *d == dark)
                    .map(|(_, _, c)| *c)
                    .collect();
                let moved: Vec<&String> = on.iter().copied().filter(|c| changed(c)).collect();
                if moved.is_empty() {
                    return Ok(None);
                }
                if moved.len() != on.len() {
                    return Err(());
                }
                let texts: Vec<Option<String>> =
                    moved.iter().map(|c| want(c).map(|(t, _)| t)).collect();
                match texts.first() {
                    Some(Some(t)) if texts.iter().all(|x| x.as_ref() == Some(t)) => {
                        Ok(Some(t.clone()))
                    }
                    _ => Err(()),
                }
            };
            match (side_new(false), side_new(true)) {
                (Ok(l), Ok(d)) => {
                    let source = text_of(*b);
                    let kept = |dark: bool| {
                        sides_of(&source).map_or(source.clone(), |p| p[usize::from(dark)].clone())
                    };
                    let l = l.unwrap_or_else(|| kept(false));
                    let d = d.unwrap_or_else(|| kept(true));
                    token_ops.push(Op::SetToken {
                        name: written.clone(),
                        when: b.map_or(Vec::new(), |w| decl.whens[w].conds.clone()),
                        value: if l == d {
                            l
                        } else {
                            format!("light-dark({l}, {d})")
                        },
                        at: None,
                        comment: None,
                    });
                }
                _ => {
                    for (modes, _, c) in members {
                        if changed(c) && !narrow.contains(modes) {
                            narrow.push(modes);
                        }
                    }
                }
            }
        }
        // A `when` naming an axis under scheme=dark keeps the light side of
        // the line its tuples show light from: when that line's light moved,
        // its own light follows.
        let moved: Vec<(Option<usize>, String)> = token_ops
            .iter()
            .filter_map(|op| match op {
                Op::SetToken { when, value, .. } => {
                    let b = if when.is_empty() {
                        None
                    } else {
                        decl.whens.iter().position(|w| &w.conds == when)
                    };
                    let light = sides_of(value).map_or(value.clone(), |p| p[0].clone());
                    Some((b, light))
                }
                _ => None,
            })
            .collect();
        for (w, line_w) in decl.whens.iter().enumerate() {
            if !line_w
                .conds
                .iter()
                .any(|(a, _)| under.contains(&a.as_str()))
            {
                continue;
            }
            // Its tuples, whether it wins there or another as narrow does
            // (the checker reads a shadowed one too).
            let Some((modes, _)) = tuples
                .iter()
                .find(|(m, _)| line_w.conds.iter().all(|c| m.contains(c)))
            else {
                continue;
            };
            let base_branch = branch(decl, &under, modes, false);
            let own = text_of(Some(w));
            let Some((_, light)) = moved.iter().find(|(b, l)| {
                *b == base_branch && sides_of(&own).map_or(own.clone(), |p| p[0].clone()) != *l
            }) else {
                continue;
            };
            let dark = sides_of(&own).map_or(own.clone(), |p| p[1].clone());
            match token_ops
                .iter_mut()
                .find(|op| matches!(op, Op::SetToken { when, .. } if *when == line_w.conds))
            {
                Some(Op::SetToken { value, .. }) => {
                    let d = sides_of(value).map_or(value.clone(), |p| p[1].clone());
                    *value = format!("light-dark({light}, {d})");
                }
                _ => token_ops.push(Op::SetToken {
                    name: written.clone(),
                    when: line_w.conds.clone(),
                    value: format!("light-dark({light}, {dark})"),
                    at: None,
                    comment: None,
                }),
            }
        }
        for modes in narrow {
            if why.is_some() {
                break;
            }
            let Some((_, sides)) = tuple_of(modes) else {
                continue;
            };
            // Only the dark side moved: a `when` may name an axis under
            // scheme=dark; a light side can be told apart by the others only.
            let light_moved = changed(&sides[0]);
            let others: Vec<&Modes> = tuples
                .iter()
                .map(|(m, _)| m)
                .filter(|m| *m != modes)
                .filter(|m| {
                    // A tuple it must leave alone: one whose wanted value on a
                    // side differs from this tuple's.
                    let (_, s) = tuple_of(m).expect("a tuple");
                    [0, 1].iter().any(|&i| !matches!((want(&s[i]), want(&sides[i])), (Some((a, _)), Some((b, _))) if a == b))
                })
                .collect();
            let axes: Vec<&(String, String)> = modes
                .iter()
                .filter(|(a, _)| !(light_moved && under.contains(&a.as_str())))
                .collect();
            let mut found: Option<Modes> = None;
            let mut tried = 0; // (past SELECTORS, the line naming every axis)
            'size: for size in 0..=axes.len() {
                for pick in crate::selectors::subsets(axes.len(), size) {
                    tried += 1;
                    // Each candidate charged to the re-import's budget for
                    // the tuples and `when` lines it is held against (the
                    // checker's work in token counts). Past the 4096
                    // candidates, the line naming every axis (the
                    // selector's rule); past the budget, the same, and the
                    // re-import is then refused in the budget's words.
                    let cost = tuples.len() * (1 + decl.whens.len() + token_ops.len());
                    if tried > crate::selectors::SELECTORS
                        || crate::budget::spend(cost as u64).is_err()
                    {
                        break 'size;
                    }
                    let conds: Modes = pick.iter().map(|&k| axes[k].clone()).collect();
                    if conds.is_empty() {
                        continue;
                    }
                    let holds = |m: &Modes| conds.iter().all(|c| m.contains(c));
                    // No tie with a `when` as narrow wherever it holds: the
                    // checker refuses two that hold and name as many axes.
                    //... or with a `when` this import adds.
                    let queued: Vec<&Modes> = token_ops
                        .iter()
                        .filter_map(|op| match op {
                            Op::SetToken { when, .. } if !when.is_empty() => Some(when),
                            _ => None,
                        })
                        .collect();
                    let ties = tuples.iter().any(|(m, _)| {
                        holds(m)
                            && decl
                                .whens
                                .iter()
                                .map(|w| &w.conds)
                                .chain(queued.iter().copied())
                                .any(|w| {
                                    w.len() == conds.len()
                                        && *w != conds
                                        && w.iter().all(|c| m.contains(c))
                                })
                    });
                    if !ties && others.iter().all(|m| !holds(m)) {
                        found = Some(conds);
                        break 'size;
                    }
                }
            }
            match line(modes, sides, false) {
                Ok(Op::SetToken { name, value, .. }) => {
                    let when = found.unwrap_or_else(|| modes.clone());
                    // Another changed tuple's narrowest line may be this one.
                    if !token_ops
                        .iter()
                        .any(|op| matches!(op, Op::SetToken { when: w, .. } if *w == when))
                    {
                        token_ops.push(Op::SetToken {
                            name,
                            when,
                            value,
                            at: None,
                            comment: None,
                        });
                    }
                }
                Ok(_) => {}
                Err(w) => why = Some(w),
            }
        }
        // Applied and folded as the design would take them, with the rest of
        // the proposal: a tuple a changed line reaches that the file left
        // alone is pinned, with a line naming every axis, until every context
        // renders as wanted.
        let Some(taken) = taken else {
            return Planned::Colour {
                index,
                ops: token_ops,
                why,
                dial: candidate,
            };
        };
        // The design has it already (this file accepted before).
        if taken.unchanged {
            return Planned::Cleared;
        }
        let folding = taken.folding;
        let Some(checked) = folding.tokens.get(index) else {
            return Planned::Done;
        };
        let mut off: Vec<(&Modes, &[String; 2])> = Vec::new();
        for (modes, sides) in &tuples {
            let pins: Vec<(&str, &str)> = modes
                .iter()
                .map(|(a, v)| (a.as_str(), v.as_str()))
                .collect();
            let Some(folded) = folding
                .tuple(&pins)
                .and_then(|t| checked.values.get(t))
                .and_then(crate::Value::color)
            else {
                continue;
            };
            let wrong = [false, true].iter().any(|&dark| {
                let have = side(folded, dark, vocab).map(|(h, _)| rendered(h));
                let target = want(&sides[usize::from(dark)]).and_then(|(_, w)| w);
                !matches!((have, target), (Some(h), Some(t)) if alike(&h, &t))
            });
            if wrong {
                off.push((modes, sides));
            }
        }
        if off.is_empty() {
            return Planned::Done;
        }
        if taken.rounds >= 3 {
            return refuse("", "no lines this design takes give every context its value (a light side that differs between tuples an axis under scheme=dark tells apart)");
        }
        let mut pins = Vec::new();
        for (modes, sides) in off {
            match line(modes, sides, true) {
                Ok(op) => pins.push(op),
                Err((block, w)) => return Planned::Report(block, w),
            }
        }
        Planned::Pins(pins)
    };
    // Each token planned, then the proposal judged whole in rounds: its lines
    // applied together and checked once, each token's values read from that
    // folding (its pins added for the next), a refused set halved to the
    // tokens the design refuses (`export_batch`).
    let mut planned: Vec<Planned> = names.iter().map(|n| plan(n, None)).collect();
    let alone =
        crate::export_batch::rounds(&names, &mut planned, &cur, current, vocab, |name, taken| {
            plan(name, Some(taken))
        });
    let alone: std::collections::HashSet<usize> = alone.into_iter().collect();
    // Each candidate's place: its index, and where its own report would go among the others
    // (a report that leaves it out of its dial's change, as it was said before the dial was
    // decided first). The key is the candidate token as the design spells it, which
    // `dials` asks by; an export name can differ, as for a role override.
    let mut place: HashMap<String, (usize, usize, String)> = HashMap::new();
    for (i, (name, p)) in names.iter().zip(&planned).enumerate() {
        match p {
            Planned::Colour { dial: Some(c), .. } if alone.contains(&i) => {
                place.insert(c.token().to_string(), (i, unmapped.len(), name.clone()));
                dialed.push(c.clone());
            }
            Planned::Report(block, why) => report(&mut unmapped, name, block, why.clone()),
            Planned::Unchanged => accepted.push((name.clone(), Vec::new())),
            Planned::Kind(_, ops) => accepted.push((name.clone(), ops.clone())),
            Planned::Colour { ops, why, dial, .. } => match (dial, why) {
                (Some(c), why) => {
                    // (a candidate a round settled: its literal known)
                    place.insert(c.token().to_string(), (i, unmapped.len(), name.clone()));
                    let _ = (ops, why);
                    dialed.push(c.clone());
                }
                (None, Some((block, w))) => report(&mut unmapped, name, block, w.clone()),
                (None, None) => accepted.push((name.clone(), ops.clone())),
            },
            Planned::Cleared | Planned::Done | Planned::Pins(_) => {
                unreachable!("a round's answer is folded into its plan")
            }
        }
    }
    // Past the budget, nothing more is planned: refused in its words.
    if let Some(why) = crate::budget::spent() {
        return Err(refuse(why));
    }
    // A changed value whose line is one dial alone is that dial's change (D14; stage 10b),
    // first in the transaction: decided on the candidates' values alone, each candidate's
    // literal settled (one check, charged) only if its dial falls back.
    let mut literal = |token: &str| {
        use crate::export_dials::Fallback;
        let i = place[token].0;
        if alone.contains(&i) && crate::budget::spent().is_none() {
            crate::export_batch::settle_alone(
                i,
                &names,
                &mut planned,
                &cur,
                current,
                vocab,
                |name, taken| plan(name, Some(taken)),
            );
        }
        match &planned[i] {
            Planned::Colour { ops, why: None, .. } | Planned::Kind(_, ops) => {
                Fallback::Literal(Ok(ops.clone()))
            }
            Planned::Colour {
                why: Some(bw),
                dial: Some(_),
                ..
            } => Fallback::Literal(Err(bw.clone())),
            Planned::Colour {
                why: Some((b, w)),
                dial: None,
                ..
            }
            | Planned::Report(b, w) => Fallback::Report(b.clone(), w.clone()),
            Planned::Unchanged => Fallback::Literal(Ok(Vec::new())),
            Planned::Cleared | Planned::Done | Planned::Pins(_) => {
                unreachable!("a round's answer is folded into its plan")
            }
        }
    };
    let dialed = crate::export_dials::dials(&cur, current, dialed, &mut literal, vocab);
    if let Some(why) = crate::budget::spent() {
        return Err(refuse(why));
    }
    // A candidate whose dial fell back and whose literal lines can't be made:
    // reported as its own, where it was said before (in the tokens' order).
    let mut own: Vec<(usize, Unmapped)> = dialed
        .reported
        .iter()
        .map(|(token, block, why)| {
            let (_, at, name) = &place[token.as_str()];
            let mut one = Vec::new();
            report(&mut one, name, block, why.clone());
            (*at, one.pop().expect("one"))
        })
        .collect();
    own.sort_by_key(|(at, _)| *at);
    for (k, (at, u)) in own.into_iter().enumerate() {
        unmapped.insert(at + k, u);
    }
    for (name, block, why) in &dialed.refused {
        report(&mut unmapped, name, block, why.clone());
    }
    // A dial that cannot take its tokens' change: their literals, pinned.
    accepted.extend(dialed.fallback);
    let (mut ops, mut dials) = (dialed.ops, dialed.changes);
    let mut mapped = dialed.kept + dials.iter().map(|d| d.from.len()).sum::<usize>();
    // Together, as one transaction: a token whose operations the design
    // refuses beside the others' (a dial nothing uses any more) is reported,
    // the transaction judged whole and halved to them when refused
    // (`export_batch`), on what the dials' changes made.
    let members: Vec<&[Op]> = accepted
        .iter()
        .map(|(_, o)| o.as_slice())
        .filter(|o| !o.is_empty())
        .collect();
    let judged = crate::edit::stepped_all(current, &ops, vocab)
        .and_then(|base| crate::export_batch::judged(&base, &members, vocab));
    // Past the budget, nothing more is planned (the marks' checks).
    if let Some(why) = crate::budget::spent() {
        return Err(refuse(why));
    }
    let mut refused = match &judged {
        Ok(j) => j
            .refused
            .iter()
            .map(|(k, all)| (*k, all.clone()))
            .collect::<Vec<_>>(),
        Err(all) => (0..members.len()).map(|k| (k, all.clone())).collect(),
    }
    .into_iter()
    .peekable();
    let mut k = 0;
    for (name, token_ops) in accepted {
        if !token_ops.is_empty() {
            k += 1;
            if let Some((_, all)) = refused.next_if(|(r, _)| *r == k - 1) {
                let first = all
                    .first()
                    .map_or(String::new(), |d| format!("{}: {}", d.id, d.message));
                report(
                    &mut unmapped,
                    &name,
                    "",
                    format!("the design would refuse it with the rest of the proposal ({first})"),
                );
                continue;
            }
            ops.extend(token_ops);
        }
        mapped += 1;
    }
    let counted = counted(names.len() + extra.len(), mapped, unmapped.len())?;
    let pins = crate::export_dials::marks(&cur, current, &ops, &mut dials, vocab, &under, &branch);
    Ok(Import {
        ops,
        unmapped,
        counted,
        dials,
        pins,
        ..Import::default()
    })
}
